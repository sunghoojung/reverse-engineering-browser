import Cocoa
import CoreFoundation
import CryptoKit
import Darwin
import Foundation
import WebKit

// Every HTTP entry into this WKWebView must retain its native capability marker.
// Preserve unrelated query bytes: URLQueryItem reserialization can change +/%2B
// semantics in the browser's URLSearchParams consumer.
private func nativeUIURL(_ rawURL: String) -> URL? {
  guard let url = URL(string: rawURL),
    var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
    components.scheme == "http",
    Set(["127.0.0.1", "localhost", "::1", "[::1]"]).contains(components.host ?? ""),
    components.port != nil,
    components.user == nil,
    components.password == nil,
    components.fragment == nil
  else {
    return nil
  }
  let query = components.percentEncodedQuery ?? ""
  let retained = query.isEmpty ? [] : query.components(separatedBy: "&").filter { item in
    let name = item.components(separatedBy: "=").first ?? ""
    return name.removingPercentEncoding != "native"
  }
  components.percentEncodedQuery = (retained + ["native=1"]).joined(separator: "&")
  return components.url
}

// Exercised by the actual compiled app before signing, without creating NSApp.
private func checkNativeUIURLs() {
  let cases: [(String, String)] = [
    ("http://127.0.0.1:7319/", "native=1"),
    ("http://localhost:7319/workspace?", "native=1"),
    ("http://[::1]:7319/", "native=1"),
    ("http://127.0.0.1:7319/?native", "native=1"),
    ("http://127.0.0.1:7319/?native=0&native=2", "native=1"),
    ("http://127.0.0.1:7319/?%6Eative=0&na%74ive=2", "native=1"),
    ("http://127.0.0.1:7319/?x=a%2Bb&x=c%26d&canvas_images=1&native=0&native=2",
      "x=a%2Bb&x=c%26d&canvas_images=1&native=1"),
    ("http://127.0.0.1:7319/?x=&flag&x=a+b&&native=0",
      "x=&flag&x=a+b&&native=1"),
    ("http://127.0.0.1:7319/?Native=0&native%3D=value&native=1",
      "Native=0&native%3D=value&native=1")
  ]
  for (input, query) in cases {
    guard let url = nativeUIURL(input),
      let actual = URLComponents(url: url, resolvingAgainstBaseURL: false),
      let original = URLComponents(string: input)
    else { preconditionFailure("Native UI URL fixture was rejected") }
    precondition(actual.percentEncodedQuery == query, "Native UI query changed unrelated parameters")
    precondition(actual.path == original.path && actual.host == original.host && actual.port == original.port)
    precondition(nativeUIURL(url.absoluteString) == url, "Native UI normalization is not idempotent")
  }
  for rejected in ["https://127.0.0.1:7319/", "http://example.test:7319/",
    "http://127.0.0.1/", "http://user@127.0.0.1:7319/",
    "http://127.0.0.1:7319/#fragment", "file:///tmp/ui.html"]
  {
    precondition(nativeUIURL(rejected) == nil, "Native UI trust checks changed")
  }
  print("PASS native UI URL validation, query preservation and capability marker")
}

// WebKit raises an exception when a request it already stopped is answered.
// It stops requests when the page navigates, reloads or loses its content
// process, which can happen while native work for a request still runs. Each
// request is started when WebKit hands it over and leaves exactly once:
// finished by its single reply, or stopped by WebKit. Only started requests
// are kept, because a released request's address can be reused by a later
// one. Main thread only, like WebKit's start and stop calls.
private struct SchemeTaskRegistry {
  private var started = Set<ObjectIdentifier>()

  mutating func start(_ task: WKURLSchemeTask) {
    dispatchPrecondition(condition: .onQueue(.main))
    started.insert(ObjectIdentifier(task))
  }

  mutating func stop(_ task: WKURLSchemeTask) {
    dispatchPrecondition(condition: .onQueue(.main))
    started.remove(ObjectIdentifier(task))
  }

  // True once, for the reply that may still reach WebKit.
  mutating func finish(_ task: WKURLSchemeTask) -> Bool {
    dispatchPrecondition(condition: .onQueue(.main))
    return started.remove(ObjectIdentifier(task)) != nil
  }
}

// The four evidence stores the offline workspace reads: the ones the app was
// started with, or an ended live session's folder opened for review.
private struct EvidenceStores: Equatable {
  var events: URL
  var trace: URL
  var signals: URL
  var artifacts: URL
  // The ended session folder these are in, or nil for the configured stores.
  var endedSession: URL?

  // The stores at the paths the launcher writes in each session folder
  // (scripts/run-live-session.sh).
  static func session(_ folder: URL) -> EvidenceStores {
    EvidenceStores(
      events: folder.appendingPathComponent("events.jsonl"),
      trace: folder.appendingPathComponent("origin-trace.jsonl"),
      signals: folder.appendingPathComponent("request-signals.jsonl"),
      artifacts: folder.appendingPathComponent("artifacts", isDirectory: true),
      endedSession: folder)
  }
}

private final class LocalContentHandler: NSObject, WKURLSchemeHandler {
  private let indexURL: URL
  // Open Session replaces the stores while scheme tasks read them on
  // background queues, so every read takes them under this lock.
  private let storesLock = NSLock()
  private var openStores: EvidenceStores
  var stores: EvidenceStores {
    storesLock.lock()
    defer { storesLock.unlock() }
    return openStores
  }
  private var eventStoreURL: URL { stores.events }
  private var traceStoreURL: URL { stores.trace }
  private var signalStoreURL: URL { stores.signals }
  private var artifactStoreURL: URL { stores.artifacts }
  private let apiCollectionStoreURL: URL
  private let localAnalystStoreURL: URL
  private let analystRunnerURL: URL
  private let analystRunnerCoreURL: URL
  private var tasks = SchemeTaskRegistry()
  // Forwarded reads still in flight, by request. Each entry's reply holds its
  // request, so the identifier is not reused while the entry exists. Main thread only.
  private var forwarded: [ObjectIdentifier: StoredEvidenceBackend.Forwarding] = [:]
  private let decoderService: NativeDecoderService
  private let brokerSocketURL: URL?
  private let storedBackend: StoredEvidenceBackend
  private let demoEvidenceEnabled: Bool
  private let analystRunnerLock = NSLock()
  private var activeAnalystProcess: Process?
  private var activeAnalystRunID: Int?
  private var activeAnalystTask: ObjectIdentifier?
  private var analystCancelRequested = false

  init(
    indexURL: URL,
    stores: EvidenceStores,
    apiCollectionStoreURL: URL,
    localAnalystStoreURL: URL,
    analystRunnerURL: URL,
    analystRunnerCoreURL: URL,
    decoderExecutableURL: URL,
    brokerSocketURL: URL?,
    storedBackend: StoredEvidenceBackend,
    demoEvidenceEnabled: Bool
  ) {
    self.indexURL = indexURL
    openStores = stores
    self.apiCollectionStoreURL = apiCollectionStoreURL
    self.localAnalystStoreURL = localAnalystStoreURL
    self.analystRunnerURL = analystRunnerURL
    self.analystRunnerCoreURL = analystRunnerCoreURL
    decoderService = NativeDecoderService(executableURL: decoderExecutableURL)
    self.brokerSocketURL = brokerSocketURL
    self.storedBackend = storedBackend
    self.demoEvidenceEnabled = demoEvidenceEnabled
  }

  func stopStoredBackend() {
    storedBackend.stop()
  }

  // Points the offline workspace, and the bundled backend's Rust-only reads,
  // at other stores. The caller then loads the page again.
  func open(_ stores: EvidenceStores, backendArguments: [String]) {
    storesLock.lock()
    openStores = stores
    storesLock.unlock()
    storedBackend.replace(arguments: backendArguments)
  }

  deinit {
    analystRunnerLock.lock()
    activeAnalystProcess?.terminate()
    activeAnalystProcess = nil
    activeAnalystRunID = nil
    activeAnalystTask = nil
    analystRunnerLock.unlock()
  }

  func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
    tasks.start(urlSchemeTask)
    if ProcessInfo.processInfo.environment["REB_APP_SMOKE_TEST"] == "1" {
      print("SMOKE_RESOURCE \(urlSchemeTask.request.url?.absoluteString ?? "invalid")")
    }
    guard let requestURL = urlSchemeTask.request.url else {
      sendError("Invalid application URL", status: 400, to: urlSchemeTask)
      return
    }
    if StoredEvidenceBackend.serves(urlSchemeTask.request) {
      // The idle backend reads the stores; this app names the broker and mode.
      let overlay = StoredEvidenceBackend.isEventPoll(urlSchemeTask.request)
        ? eventPollOverlay() : nil
      forwarded[ObjectIdentifier(urlSchemeTask)] = storedBackend.forward(urlSchemeTask.request, overlay: overlay) { body, status, contentType, headers in
        self.send(body, contentType: contentType, status: status, headers: headers, to: urlSchemeTask)
      }
      return
    }

    do {
      let response: (Data, String, Int, [String: String])
      switch requestURL.path {
      case "", "/", "/index.html":
        response = (try Data(contentsOf: indexURL), "text/html; charset=utf-8", 200, [:])
      case "/app.css", "/traffic_inspector.css", "/fingerprinting.css", "/sources_view.css", "/tool_workspaces.css", "/shell_layout.css", "/traffic_ledger.css", "/console_workbench.css", "/evidence_notebook.css", "/vm_workspace.css", "/vm_workbench.css", "/screen_polish.css", "/workbench_polish.css", "/control_system.css", "/color_system.css", "/wasm_readable.css", "/xrefs_view.css", "/wasm_runner.css", "/entropy_map.css", "/wasm_identification.css", "/backend_map.css", "/block_graph.css", "/wasm_diff_view.css", "/value_flow_view.css", "/flow_graph.css", "/flow_workspace.css", "/agent_panel.css", "/session_panel.css", "/debugger_sidebar.css", "/debugger_pause.css", "/evidence_chips.css":
        response = (
          try Data(contentsOf: indexURL.deletingLastPathComponent().appendingPathComponent(String(requestURL.path.dropFirst()))),
          "text/css; charset=utf-8", 200, [:]
        )
      case "/block_graph.js", "/block_graph_view.js", "/block_graph_panels.js", "/wasm_readable.js", "/block_graph_model.js", "/block_graph_layout.js", "/wasm_diff_view.js", "/graph_layout_client.js", "/flow_graph.js", "/flow_graph_viewport.js", "/flow_graph_draw.js", "/flow_graph_select.js", "/flow_graph_details.js", "/flow_graph_input.js", "/flow_graph_model.js", "/flow_graph_layout_order.js", "/flow_graph_layout_place.js", "/flow_graph_layout_route.js", "/flow_graph_layout.js", "/flow_graph_worker.js", "/flow_timeline.js", "/flow_workspace.js", "/flow_workspace_cfg.js", "/flow_workspace_related.js", "/flow_workspace_keys.js", "/pane_layout.js", "/fingerprint_canvas.js", "/fingerprint_view.js", "/vm_lab_sections.js", "/vm_lab_workspace.js", "/vm_lab.js", "/traffic_list.js", "/traffic_requests.js", "/traffic_selection.js", "/request_inspector.js", "/origin_trace_view.js", "/api_collection.js", "/local_analyst.js", "/local_analyst_view.js", "/decoder_tools.js", "/local_analyst_actions.js", "/source_catalog.js", "/source_window.js", "/source_content.js", "/source_deobfuscation.js", "/source_loading.js", "/evidence_poll.js", "/screen_controls.js", "/app_start.js", "/app.js", "/agent_panel.js", "/agent_panel_model.js", "/agent_panel_choices.js", "/agent_panel_transcript.js", "/agent_panel_tools.js", "/agent_panel_loop.js", "/agent_panel_session.js", "/agent_panel_menus.js", "/agent_panel_surface.js", "/session_panel.js", "/command_palette.js", "/evidence_chips.js", "/app_state.js", "/evidence_models.js", "/evidence_models_vm_records.js", "/evidence_models_request_records.js", "/evidence_models_responses.js", "/evidence_models_requests.js", "/evidence_models_vm.js", "/evidence_models_vm_opcodes.js", "/evidence_models_vm_dispatch.js", "/evidence_models_vm_workspace.js", "/evidence_package.js", "/float32_inspector.js", "/evidence_comparison.js", "/source_syntax.js", "/source_syntax_mapping.js", "/source_syntax_pretty.js", "/source_syntax_tokens.js", "/source_syntax_highlight.js", "/source_format.js", "/code_view.js", "/source_facts.js", "/source_search.js", "/source_tree.js", "/investigation_navigation.js", "/investigation_notebook.js", "/evidence_names.js", "/wasm_function_names.js", "/invocation_sites.js", "/entropy_map.js", "/wasm_identification.js", "/backend_map.js", "/wasm_inspection.js", "/request_stack.js", "/traffic_view.js", "/traffic_view_rows.js", "/traffic_view_coverage.js", "/traffic_payload_model.js", "/traffic_payload.js", "/traffic_index.js", "/traffic_filter.js", "/traffic_columns.js", "/traffic_overview.js", "/traffic_copy.js", "/network_scope.js", "/request_tabs.js", "/traffic_response.js", "/traffic_headers.js", "/traffic_cookies.js", "/captured_client_templates.js", "/captured_client.js", "/captured_export_dialog.js", "/captured_export_formats.js", "/vm_semantics.js", "/vm_static.js", "/vm_static_view.js", "/vm_analysis_packs.js", "/vm_opcode_ledger.js", "/vm_opcode_ledger_view.js", "/vm_contextual.js", "/vm_contextual_evidence.js", "/vm_contextual_view.js", "/vm_debugger.js", "/vm_program_workspace.js", "/xrefs_view.js", "/value_flow_view.js", "/wasm_runner.js", "/native_console_completion.js", "/native_console_transcript.js", "/native_console_results.js", "/native_console_document_start.js", "/native_console.js", "/debugger_sidebar.js", "/debugger_sidebar_records.js", "/debugger_sidebar_dom.js", "/debugger_sidebar_threads.js", "/debugger_sidebar_watch.js", "/debugger_sidebar_observations.js", "/debugger_sidebar_mount.js", "/debugger_pause.js":
        response = (
          try Data(contentsOf: indexURL.deletingLastPathComponent().appendingPathComponent(requestURL.lastPathComponent)),
          "text/javascript; charset=utf-8", 200, [:]
        )
      case "/api/health":
        response = (try healthResponse(), "application/json; charset=utf-8", 200, [:])
      case "/api/vm-debugger":
        response = (try JSONSerialization.data(withJSONObject: [
          "schema": "reb-owned-vm-debug-session-v1", "available": false,
          "unavailable_reason": "Open a live workspace to run the owned native fixture.",
          "backend_instance_id": "stored-evidence", "session": NSNull()
        ]), "application/json; charset=utf-8", 200, [:])
      case "/api/vm-debugger/actions", "/api/vm-debugger/trace":
        response = (try JSONSerialization.data(withJSONObject: [
          "error": "Owned fixture controls require a live workspace.",
          "code": "dependency_unavailable", "details": [:]
        ]), "application/json; charset=utf-8", 503, [:])
      case "/api/native-console":
        response = (Data("{\"contract_version\":2,\"available\":false,\"state\":\"idle\",\"session_id\":null,\"message\":\"Open a live workspace to use the native console\"}".utf8), "application/json; charset=utf-8", 200, [:])
      case "/api/evidence/packages/export", "/api/evidence/packages/validate", "/api/evidence/packages/compare":
        response = (try JSONSerialization.data(withJSONObject: [
          "error": "Metadata packages are unavailable in stored-evidence native mode. Open a live workspace or the browser development UI.",
          "code": "dependency_unavailable", "details": [:]
        ]), "application/json; charset=utf-8", 503, [:])
      case "/api/wasm/runs", "/api/wasm/runs/memory":
        // Offline runs execute in the Rust backend's interpreter, which the
        // stored-evidence scheme does not host.
        response = (try JSONSerialization.data(withJSONObject: [
          "error": "Offline Wasm runs need a live workspace. Nothing ran.",
          "code": "dependency_unavailable", "details": [:]
        ]), "application/json; charset=utf-8", 503, [:])
      case "/api/decoder":
        response = (try decoderService.state(), "application/json; charset=utf-8", 200, [:])
      case "/api/decoder/actions":
        guard urlSchemeTask.request.httpMethod == "POST" else {
          throw LocalHTTPError(status: 405, message: "Decoder actions require POST")
        }
        handleDecoderAction(urlSchemeTask.request, to: urlSchemeTask)
        return
      case "/api/api-collection":
        guard urlSchemeTask.request.httpMethod == nil || urlSchemeTask.request.httpMethod == "GET" else {
          throw LocalHTTPError(status: 405, message: "API Collection only supports GET on this route")
        }
        let collectionResponse = try apiCollectionResponse(
          ifNoneMatch: urlSchemeTask.request.value(forHTTPHeaderField: "If-None-Match")
        )
        response = (
          collectionResponse.0,
          "application/json; charset=utf-8",
          collectionResponse.1,
          collectionResponse.2
        )
      case "/api/api-collection/actions":
        guard urlSchemeTask.request.httpMethod == "POST" else {
          throw LocalHTTPError(status: 405, message: "API Collection actions require POST")
        }
        let collectionResponse = try replaceApiCollection(request: urlSchemeTask.request)
        response = (
          collectionResponse.0,
          "application/json; charset=utf-8",
          collectionResponse.1,
          collectionResponse.2
        )
      case "/api/local-analyst":
        guard urlSchemeTask.request.httpMethod == nil || urlSchemeTask.request.httpMethod == "GET" else {
          throw LocalHTTPError(status: 405, message: "Local Analyst Workspace only supports GET on this route")
        }
        let analystResponse = try localAnalystResponse(
          ifNoneMatch: urlSchemeTask.request.value(forHTTPHeaderField: "If-None-Match")
        )
        response = (
          analystResponse.0,
          "application/json; charset=utf-8",
          analystResponse.1,
          analystResponse.2
        )
      case "/api/local-analyst/runner":
        response = (
          try localAnalystRunnerState(),
          "application/json; charset=utf-8",
          200,
          [:]
        )
      case "/api/local-analyst/actions":
        guard urlSchemeTask.request.httpMethod == "POST" else {
          throw LocalHTTPError(status: 405, message: "Local Analyst actions require POST")
        }
        handleLocalAnalystAction(urlSchemeTask.request, to: urlSchemeTask)
        return
      case "/api/request-signal-profile":
        let profileResponse = try requestSignalProfileResponse(
          for: requestURL,
          ifNoneMatch: urlSchemeTask.request.value(forHTTPHeaderField: "If-None-Match")
        )
        response = (
          profileResponse.0,
          "application/json; charset=utf-8",
          profileResponse.1,
          profileResponse.2
        )
      case "/api/analysis/vm":
        response = (try vmAnalysisResponse(for: requestURL), "application/json; charset=utf-8", 200, [:])
      default:
        if requestURL.path.hasPrefix("/api/artifacts/") && requestURL.path.hasSuffix("/content") {
          let content = try artifactContentResponse(for: requestURL)
          response = (content.0, "application/octet-stream", 200, content.1)
        } else {
          sendError("Application resource not found", status: 404, to: urlSchemeTask)
          return
        }
      }
      send(
        response.0,
        contentType: response.1,
        status: response.2,
        headers: response.3,
        to: urlSchemeTask
      )
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, to: urlSchemeTask)
    } catch {
      sendError(error.localizedDescription, status: 500, to: urlSchemeTask)
    }
  }

  func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {
    tasks.stop(urlSchemeTask)
    // A run has no deadline, so the page that started it ending it is what
    // frees the runner when nothing is left to read its result.
    analystRunnerLock.lock()
    if activeAnalystTask == ObjectIdentifier(urlSchemeTask) {
      analystCancelRequested = true
      activeAnalystProcess?.terminate()
    }
    analystRunnerLock.unlock()
    // A page that aborts a forwarded analysis stops its backend work too.
    forwarded.removeValue(forKey: ObjectIdentifier(urlSchemeTask))?.cancel()
    decoderService.cancel(ObjectIdentifier(urlSchemeTask))
  }

  private func healthResponse() throws -> Data {
    try JSONSerialization.data(
      withJSONObject: [
        "status": "ok",
        "store": eventStoreURL.path,
        "store_exists": FileManager.default.fileExists(atPath: eventStoreURL.path),
        "trace_store": traceStoreURL.path,
        "trace_store_exists": FileManager.default.fileExists(atPath: traceStoreURL.path),
        "signal_store": signalStoreURL.path,
        "signal_store_exists": FileManager.default.fileExists(atPath: signalStoreURL.path),
        "artifact_store": artifactStoreURL.path,
        "artifact_store_exists": FileManager.default.fileExists(atPath: artifactStoreURL.path),
        "api_collection_store": apiCollectionStoreURL.path,
        "api_collection_store_exists": FileManager.default.fileExists(
          atPath: apiCollectionStoreURL.path
        ),
        "local_analyst_store": localAnalystStoreURL.path,
        "local_analyst_store_exists": FileManager.default.fileExists(
          atPath: localAnalystStoreURL.path
        ),
        "local_analyst_runner_available": FileManager.default.isExecutableFile(
          atPath: analystRunnerURL.path
        ),
        "decoder_available": decoderService.available,
        "broker_connected": brokerConnected(),
      ],
      options: []
    )
  }

  /// The collection holds the researcher's own request templates, as many,
  /// as deep and as large as they make, so it records no limits, as in the
  /// Rust backend's workspace::Kind::Collection.
  private func apiCollectionLimits() -> [String: Int] {
    [:]
  }

  private func emptyApiCollection() -> [String: Any] {
    [
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": 0,
      "updated_at_ms": 0,
      "folders": [[
        "id": 1,
        "name": "API Collection",
        "parent_id": NSNull(),
        "variables": [],
      ]],
      "requests": [],
      "limits": apiCollectionLimits(),
    ]
  }

  private func apiCollectionExactKeys(_ value: [String: Any], _ keys: Set<String>) -> Bool {
    Set(value.keys) == keys
  }

  private func apiCollectionInteger(
    _ value: Any?,
    label: String,
    minimum: Int = 0
  ) throws -> Int {
    guard let number = value as? NSNumber,
      CFGetTypeID(number) != CFBooleanGetTypeID(),
      number.doubleValue.isFinite,
      number.doubleValue.rounded(.towardZero) == number.doubleValue,
      number.doubleValue >= Double(minimum),
      number.doubleValue <= 9_007_199_254_740_991
    else {
      throw LocalHTTPError(status: 400, message: "\(label) is invalid")
    }
    return number.intValue
  }

  private func apiCollectionText(
    _ value: Any?,
    label: String,
    maximumBytes: Int,
    allowEmpty: Bool = false,
    trim: Bool = false
  ) throws -> String {
    guard let raw = value as? String else {
      throw LocalHTTPError(status: 400, message: "\(label) must be text")
    }
    let result = trim ? raw.trimmingCharacters(in: .whitespacesAndNewlines) : raw
    let containsControls = result.unicodeScalars.contains { $0.value < 0x20 || $0.value == 0x7f }
    guard (allowEmpty || !result.isEmpty), result.utf8.count <= maximumBytes, !containsControls
    else {
      throw LocalHTTPError(
        status: 400,
        message: "\(label) is empty, oversized, or contains controls"
      )
    }
    return result
  }

  private func normalizeApiCollectionVariables(_ value: Any?) throws -> [[String: Any]] {
    guard let values = value as? [[String: Any]] else {
      throw LocalHTTPError(status: 400, message: "API Collection variables are invalid")
    }
    var names = Set<String>()
    var normalized: [[String: Any]] = []
    normalized.reserveCapacity(values.count)
    for variable in values {
      guard apiCollectionExactKeys(variable, ["name", "value"]) else {
        throw LocalHTTPError(status: 400, message: "API Collection variable shape is invalid")
      }
      let name = try apiCollectionText(
        variable["name"],
        label: "API Collection variable name",
        maximumBytes: Int.max
      )
      let variableValue = try apiCollectionText(
        variable["value"],
        label: "API Collection variable value",
        maximumBytes: Int.max,
        allowEmpty: true
      )
      guard name.range(of: #"^[A-Za-z_][A-Za-z0-9_.-]*$"#, options: .regularExpression) != nil,
        names.insert(name).inserted
      else {
        throw LocalHTTPError(
          status: 400,
          message: "API Collection variable name is invalid or duplicated"
        )
      }
      normalized.append(["name": name, "value": variableValue])
    }
    return normalized.sorted { ($0["name"] as? String ?? "") < ($1["name"] as? String ?? "") }
  }

  private func normalizeApiCollectionHeaders(_ value: Any?) throws -> [[String: Any]] {
    guard let values = value as? [[String: Any]] else {
      throw LocalHTTPError(status: 400, message: "API Collection request headers are invalid")
    }
    // The HTTP client computes framing and connection headers; credentials and
    // cookies are kept as the researcher wrote them.
    let framing = Set([
      "connection", "content-length", "host", "keep-alive", "proxy-connection",
      "te", "trailer", "transfer-encoding", "upgrade",
    ])
    var names = Set<String>()
    var normalized: [[String: Any]] = []
    normalized.reserveCapacity(values.count)
    for header in values {
      guard apiCollectionExactKeys(header, ["name", "value"]) else {
        throw LocalHTTPError(status: 400, message: "API Collection request header shape is invalid")
      }
      let name = try apiCollectionText(
        header["name"],
        label: "API Collection request header name",
        maximumBytes: 128
      )
      let headerValue = try apiCollectionText(
        header["value"],
        label: "API Collection request header value",
        maximumBytes: Int.max,
        allowEmpty: true
      )
      let lowerName = name.lowercased()
      guard name.range(of: #"^[!#$%&'*+.^_`|~0-9A-Za-z-]+$"#, options: .regularExpression) != nil,
        !framing.contains(lowerName), names.insert(lowerName).inserted
      else {
        throw LocalHTTPError(status: 400, message: "API Collection request header is a framing header or invalid")
      }
      normalized.append(["name": name, "value": headerValue])
    }
    return normalized
  }

  private func normalizeApiCollectionFolder(_ value: Any?) throws -> [String: Any] {
    guard let folder = value as? [String: Any],
      apiCollectionExactKeys(folder, ["id", "name", "parent_id", "variables"])
    else {
      throw LocalHTTPError(status: 400, message: "API Collection folder shape is invalid")
    }
    let identifier = try apiCollectionInteger(folder["id"], label: "API Collection folder ID", minimum: 1)
    let parent: Any
    if folder["parent_id"] is NSNull {
      parent = NSNull()
    } else {
      parent = try apiCollectionInteger(
        folder["parent_id"],
        label: "API Collection parent folder ID",
        minimum: 1
      )
    }
    let name = try apiCollectionText(
      folder["name"],
      label: "API Collection folder name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "API Collection folder names cannot contain slashes")
    }
    return [
      "id": identifier,
      "name": name,
      "parent_id": parent,
      "variables": try normalizeApiCollectionVariables(folder["variables"]),
    ]
  }

  private func normalizeApiCollectionRequest(
    _ value: Any?,
    requireMetadata: Bool
  ) throws -> [String: Any] {
    guard let request = value as? [String: Any] else {
      throw LocalHTTPError(status: 400, message: "API Collection request shape is invalid")
    }
    var expected = Set([
      "id", "folder_id", "name", "url", "method", "headers", "body", "timeout_ms", "variables",
    ])
    if requireMetadata {
      expected.formUnion(["created_at_ms", "updated_at_ms"])
    }
    guard apiCollectionExactKeys(request, expected) else {
      throw LocalHTTPError(status: 400, message: "API Collection request shape is invalid")
    }
    let name = try apiCollectionText(
      request["name"],
      label: "API Collection request name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "API Collection request names cannot contain slashes")
    }
    guard let body = request["body"] as? String else {
      throw LocalHTTPError(status: 400, message: "API Collection request body must be text")
    }
    let timeout = try apiCollectionInteger(
      request["timeout_ms"],
      label: "API Collection request timeout",
      minimum: 100
    )
    guard timeout <= 30_000 else {
      throw LocalHTTPError(status: 400, message: "API Collection request timeout exceeds 30 seconds")
    }
    var normalized: [String: Any] = [
      "id": try apiCollectionInteger(request["id"], label: "API Collection request ID", minimum: 1),
      "folder_id": try apiCollectionInteger(
        request["folder_id"],
        label: "API Collection request folder ID",
        minimum: 1
      ),
      "name": name,
      "url": try apiCollectionText(
        request["url"],
        label: "API Collection request URL template",
        maximumBytes: Int.max,
        trim: true
      ),
      "method": try apiCollectionText(
        request["method"],
        label: "API Collection request method template",
        maximumBytes: 256,
        trim: true
      ),
      "headers": try normalizeApiCollectionHeaders(request["headers"]),
      "body": body,
      "timeout_ms": timeout,
      "variables": try normalizeApiCollectionVariables(request["variables"]),
    ]
    if requireMetadata {
      let created = try apiCollectionInteger(
        request["created_at_ms"],
        label: "API Collection request creation time"
      )
      let updated = try apiCollectionInteger(
        request["updated_at_ms"],
        label: "API Collection request update time"
      )
      guard updated >= created else {
        throw LocalHTTPError(status: 400, message: "API Collection request timestamps are invalid")
      }
      normalized["created_at_ms"] = created
      normalized["updated_at_ms"] = updated
    }
    return normalized
  }

  private func normalizeApiCollection(_ value: Any?) throws -> [String: Any] {
    guard let collection = value as? [String: Any],
      apiCollectionExactKeys(
        collection,
        ["contract_version", "document_kind", "generation", "updated_at_ms", "folders", "requests", "limits"]
      ),
      try apiCollectionInteger(collection["contract_version"], label: "API Collection contract") == 1,
      collection["document_kind"] as? String == "api-collection",
      // A document written under other limits still reads; the next save
      // records these.
      collection["limits"] is [String: Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection document contract is unsupported")
    }
    let generation = try apiCollectionInteger(collection["generation"], label: "API Collection generation")
    let updatedAt = try apiCollectionInteger(collection["updated_at_ms"], label: "API Collection update time")
    guard let rawFolders = collection["folders"] as? [Any], !rawFolders.isEmpty,
      let rawRequests = collection["requests"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection counts are invalid")
    }
    let folders = try rawFolders.map(normalizeApiCollectionFolder)
    let requests = try rawRequests.map { try normalizeApiCollectionRequest($0, requireMetadata: true) }
    var foldersByID: [Int: [String: Any]] = [:]
    for folder in folders {
      let identifier = folder["id"] as! Int
      guard foldersByID.updateValue(folder, forKey: identifier) == nil else {
        throw LocalHTTPError(status: 400, message: "API Collection folder IDs are duplicated")
      }
    }
    guard let root = foldersByID[1], root["name"] as? String == "API Collection",
      root["parent_id"] is NSNull,
      !folders.contains(where: { ($0["id"] as! Int) != 1 && $0["parent_id"] is NSNull })
    else {
      throw LocalHTTPError(status: 400, message: "API Collection root folder is invalid")
    }
    // A walk toward the root stops at a folder already known to reach it, so
    // a hierarchy of any depth is checked in linear time and a cycle is found
    // on the walk that enters it.
    var reached: Set<Int> = [1]
    var siblingNames = Set<String>()
    for folder in folders {
      let parent = folder["parent_id"] as? Int
      let siblingKey = "\(parent.map(String.init) ?? "root")\u{0}\((folder["name"] as! String).lowercased())"
      guard siblingNames.insert(siblingKey).inserted else {
        throw LocalHTTPError(status: 400, message: "API Collection folder name is duplicated")
      }
      var walked: Set<Int> = []
      var current = folder
      while !reached.contains(current["id"] as! Int) {
        guard walked.insert(current["id"] as! Int).inserted,
          let parentID = current["parent_id"] as? Int, let parentFolder = foldersByID[parentID]
        else {
          throw LocalHTTPError(status: 400, message: "API Collection folder hierarchy is invalid")
        }
        current = parentFolder
      }
      reached.formUnion(walked)
    }
    var requestIDs = Set<Int>()
    var requestNames = Set<String>()
    for request in requests {
      let identifier = request["id"] as! Int
      let folderID = request["folder_id"] as! Int
      let nameKey = "\(folderID)\u{0}\((request["name"] as! String).lowercased())"
      guard requestIDs.insert(identifier).inserted, foldersByID[folderID] != nil,
        requestNames.insert(nameKey).inserted
      else {
        throw LocalHTTPError(status: 400, message: "API Collection request ID, folder, or name is invalid")
      }
    }
    let normalized: [String: Any] = [
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": generation,
      "updated_at_ms": updatedAt,
      "folders": folders.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "requests": requests.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "limits": apiCollectionLimits(),
    ]
    if generation == 0 {
      guard updatedAt == 0, folders.count == 1,
        (root["variables"] as? [Any])?.isEmpty == true, requests.isEmpty
      else {
        throw LocalHTTPError(status: 400, message: "API Collection generation zero must be empty")
      }
    }
    return normalized
  }

  private func decodeApiCollection(_ data: Data?) throws -> [String: Any] {
    guard let data else { return emptyApiCollection() }
    do {
      return try normalizeApiCollection(JSONSerialization.jsonObject(with: data, options: []))
    } catch {
      throw LocalHTTPError(status: 500, message: "API Collection store is malformed")
    }
  }

  private func loadApiCollection() throws -> [String: Any] {
    let descriptor = Darwin.open(apiCollectionStoreURL.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    if descriptor < 0 {
      if errno == ENOENT { return emptyApiCollection() }
      throw LocalHTTPError(status: 500, message: "API Collection store could not be opened safely")
    }
    defer { Darwin.close(descriptor) }
    var metadata = stat()
    guard fstat(descriptor, &metadata) == 0,
      (metadata.st_mode & S_IFMT) == S_IFREG
    else {
      throw LocalHTTPError(status: 500, message: "API Collection store must be a regular file")
    }
    do {
      var data = Data()
      data.reserveCapacity(Int(metadata.st_size))
      var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
      while true {
        let count = Darwin.read(descriptor, &buffer, buffer.count)
        if count < 0 {
          if errno == EINTR { continue }
          throw LocalHTTPError(status: 500, message: "API Collection store could not be read")
        }
        if count == 0 { break }
        data.append(buffer, count: count)
      }
      return try decodeApiCollection(data)
    } catch let error as LocalHTTPError where error.status == 500 {
      throw error
    } catch {
      throw LocalHTTPError(status: 500, message: "API Collection store is malformed")
    }
  }

  private func apiCollectionData(_ collection: [String: Any]) throws -> Data {
    try JSONSerialization.data(withJSONObject: collection, options: [])
  }

  private func apiCollectionResponse(ifNoneMatch: String?) throws -> (Data, Int, [String: String]) {
    let collection = try loadApiCollection()
    let generation = collection["generation"] as! Int
    let etag = "\"api-collection-\(generation)\""
    if ifNoneMatch == etag {
      return (Data(), 304, ["ETag": etag])
    }
    return (try apiCollectionData(collection), 200, ["ETag": etag])
  }

  private func apiCollectionRequestBody(_ request: URLRequest) throws -> Data {
    try requestBody(request, label: "API Collection action", maximumBytes: nil)
  }

  /// A request body read whole; nil `maximumBytes` reads one of any size.
  private func requestBody(_ request: URLRequest, label: String, maximumBytes: Int?) throws -> Data {
    let fits = { (count: Int) in maximumBytes.map { count <= $0 } ?? true }
    if let body = request.httpBody {
      guard fits(body.count) else {
        throw LocalHTTPError(status: 413, message: "\(label) is oversized")
      }
      return body
    }
    guard let stream = request.httpBodyStream else {
      throw LocalHTTPError(status: 400, message: "\(label) body is missing")
    }
    stream.open()
    defer { stream.close() }
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
    while stream.hasBytesAvailable {
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count < 0 {
        throw LocalHTTPError(status: 400, message: "\(label) body could not be read")
      }
      if count == 0 { break }
      data.append(buffer, count: count)
      guard fits(data.count) else {
        throw LocalHTTPError(status: 413, message: "\(label) is oversized")
      }
    }
    return data
  }

  private func apiCollectionContent(_ collection: [String: Any]) -> [String: Any] {
    let requests = (collection["requests"] as? [[String: Any]] ?? []).map { request in
      request.filter { !["created_at_ms", "updated_at_ms"].contains($0.key) }
    }
    return ["folders": collection["folders"] ?? [], "requests": requests]
  }

  private func writeApiCollection(_ collection: [String: Any], lease: NativeWorkspaceLease) throws {
    var data = try apiCollectionData(collection)
    data.append(0x0a)
    try lease.write(data)
  }

  private func replaceApiCollection(request: URLRequest) throws -> (Data, Int, [String: String]) {
    let body: Any
    do {
      body = try JSONSerialization.jsonObject(with: apiCollectionRequestBody(request), options: [])
    } catch let error as LocalHTTPError {
      throw error
    } catch {
      throw LocalHTTPError(status: 400, message: "API Collection action body is malformed")
    }
    guard let action = body as? [String: Any],
      apiCollectionExactKeys(action, ["action", "expected_generation", "folders", "requests"]),
      action["action"] as? String == "replace_api_collection",
      let rawFolders = action["folders"] as? [Any],
      let rawRequests = action["requests"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection action is invalid")
    }
    let expectedGeneration = try apiCollectionInteger(
      action["expected_generation"],
      label: "Expected API Collection generation"
    )
    let lease = try NativeWorkspaceLease(
      at: apiCollectionStoreURL, label: "API Collection", maximumBytes: nil
    )
    defer { lease.close() }
    let current = try decodeApiCollection(lease.read())
    guard current["generation"] as? Int == expectedGeneration else {
      throw LocalHTTPError(
        status: 409,
        message: "API Collection changed in another window; refresh before saving"
      )
    }
    let folders = try rawFolders.map(normalizeApiCollectionFolder)
    let requestContents = try rawRequests.map {
      try normalizeApiCollectionRequest($0, requireMetadata: false)
    }
    let currentRequests = Dictionary(uniqueKeysWithValues:
      (current["requests"] as? [[String: Any]] ?? []).map { ($0["id"] as! Int, $0) }
    )
    let now = Int(Date().timeIntervalSince1970 * 1_000)
    let requests = requestContents.map { content -> [String: Any] in
      var result = content
      if let previous = currentRequests[content["id"] as! Int] {
        result["created_at_ms"] = previous["created_at_ms"]
        let previousContent = previous.filter { !["created_at_ms", "updated_at_ms"].contains($0.key) }
        result["updated_at_ms"] = NSDictionary(dictionary: previousContent).isEqual(to: content)
          ? previous["updated_at_ms"] : now
      } else {
        result["created_at_ms"] = now
        result["updated_at_ms"] = now
      }
      return result
    }
    let candidate = try normalizeApiCollection([
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": expectedGeneration + 1,
      "updated_at_ms": now,
      "folders": folders,
      "requests": requests,
      "limits": apiCollectionLimits(),
    ])
    let result: [String: Any]
    if NSDictionary(dictionary: apiCollectionContent(candidate)).isEqual(to: apiCollectionContent(current)) {
      result = current
    } else {
      try writeApiCollection(candidate, lease: lease)
      result = candidate
    }
    let generation = result["generation"] as! Int
    return (
      try apiCollectionData(result),
      200,
      ["ETag": "\"api-collection-\(generation)\""]
    )
  }

  // The library has no byte limit and a run no deadline or size limit, as in
  // the Rust backend's workspace::Kind::Analyst.
  /// The library holds the researcher's own folders, files and variables,
  /// as many and as large as they make, so it records no limits.
  private func localAnalystLimits() -> [String: Int] {
    [:]
  }

  private func emptyLocalAnalystWorkspace() -> [String: Any] {
    [
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": 0,
      "updated_at_ms": 0,
      "folders": [[
        "id": 1,
        "name": "Analyst Workspace",
        "parent_id": NSNull(),
      ]],
      "files": [],
      "limits": localAnalystLimits(),
    ]
  }

  private func localAnalystContent(_ value: Any?) throws -> (String, Int) {
    guard let content = value as? String else {
      throw LocalHTTPError(status: 400, message: "Analyst file content must be text")
    }
    let controls = content.unicodeScalars.contains {
      $0.value < 0x20 && ![0x09, 0x0a, 0x0d].contains($0.value)
    }
    guard !controls else {
      throw LocalHTTPError(status: 400, message: "Analyst file content contains controls")
    }
    return (content, content.utf8.count)
  }

  private func normalizeLocalAnalystFolder(_ value: Any?) throws -> [String: Any] {
    guard let folder = value as? [String: Any],
      apiCollectionExactKeys(folder, ["id", "name", "parent_id"])
    else {
      throw LocalHTTPError(status: 400, message: "Analyst folder shape is invalid")
    }
    let parent: Any
    if folder["parent_id"] is NSNull {
      parent = NSNull()
    } else {
      parent = try apiCollectionInteger(
        folder["parent_id"],
        label: "Analyst parent folder ID",
        minimum: 1
      )
    }
    let name = try apiCollectionText(
      folder["name"],
      label: "Analyst folder name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "Analyst folder names cannot contain slashes")
    }
    return [
      "id": try apiCollectionInteger(folder["id"], label: "Analyst folder ID", minimum: 1),
      "name": name,
      "parent_id": parent,
    ]
  }

  private func normalizeLocalAnalystFile(
    _ value: Any?,
    requireMetadata: Bool
  ) throws -> [String: Any] {
    guard let file = value as? [String: Any] else {
      throw LocalHTTPError(status: 400, message: "Analyst file shape is invalid")
    }
    var keys: Set<String> = ["id", "folder_id", "name", "kind", "language", "content"]
    if requireMetadata {
      keys.formUnion(["content_bytes", "created_at_ms", "updated_at_ms"])
    }
    guard apiCollectionExactKeys(file, keys) else {
      throw LocalHTTPError(status: 400, message: "Analyst file shape is invalid")
    }
    let kind = try apiCollectionText(
      file["kind"], label: "Analyst file kind", maximumBytes: 32
    )
    let language = try apiCollectionText(
      file["language"], label: "Analyst file language", maximumBytes: 32
    )
    guard ["analyst-script", "scratchpad"].contains(kind),
      ["javascript", "json", "markdown", "text"].contains(language),
      kind != "analyst-script" || language == "javascript"
    else {
      throw LocalHTTPError(status: 400, message: "Analyst file kind or language is invalid")
    }
    let name = try apiCollectionText(
      file["name"], label: "Analyst file name", maximumBytes: 128, trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "Analyst file names cannot contain slashes")
    }
    let content = try localAnalystContent(file["content"])
    var result: [String: Any] = [
      "id": try apiCollectionInteger(file["id"], label: "Analyst file ID", minimum: 1),
      "folder_id": try apiCollectionInteger(
        file["folder_id"], label: "Analyst file folder ID", minimum: 1
      ),
      "name": name,
      "kind": kind,
      "language": language,
      "content": content.0,
      "content_bytes": content.1,
    ]
    if requireMetadata {
      guard try apiCollectionInteger(
        file["content_bytes"], label: "Analyst file byte count"
      ) == content.1 else {
        throw LocalHTTPError(status: 400, message: "Analyst file byte count is invalid")
      }
      let created = try apiCollectionInteger(
        file["created_at_ms"], label: "Analyst file creation time"
      )
      let updated = try apiCollectionInteger(
        file["updated_at_ms"], label: "Analyst file update time"
      )
      guard updated >= created else {
        throw LocalHTTPError(status: 400, message: "Analyst file timestamps are invalid")
      }
      result["created_at_ms"] = created
      result["updated_at_ms"] = updated
    }
    return result
  }

  private func normalizeLocalAnalystWorkspace(_ value: Any?) throws -> [String: Any] {
    guard let document = value as? [String: Any],
      apiCollectionExactKeys(
        document,
        ["contract_version", "document_kind", "generation", "updated_at_ms", "folders", "files", "limits"]
      ),
      try apiCollectionInteger(document["contract_version"], label: "Analyst contract version") == 1,
      document["document_kind"] as? String == "local-analyst-workspace",
      // A document written under other limits still reads; the next save
      // records these.
      document["limits"] is [String: Any],
      let rawFolders = document["folders"] as? [Any],
      !rawFolders.isEmpty,
      let rawFiles = document["files"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst workspace document contract is invalid")
    }
    let generation = try apiCollectionInteger(
      document["generation"], label: "Analyst workspace generation"
    )
    let updatedAt = try apiCollectionInteger(
      document["updated_at_ms"], label: "Analyst workspace update time"
    )
    let folders = try rawFolders.map(normalizeLocalAnalystFolder)
    let files = try rawFiles.map { try normalizeLocalAnalystFile($0, requireMetadata: true) }
    var foldersByID: [Int: [String: Any]] = [:]
    for folder in folders {
      let identifier = folder["id"] as! Int
      guard foldersByID[identifier] == nil else {
        throw LocalHTTPError(status: 400, message: "Analyst folder IDs are duplicated")
      }
      foldersByID[identifier] = folder
    }
    guard let root = foldersByID[1], root["parent_id"] is NSNull,
      root["name"] as? String == "Analyst Workspace",
      !folders.contains(where: { ($0["id"] as! Int) != 1 && $0["parent_id"] is NSNull })
    else {
      throw LocalHTTPError(status: 400, message: "Analyst root folder is invalid")
    }
    // A folder reaches the root without a cycle once; a walk stops at a
    // folder already reached, so a hierarchy of any depth is checked in
    // linear time and a cycle is found on the walk that enters it.
    var reached: Set<Int> = []
    for folder in folders {
      var walked: Set<Int> = []
      var path: [Int] = []
      var current = folder
      while !reached.contains(current["id"] as! Int) {
        let identifier = current["id"] as! Int
        guard walked.insert(identifier).inserted else {
          throw LocalHTTPError(status: 400, message: "Analyst folder hierarchy is invalid")
        }
        path.append(identifier)
        if current["parent_id"] is NSNull { break }
        guard let parent = foldersByID[current["parent_id"] as! Int] else {
          throw LocalHTTPError(status: 400, message: "Analyst folder hierarchy is invalid")
        }
        current = parent
      }
      reached.formUnion(path)
    }
    var siblingNames = Set<String>()
    for folder in folders {
      let parent = folder["parent_id"] is NSNull ? "root" : String(folder["parent_id"] as! Int)
      let key = "\(parent)\u{0}\((folder["name"] as! String).lowercased())"
      guard siblingNames.insert(key).inserted else {
        throw LocalHTTPError(status: 400, message: "Analyst sibling name is duplicated")
      }
    }
    var fileIDs = Set<Int>()
    for file in files {
      let identifier = file["id"] as! Int
      let folderID = file["folder_id"] as! Int
      let key = "\(folderID)\u{0}\((file["name"] as! String).lowercased())"
      guard fileIDs.insert(identifier).inserted, foldersByID[folderID] != nil,
        siblingNames.insert(key).inserted
      else {
        throw LocalHTTPError(status: 400, message: "Analyst file ID, folder, or name is invalid")
      }
    }
    let normalized: [String: Any] = [
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": generation,
      "updated_at_ms": updatedAt,
      "folders": folders.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "files": files.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "limits": localAnalystLimits(),
    ]
    if generation == 0 {
      guard updatedAt == 0, folders.count == 1, files.isEmpty else {
        throw LocalHTTPError(status: 400, message: "Analyst workspace generation zero must be empty")
      }
    }
    return normalized
  }

  private func decodeLocalAnalyst(_ data: Data?) throws -> [String: Any] {
    guard let data else { return emptyLocalAnalystWorkspace() }
    do {
      return try normalizeLocalAnalystWorkspace(JSONSerialization.jsonObject(with: data))
    } catch {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store is malformed")
    }
  }

  private func loadLocalAnalyst() throws -> [String: Any] {
    let descriptor = Darwin.open(localAnalystStoreURL.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    if descriptor < 0 {
      if errno == ENOENT { return emptyLocalAnalystWorkspace() }
      throw LocalHTTPError(status: 500, message: "Analyst workspace store could not be opened safely")
    }
    defer { Darwin.close(descriptor) }
    var metadata = stat()
    guard fstat(descriptor, &metadata) == 0,
      (metadata.st_mode & S_IFMT) == S_IFREG
    else {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store must be a regular file")
    }
    do {
      var data = Data()
      data.reserveCapacity(Int(metadata.st_size))
      var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
      while true {
        let count = Darwin.read(descriptor, &buffer, buffer.count)
        if count < 0 {
          if errno == EINTR { continue }
          throw LocalHTTPError(status: 500, message: "Analyst workspace store could not be read")
        }
        if count == 0 { break }
        data.append(buffer, count: count)
      }
      return try decodeLocalAnalyst(data)
    } catch let error as LocalHTTPError where error.status == 500 {
      throw error
    } catch {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store is malformed")
    }
  }

  private func localAnalystResponse(ifNoneMatch: String?) throws -> (Data, Int, [String: String]) {
    let workspace = try loadLocalAnalyst()
    let generation = workspace["generation"] as! Int
    let etag = "\"local-analyst-\(generation)\""
    if ifNoneMatch == etag { return (Data(), 304, ["ETag": etag]) }
    return (
      try JSONSerialization.data(withJSONObject: workspace),
      200,
      ["ETag": etag]
    )
  }

  private func writeLocalAnalyst(_ workspace: [String: Any], lease: NativeWorkspaceLease) throws {
    var data = try JSONSerialization.data(withJSONObject: workspace)
    data.append(0x0a)
    try lease.write(data)
  }

  private func replaceLocalAnalyst(_ action: [String: Any]) throws -> (Data, Int, [String: String]) {
    guard apiCollectionExactKeys(action, ["action", "expected_generation", "folders", "files"]),
      action["action"] as? String == "replace_local_analyst_workspace",
      let rawFolders = action["folders"] as? [Any],
      let rawFiles = action["files"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst workspace action is invalid")
    }
    let expected = try apiCollectionInteger(
      action["expected_generation"], label: "Expected analyst workspace generation"
    )
    let lease = try NativeWorkspaceLease(
      at: localAnalystStoreURL, label: "Analyst workspace", maximumBytes: nil
    )
    defer { lease.close() }
    let current = try decodeLocalAnalyst(lease.read())
    guard current["generation"] as? Int == expected else {
      throw LocalHTTPError(
        status: 409,
        message: "Analyst workspace changed in another window; refresh before saving"
      )
    }
    let folders = try rawFolders.map(normalizeLocalAnalystFolder)
    let contents = try rawFiles.map { try normalizeLocalAnalystFile($0, requireMetadata: false) }
    let existing = Dictionary(uniqueKeysWithValues:
      (current["files"] as? [[String: Any]] ?? []).map { ($0["id"] as! Int, $0) }
    )
    let now = Int(Date().timeIntervalSince1970 * 1_000)
    let files = contents.map { content -> [String: Any] in
      var result = content
      if let previous = existing[content["id"] as! Int] {
        result["created_at_ms"] = previous["created_at_ms"]
        let previousContent = previous.filter {
          !["content_bytes", "created_at_ms", "updated_at_ms"].contains($0.key)
        }
        let currentContent = content.filter { $0.key != "content_bytes" }
        result["updated_at_ms"] = NSDictionary(dictionary: previousContent).isEqual(to: currentContent)
          ? previous["updated_at_ms"] : now
      } else {
        result["created_at_ms"] = now
        result["updated_at_ms"] = now
      }
      return result
    }
    let candidate = try normalizeLocalAnalystWorkspace([
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": expected + 1,
      "updated_at_ms": now,
      "folders": folders,
      "files": files,
      "limits": localAnalystLimits(),
    ])
    let candidateContent = ["folders": candidate["folders"]!, "files": candidate["files"]!]
    let currentContent = ["folders": current["folders"]!, "files": current["files"]!]
    let result: [String: Any]
    if NSDictionary(dictionary: candidateContent).isEqual(to: currentContent) {
      result = current
    } else {
      try writeLocalAnalyst(candidate, lease: lease)
      result = candidate
    }
    let generation = result["generation"] as! Int
    return (
      try JSONSerialization.data(withJSONObject: result),
      200,
      ["ETag": "\"local-analyst-\(generation)\""]
    )
  }

  private func localAnalystRunnerState() throws -> Data {
    analystRunnerLock.lock()
    let activeRunID: Any = activeAnalystRunID ?? NSNull()
    analystRunnerLock.unlock()
    return try JSONSerialization.data(
      withJSONObject: [
        "protocol_version": 1,
        "available": FileManager.default.isExecutableFile(atPath: analystRunnerURL.path)
          && FileManager.default.isReadableFile(atPath: analystRunnerCoreURL.path),
        "active_run_id": activeRunID,
        "limits": localAnalystLimits(),
      ]
    )
  }

  private func normalizeLocalAnalystRun(_ action: [String: Any]) throws -> (Data, Int) {
    guard try apiCollectionInteger(action["protocol_version"], label: "Analyst protocol version") == 2
    else {
      throw LocalHTTPError(
        status: 400,
        message: "Analyst runs use protocol 2, which names the selected artifact by artifact_id and sha256"
      )
    }
    guard apiCollectionExactKeys(
      action,
      [
        "action", "protocol_version", "run_id", "script_id", "library_generation",
        "source", "variables", "evidence", "confirmed", "confirmed_sensitive",
      ]
    ), action["action"] as? String == "run_local_analyst_script",
      action["confirmed"] as? Bool == true,
      let confirmedSensitive = action["confirmed_sensitive"] as? Bool,
      let source = action["source"] as? String,
      !source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      let variables = action["variables"] as? [String: Any],
      var evidence = action["evidence"] as? [String: Any],
      apiCollectionExactKeys(
        evidence,
        [
          "events", "artifacts", "trace_edges", "signal_profiles", "vm_analysis",
          "selected_artifact", "summary",
        ]
      ),
      evidence["events"] is [Any], evidence["artifacts"] is [Any],
      evidence["trace_edges"] is [Any], evidence["signal_profiles"] is [Any],
      evidence["vm_analysis"] is NSNull || evidence["vm_analysis"] is [String: Any],
      evidence["selected_artifact"] is NSNull || evidence["selected_artifact"] is [String: Any],
      evidence["summary"] is [String: Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst run action is malformed")
    }
    let runID = try apiCollectionInteger(action["run_id"], label: "Analyst run ID", minimum: 1)
    let scriptID = try apiCollectionInteger(
      action["script_id"], label: "Analyst script ID", minimum: 1
    )
    let generation = try apiCollectionInteger(
      action["library_generation"], label: "Analyst library generation"
    )
    // Private variables are the researcher's own values, of any number and
    // size; each is a named text value.
    for (name, rawValue) in variables {
      guard name.range(of: #"^[A-Za-z_][A-Za-z0-9_.-]*$"#, options: .regularExpression) != nil,
        rawValue is String
      else {
        throw LocalHTTPError(status: 400, message: "Analyst variable name or value is invalid")
      }
    }
    let workspace = try loadLocalAnalyst()
    guard workspace["generation"] as? Int == generation,
      let script = (workspace["files"] as? [[String: Any]])?.first(where: {
        $0["id"] as? Int == scriptID
      }),
      script["kind"] as? String == "analyst-script",
      script["language"] as? String == "javascript",
      script["content"] as? String == source
    else {
      throw LocalHTTPError(
        status: 409,
        message: "Only the current saved JavaScript analyst script can execute"
      )
    }
    // The script reads the stored, SHA-256 verified bytes of the artifact the
    // page selected, whatever their size, and its manifest record.
    var selectedBytes = Data()
    if let reference = evidence["selected_artifact"] as? [String: Any] {
      guard apiCollectionExactKeys(reference, ["artifact_id", "sha256"]),
        let artifactID = reference["artifact_id"] as? String,
        let sha256 = reference["sha256"] as? String,
        sha256.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil
      else {
        throw LocalHTTPError(status: 400, message: "Analyst selected artifact reference is invalid")
      }
      guard let artifact = try artifactEntries().first(where: {
        $0["artifact_id"] as? String == artifactID
      }) else {
        throw LocalHTTPError(status: 404, message: "Artifact not found")
      }
      // The kinds Sources never lists are read only with their own evidence,
      // never by a script, as in the Rust backend's analyst::Run::admit.
      guard ![
        "canvas_data_url", "request_body", "request_target", "request_headers",
        "response_headers", "cookie_list", "stack",
      ].contains(artifact["kind"] as? String ?? "") else {
        throw LocalHTTPError(
          status: 400,
          message: "Only an artifact Sources lists can be a run's selected artifact"
        )
      }
      guard artifact["sha256"] as? String == sha256 else {
        throw LocalHTTPError(
          status: 409,
          message: "The selected artifact changed; select it again before running"
        )
      }
      guard artifact["sensitive"] as? Bool != true || confirmedSensitive else {
        throw LocalHTTPError(
          status: 400,
          message: "Confirm inclusion of sensitive selected artifact bytes before running"
        )
      }
      selectedBytes = try verifiedArtifactBytes(artifact)
      var metadata: [String: Any] = [:]
      for field in [
        "protocol_version", "artifact_id", "session_id", "navigation_id", "frame_id",
        "parent_artifact_id", "creator_event_id", "execution_context_id", "capture_origin",
        "kind", "origin", "url", "mime_type", "byte_size", "sha256", "sensitive",
      ] {
        if let value = artifact[field], !(value is NSNull) { metadata[field] = value }
      }
      metadata["byte_size"] = selectedBytes.count
      evidence["selected_artifact"] = metadata
    }
    let runnerInput: [String: Any] = [
      "protocol_version": 2,
      "run_id": runID,
      "script_id": scriptID,
      "library_generation": generation,
      "source": source,
      "variables": variables,
      "evidence": evidence,
    ]
    // Runner input v2: one JSON line, then the selected artifact's bytes.
    var data = try JSONSerialization.data(withJSONObject: runnerInput)
    data.reserveCapacity(data.count + 1 + selectedBytes.count)
    data.append(0x0a)
    data.append(selectedBytes)
    return (data, runID)
  }

  /// A stored artifact's whole content, checked against its manifest's byte
  /// size and SHA-256 before anything reads it.
  private func verifiedArtifactBytes(_ artifact: [String: Any]) throws -> Data {
    guard let byteSize = artifact["byte_size"] as? Int,
      let sha256 = artifact["sha256"] as? String
    else {
      throw LocalHTTPError(status: 500, message: "Artifact manifest record is malformed")
    }
    let data = try Data(contentsOf: artifactContentURL(artifact), options: .mappedIfSafe)
    guard data.count == byteSize,
      SHA256.hash(data: data).map({ String(format: "%02x", $0) }).joined() == sha256
    else {
      throw LocalHTTPError(status: 500, message: "Artifact content does not match its manifest")
    }
    return data
  }

  private func localAnalystFailure(
    action: [String: Any],
    outcome: String,
    message: String,
    duration: Int
  ) throws -> Data {
    try JSONSerialization.data(
      withJSONObject: [
        "protocol_version": 1,
        "run_id": action["run_id"] ?? 0,
        "script_id": action["script_id"] ?? 0,
        "library_generation": action["library_generation"] ?? 0,
        "ok": false,
        "outcome": outcome,
        "result_type": "error",
        "result_text": "",
        "result_truncated": false,
        "logs": [],
        "logs_truncated": false,
        "duration_ms": max(duration, 0),
        "error": message,
      ]
    )
  }

  private func validateLocalAnalystResult(
    _ data: Data,
    action: [String: Any]
  ) throws -> Data {
    guard let result = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      apiCollectionExactKeys(
        result,
        [
          "protocol_version", "run_id", "script_id", "library_generation", "ok", "outcome",
          "result_type", "result_text", "result_truncated", "logs", "logs_truncated",
          "duration_ms", "error",
        ]
      ),
      try apiCollectionInteger(result["protocol_version"], label: "Analyst result protocol") == 1,
      try apiCollectionInteger(result["run_id"], label: "Analyst result run ID")
        == apiCollectionInteger(action["run_id"], label: "Analyst run ID"),
      try apiCollectionInteger(result["script_id"], label: "Analyst result script ID")
        == apiCollectionInteger(action["script_id"], label: "Analyst script ID"),
      try apiCollectionInteger(result["library_generation"], label: "Analyst result generation")
        == apiCollectionInteger(action["library_generation"], label: "Analyst generation"),
      let ok = result["ok"] as? Bool,
      let outcome = result["outcome"] as? String,
      ["completed", "failed", "cancelled"].contains(outcome),
      ok == (outcome == "completed"),
      let resultType = result["result_type"] as? String, resultType.utf8.count <= 64,
      result["result_text"] is String,
      result["result_truncated"] is Bool,
      let logs = result["logs"] as? [[String: Any]],
      result["logs_truncated"] is Bool,
      (try? apiCollectionInteger(result["duration_ms"], label: "Analyst duration")) != nil,
      let error = result["error"] as? String,
      ok ? error.isEmpty : !error.isEmpty
    else {
      throw LocalHTTPError(status: 422, message: "Analyst runner returned a malformed result")
    }
    for log in logs {
      guard apiCollectionExactKeys(log, ["level", "text"]),
        let level = log["level"] as? String,
        ["log", "info", "warn", "error"].contains(level),
        log["text"] is String
      else {
        throw LocalHTTPError(status: 422, message: "Analyst runner returned a malformed log")
      }
    }
    return data
  }

  /// Runs until the script settles, the researcher cancels it, or the page
  /// that asked goes away (`task`); there is no deadline.
  private func runLocalAnalyst(
    _ action: [String: Any],
    task: ObjectIdentifier
  ) throws -> Data {
    guard FileManager.default.isExecutableFile(atPath: analystRunnerURL.path),
      FileManager.default.isReadableFile(atPath: analystRunnerCoreURL.path)
    else {
      throw LocalHTTPError(status: 409, message: "Packaged local analyst runner is unavailable")
    }
    let normalized = try normalizeLocalAnalystRun(action)
    let process = Process()
    process.executableURL = analystRunnerURL
    process.arguments = [analystRunnerCoreURL.path]
    process.environment = ["LANG": "C", "LC_ALL": "C", "TZ": "UTC"]
    let inputPipe = Pipe()
    let outputPipe = Pipe()
    let errorPipe = Pipe()
    process.standardInput = inputPipe
    process.standardOutput = outputPipe
    process.standardError = errorPipe
    let terminated = DispatchSemaphore(value: 0)
    process.terminationHandler = { _ in terminated.signal() }
    analystRunnerLock.lock()
    guard activeAnalystProcess == nil else {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 409, message: "Another local analyst script is already running")
    }
    do {
      try process.run()
      activeAnalystProcess = process
      activeAnalystRunID = normalized.1
      activeAnalystTask = task
      analystCancelRequested = false
      analystRunnerLock.unlock()
    } catch {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 500, message: "Could not start the packaged analyst runner")
    }

    let outputGroup = DispatchGroup()
    let outputLock = NSLock()
    var output = Data()
    var errorOutput = Data()
    outputGroup.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      let data = outputPipe.fileHandleForReading.readDataToEndOfFile()
      outputLock.lock()
      output = data
      outputLock.unlock()
      outputGroup.leave()
    }
    outputGroup.enter()
    DispatchQueue.global(qos: .utility).async {
      let data = errorPipe.fileHandleForReading.readDataToEndOfFile()
      outputLock.lock()
      errorOutput = data
      outputLock.unlock()
      outputGroup.leave()
    }
    let started = Date()
    // The input is written apart from this wait, so a runner that never reads
    // it can still be cancelled. A write after the runner ended fails with
    // EPIPE instead of signalling this app.
    let input = inputPipe.fileHandleForWriting
    _ = fcntl(input.fileDescriptor, F_SETNOSIGPIPE, 1)
    DispatchQueue.global(qos: .userInitiated).async {
      try? input.write(contentsOf: normalized.0)
      try? input.close()
    }
    terminated.wait()
    // Ending the runner closes its output, unless something it started still
    // holds the pipe. The slot is released either way.
    let drained = outputGroup.wait(timeout: .now() + 1) == .success
    let duration = Int(Date().timeIntervalSince(started) * 1_000)
    analystRunnerLock.lock()
    let cancelled = analystCancelRequested && activeAnalystProcess === process
    if activeAnalystProcess === process {
      activeAnalystProcess = nil
      activeAnalystRunID = nil
      activeAnalystTask = nil
      analystCancelRequested = false
    }
    analystRunnerLock.unlock()
    if cancelled {
      return try localAnalystFailure(
        action: action,
        outcome: "cancelled",
        message: "Analyst script cancelled",
        duration: duration
      )
    }
    if !drained {
      return try localAnalystFailure(
        action: action,
        outcome: "failed",
        message: "The analyst runner ended without closing its output",
        duration: duration
      )
    }
    outputLock.lock()
    let result = output
    let diagnostic = String(decoding: errorOutput, as: UTF8.self)
    outputLock.unlock()
    guard !result.isEmpty else {
      throw LocalHTTPError(
        status: 422,
        message: diagnostic.isEmpty ? "Analyst runner returned no result" : diagnostic
      )
    }
    return try validateLocalAnalystResult(result, action: action)
  }

  private func cancelLocalAnalyst(_ action: [String: Any]) throws -> Data {
    guard apiCollectionExactKeys(action, ["action", "run_id"]),
      action["action"] as? String == "cancel_local_analyst_script"
    else {
      throw LocalHTTPError(status: 400, message: "Analyst cancellation action is invalid")
    }
    let runID = try apiCollectionInteger(action["run_id"], label: "Analyst run ID", minimum: 1)
    analystRunnerLock.lock()
    guard let process = activeAnalystProcess, activeAnalystRunID == runID else {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 409, message: "The selected analyst run is no longer active")
    }
    analystCancelRequested = true
    process.terminate()
    analystRunnerLock.unlock()
    return try JSONSerialization.data(
      withJSONObject: ["ok": true, "run_id": runID, "cancel_requested": true]
    )
  }

  private func handleDecoderAction(
    _ request: URLRequest,
    to task: WKURLSchemeTask
  ) {
    let action: [String: Any]
    do {
      let body = try requestBody(request, label: "Decoder action", maximumBytes: nil)
      guard let parsed = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
        throw LocalHTTPError(status: 400, message: "Decoder action body is malformed")
      }
      action = parsed
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, to: task)
      return
    } catch {
      sendError("Decoder action body is malformed", status: 400, to: task)
      return
    }
    decoderService.action(action, task: ObjectIdentifier(task)) { result in
      switch result {
      case .success(let data):
        self.send(
          data,
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
      case .failure(let error as NativeDecoderError):
        self.sendError(error.message, status: error.status, to: task)
      case .failure(let error):
        self.sendError(error.localizedDescription, status: 500, to: task)
      }
    }
  }

  private func handleLocalAnalystAction(
    _ request: URLRequest,
    to task: WKURLSchemeTask
  ) {
    let action: [String: Any]
    do {
      let body = try requestBody(request, label: "Analyst action", maximumBytes: nil)
      guard let value = try JSONSerialization.jsonObject(with: body) as? [String: Any],
        let kind = value["action"] as? String
      else {
        throw LocalHTTPError(status: 400, message: "Analyst action body is malformed")
      }
      action = value
      if kind == "replace_local_analyst_workspace" {
        let response = try replaceLocalAnalyst(value)
        send(
          response.0,
          contentType: "application/json; charset=utf-8",
          status: response.1,
          headers: response.2,
          to: task
        )
        return
      }
      if kind == "cancel_local_analyst_script" {
        send(
          try cancelLocalAnalyst(value),
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
        return
      }
      guard kind == "run_local_analyst_script" else {
        throw LocalHTTPError(status: 400, message: "Analyst workspace action is invalid")
      }
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, to: task)
      return
    } catch {
      sendError(error.localizedDescription, status: 500, to: task)
      return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      do {
        self.send(
          try self.runLocalAnalyst(action, task: ObjectIdentifier(task)),
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
      } catch let error as LocalHTTPError {
        self.sendError(error.message, status: error.status, to: task)
      } catch {
        self.sendError(error.localizedDescription, status: 500, to: task)
      }
    }
  }

  private func eventPollOverlay() -> StoredEvidenceBackend.Overlay {
    let connected = brokerConnected()
    let mode = captureMode()
    // An ended session opened for review captures nothing more.
    let ended = stores.endedSession != nil
    return StoredEvidenceBackend.Overlay(
      fields: ["broker_connected": connected, "capture_mode": mode, "session_ended": ended],
      tag: "\(mode)-\(connected ? 1 : 0)-\(ended ? 1 : 0)")
  }

  private func artifactEntries() throws -> [[String: Any]] {
    let manifestURL = artifactStoreURL.appendingPathComponent("manifest.jsonl")
    guard FileManager.default.fileExists(atPath: manifestURL.path) else {
      return []
    }
    let contents = try String(contentsOf: manifestURL, encoding: .utf8)
    var artifacts: [[String: Any]] = []
    var artifactIDs = Set<String>()
    for line in contents.split(whereSeparator: \Character.isNewline) {
      let value = try JSONSerialization.jsonObject(with: Data(line.utf8), options: [])
      guard let artifact = value as? [String: Any], isValidArtifact(artifact) else {
        throw artifactError("The artifact manifest contains a malformed record")
      }
      guard let artifactID = artifact["artifact_id"] as? String,
        artifactIDs.insert(artifactID).inserted
      else {
        throw artifactError("The artifact manifest contains a duplicate artifact ID")
      }
      artifacts.append(artifact)
    }
    return artifacts
  }

  private func isValidArtifact(_ artifact: [String: Any]) -> Bool {
    guard let protocolVersion = artifact["protocol_version"] as? NSNumber,
      CFGetTypeID(protocolVersion) != CFBooleanGetTypeID(),
      protocolVersion.stringValue == "1",
      let kind = artifact["kind"] as? String,
      Set([
        "javascript", "wasm", "source_map", "response_body", "canvas_data_url", "request_body",
        "request_target",
        "request_headers", "response_headers", "cookie_list", "stack",
      ]).contains(kind),
      let url = artifact["url"] as? String,
      !url.isEmpty,
      let mimeType = artifact["mime_type"] as? String,
      !mimeType.isEmpty,
      let byteSize = artifact["byte_size"] as? NSNumber,
      CFGetTypeID(byteSize) != CFBooleanGetTypeID(),
      byteSize.stringValue.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      Int(byteSize.stringValue) != nil,
      let sha256 = artifact["sha256"] as? String,
      sha256.range(of: #"^[0-9a-f]{64}$"#, options: .regularExpression) != nil,
      let sensitive = artifact["sensitive"] as? Bool,
      sensitive
        == [
          "response_body", "canvas_data_url", "request_body", "request_target", "request_headers",
          "response_headers", "cookie_list",
        ].contains(kind),
      artifact["content_path"] as? String == "blobs/\(sha256).bin"
    else {
      return false
    }
    let identifiersValid = [
      "artifact_id", "session_id", "navigation_id", "frame_id", "parent_artifact_id",
      "creator_event_id",
    ].allSatisfy { field in
      guard let value = artifact[field] as? String,
        value.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil
      else {
        return false
      }
      return UInt64(value) != nil
    }
    guard identifiersValid else { return false }
    let hasExecutionContext = artifact["execution_context_id"] != nil
    let hasCaptureOrigin = artifact["capture_origin"] != nil
    // Request content, header blocks and cookie lists exist only as the native
    // network v2 and v3 artifacts their browser network record created;
    // validate_artifact in evidence.rs applies the same rules.
    let networkRequest = [
      "request_body", "request_target", "request_headers", "response_headers", "cookie_list",
    ].contains(kind)
    guard hasExecutionContext == hasCaptureOrigin, hasCaptureOrigin || !networkRequest else {
      return false
    }
    if hasExecutionContext {
      guard let executionContextID = artifact["execution_context_id"] as? String,
        executionContextID.range(
          of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
        UInt64(executionContextID) != nil,
        let captureOrigin = artifact["capture_origin"] as? String,
        Set([
          "unknown", "network_response", "dynamic_javascript", "webassembly_compile",
          "webassembly_module", "webassembly_instantiate",
          "canvas_to_data_url", "network_request", "request_stack", "stack_script",
          "compiled_script",
        ]).contains(captureOrigin),
        networkRequest == (captureOrigin == "network_request"),
        (kind == "stack") == (captureOrigin == "request_stack"),
        captureOrigin != "stack_script" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "network_request"
          || (executionContextID == "0" && artifact["creator_event_id"] as? String != "0"),
        captureOrigin != "dynamic_javascript" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "compiled_script" || (kind == "javascript" && executionContextID != "0"),
        !captureOrigin.hasPrefix("webassembly_") || (kind == "wasm" && executionContextID != "0")
      else {
        return false
      }
      if captureOrigin == "canvas_to_data_url"
        && (kind != "canvas_data_url" || executionContextID != "0")
      {
        return false
      }
    }
    return true
  }

  private func artifactError(_ message: String) -> NSError {
    NSError(
      domain: "OriginTrace",
      code: 3,
      userInfo: [NSLocalizedDescriptionKey: message]
    )
  }

  private func artifactContentResponse(for requestURL: URL) throws -> (Data, [String: String]) {
    let components = requestURL.path.split(separator: "/")
    guard components.count == 4,
      components[0] == "api",
      components[1] == "artifacts",
      components[3] == "content"
    else {
      throw NSError(
        domain: "OriginTrace",
        code: 4,
        userInfo: [NSLocalizedDescriptionKey: "Invalid artifact content path"]
      )
    }
    let artifactID = String(components[2])
    guard artifactID.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let artifact = try artifactEntries().first(where: { ($0["artifact_id"] as? String) == artifactID }),
      let byteSize = artifact["byte_size"] as? Int,
      byteSize >= 0
    else {
      throw NSError(
        domain: "OriginTrace",
        code: 5,
        userInfo: [NSLocalizedDescriptionKey: "Artifact not found"]
      )
    }

    let contentURL = try artifactContentURL(artifact)
    let attributes = try FileManager.default.attributesOfItem(atPath: contentURL.path)
    guard let storedSize = attributes[.size] as? NSNumber, storedSize.intValue == byteSize else {
      throw NSError(
        domain: "OriginTrace",
        code: 7,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content does not match its manifest"]
      )
    }

    let query = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    let requestedOffset = query.first(where: { $0.name == "offset" })?.value.flatMap(Int.init) ?? 0
    let requestedLimit = query.first(where: { $0.name == "limit" })?.value.flatMap(Int.init) ?? 2 * 1024 * 1024
    let offset = max(0, requestedOffset)
    // Any range, as the Rust backend serves it: Sources reads a whole artifact in one request.
    let limit = max(requestedLimit, 1)
    guard offset <= byteSize else {
      throw NSError(
        domain: "OriginTrace",
        code: 8,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content offset exceeds byte size"]
      )
    }
    let handle = try FileHandle(forReadingFrom: contentURL)
    defer { try? handle.close() }
    try handle.seek(toOffset: UInt64(offset))
    let data = try handle.read(upToCount: min(limit, byteSize - offset)) ?? Data()
    return (
      data,
      [
        "Content-Security-Policy": "sandbox",
        "Content-Disposition": "attachment; filename=artifact.bin",
        "X-Content-Type-Options": "nosniff",
        "X-Artifact-Total-Bytes": String(byteSize),
        "X-Artifact-Offset": String(offset),
        "X-Artifact-Truncated": offset + data.count < byteSize ? "1" : "0",
      ]
    )
  }

  /// The stored file a manifest record names, refused when its path leaves
  /// the artifact store.
  private func artifactContentURL(_ artifact: [String: Any]) throws -> URL {
    guard let relativePath = artifact["content_path"] as? String else {
      throw NSError(
        domain: "OriginTrace",
        code: 5,
        userInfo: [NSLocalizedDescriptionKey: "Artifact not found"]
      )
    }
    let root = artifactStoreURL.resolvingSymlinksInPath().standardizedFileURL
    let contentURL = root.appendingPathComponent(relativePath).resolvingSymlinksInPath().standardizedFileURL
    guard contentURL.path.hasPrefix(root.path + "/") else {
      throw NSError(
        domain: "OriginTrace",
        code: 6,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content path escapes the artifact store"]
      )
    }
    return contentURL
  }

  private func vmAnalysisResponse(for requestURL: URL) throws -> Data {
    let analysisURL = artifactStoreURL
      .appendingPathComponent("analysis")
      .appendingPathComponent("vm-analysis-v1.json")
    let data = try Data(contentsOf: analysisURL)
    guard var document = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      (document["contract_version"] as? NSNumber)?.intValue == 1,
      document["document_kind"] as? String == "vm-analysis",
      var results = document["results"] as? [[String: Any]],
      var mixedFindings = document["mixed_findings"] as? [[String: Any]]
    else {
      throw artifactError("The VM analysis store contains a malformed document")
    }
    let items = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    let names = ["request_id", "session_id", "root_process_id", "root_sequence_number"]
    for name in names {
      let matches = items.filter { $0.name == name }
      guard matches.count <= 1, matches.allSatisfy({ $0.value != nil }) else {
        throw artifactError("Specify \(name) only once with a value")
      }
    }
    if names.contains(where: { name in items.contains(where: { $0.name == name }) }) {
      guard let requestID = items.first(where: { $0.name == "request_id" })?.value,
        let sessionID = items.first(where: { $0.name == "session_id" })?.value,
        let processText = items.first(where: { $0.name == "root_process_id" })?.value,
        let sequence = items.first(where: { $0.name == "root_sequence_number" })?.value,
        isCanonicalUInt64(requestID, nonzero: true),
        isCanonicalUInt64(sessionID, nonzero: true),
        isCanonicalUInt64(sequence, nonzero: true),
        isCanonicalUInt64(processText, nonzero: true), let processID = UInt32(processText)
      else {
        throw artifactError("Exact VM request selection requires request_id, session_id, root_process_id and root_sequence_number")
      }
      results = results.filter { result in
        guard let links = result["exact_request_links"] as? [[String: Any]] else { return false }
        return links.contains { link in
          guard let root = link["root_event"] as? [String: Any] else { return false }
          return link["request_id"] as? String == requestID
            && root["session_id"] as? String == sessionID
            && (root["process_id"] as? NSNumber)?.uint64Value == UInt64(processID)
            && root["sequence_number"] as? String == sequence
        }
      }
      // A linked constituent does not establish a mixed-artifact request link.
      mixedFindings = []
      document["summary"] = [
        "analyzed_artifacts": results.count,
        "candidate_count": results.filter { $0["tier"] as? String == "candidate" }.count,
        "likely_vm_count": results.filter { $0["tier"] as? String == "likely-vm" }.count,
        "failed_count": 0, "mixed_count": 0,
      ]
      document["selection"] = [
        "kind": "request", "request_id": requestID,
        "root_event": ["session_id": sessionID, "process_id": processID, "sequence_number": sequence],
        "edge_semantics": "exact-captured-response-body",
      ]
    }
    document["results"] = results
    document["mixed_findings"] = mixedFindings
    return try JSONSerialization.data(withJSONObject: document, options: [])
  }

  private func requestSignalProfileResponse(
    for requestURL: URL,
    ifNoneMatch: String?
  ) throws -> (Data, Int, [String: String]) {
    let items = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    guard let sessionID = items.first(where: { $0.name == "session_id" })?.value,
      isCanonicalUInt64(sessionID, nonzero: true),
      let requestID = items.first(where: { $0.name == "request_id" })?.value,
      isCanonicalUInt64(requestID, nonzero: true),
      let processText = items.first(where: { $0.name == "root_process_id" })?.value,
      processText.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let processID = UInt32(processText),
      let sequenceNumber = items.first(where: { $0.name == "root_sequence_number" })?.value,
      isCanonicalUInt64(sequenceNumber, nonzero: true)
    else {
      throw LocalHTTPError(
        status: 400,
        message: "Complete canonical request signal profile identity is required"
      )
    }
    let etag = resourceETag(
      at: signalStoreURL,
      state: "\(sessionID):\(requestID):\(processID):\(sequenceNumber)"
    )
    if ifNoneMatch == etag {
      return (Data(), 304, ["ETag": etag])
    }
    let profiles = try recentJSONObjects(
      at: signalStoreURL,
      limit: 10_000,
      maxRecordBytes: 8 * 1024,
      recordName: "request signal profile"
    )
    guard profiles.allSatisfy(isValidRequestSignalProfile) else {
      throw artifactError("The request signal profile store contains a malformed record")
    }
    guard let document = profiles.reversed().first(where: { profile in
      guard let root = profile["root_event"] as? [String: Any],
        let rootProcessID = root["process_id"] as? NSNumber,
        CFGetTypeID(rootProcessID) != CFBooleanGetTypeID()
      else { return false }
      return profile["session_id"] as? String == sessionID
        && profile["request_id"] as? String == requestID
        && rootProcessID.stringValue == String(processID)
        && root["sequence_number"] as? String == sequenceNumber
    }) else {
      let body = try JSONSerialization.data(
        withJSONObject: [
          "error": "No request signal profile matches the selected request"
        ],
        options: []
      )
      return (body, 404, ["ETag": etag])
    }
    let body = try JSONSerialization.data(withJSONObject: document, options: [])
    return (body, 200, ["ETag": etag])
  }

  private func resourceETag(at url: URL, state: String) -> String {
    guard
      let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
      let size = attributes[.size] as? NSNumber,
      let modified = attributes[.modificationDate] as? Date
    else {
      return "\"missing-\(state)\""
    }
    let fileNumber = (attributes[.systemFileNumber] as? NSNumber)?.uint64Value ?? 0
    return "\"\(fileNumber)-\(size.uint64Value)-\(modified.timeIntervalSince1970.bitPattern)-\(state)\""
  }

  private func isCanonicalUInt64(_ value: String, nonzero: Bool = false) -> Bool {
    guard value.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let parsed = UInt64(value)
    else { return false }
    return !nonzero || parsed != 0
  }

  private func isSignalEventReference(_ value: Any?) -> Bool {
    guard let reference = value as? [String: Any],
      Set(reference.keys) == Set(["process_id", "sequence_number"]),
      let processID = reference["process_id"] as? NSNumber,
      CFGetTypeID(processID) != CFBooleanGetTypeID(),
      processID.stringValue.range(
        of: #"^(?:0|[1-9][0-9]*)$"#,
        options: .regularExpression
      ) != nil,
      UInt32(processID.stringValue) != nil,
      let sequenceNumber = reference["sequence_number"] as? String
    else { return false }
    return isCanonicalUInt64(sequenceNumber, nonzero: true)
  }

  private func isValidRequestSignalProfile(_ profile: [String: Any]) -> Bool {
    let expectedKeys = Set([
      "protocol_version", "document_kind", "session_id", "request_id", "root_event",
      "initiator_event", "navigation_id", "frame_id", "signals", "coverage",
    ])
    let categories = Set([
      "canvas", "webgl", "web_audio", "navigator", "permissions", "storage", "webrtc", "runtime",
    ])
    guard Set(profile.keys) == expectedKeys,
      let protocolVersion = profile["protocol_version"] as? NSNumber,
      CFGetTypeID(protocolVersion) != CFBooleanGetTypeID(),
      protocolVersion.stringValue == "1",
      profile["document_kind"] as? String == "request-signal-profile",
      let sessionID = profile["session_id"] as? String,
      isCanonicalUInt64(sessionID, nonzero: true),
      let requestID = profile["request_id"] as? String,
      isCanonicalUInt64(requestID, nonzero: true),
      let navigationID = profile["navigation_id"] as? String,
      isCanonicalUInt64(navigationID),
      let frameID = profile["frame_id"] as? String,
      isCanonicalUInt64(frameID),
      isSignalEventReference(profile["root_event"]),
      profile["initiator_event"] is NSNull || isSignalEventReference(profile["initiator_event"]),
      let signals = profile["signals"] as? [[String: Any]],
      signals.count <= categories.count,
      let coverage = profile["coverage"] as? [String: Any]
    else { return false }

    var seenCategories = Set<String>()
    guard let rootEvent = profile["root_event"] as? [String: Any],
      let rootProcessID = rootEvent["process_id"] as? NSNumber
    else { return false }
    let expectedProcessID: String
    if let initiator = profile["initiator_event"] as? [String: Any],
      let initiatorProcessID = initiator["process_id"] as? NSNumber
    {
      expectedProcessID = initiatorProcessID.stringValue
    } else {
      expectedProcessID = rootProcessID.stringValue
    }
    var hasSaturatedCount = false
    for signal in signals {
      let expectedSignalKeys = Set([
        "category", "relation", "confidence", "event_count", "first_event", "last_event",
      ])
      guard Set(signal.keys) == expectedSignalKeys,
        let category = signal["category"] as? String,
        categories.contains(category),
        seenCategories.insert(category).inserted,
        let relation = signal["relation"] as? String,
        Set(["parent_chain", "same_context"]).contains(relation),
        signal["confidence"] as? String == (relation == "parent_chain" ? "observed" : "correlated"),
        let eventCount = signal["event_count"] as? String,
        isCanonicalUInt64(eventCount, nonzero: true),
        isSignalEventReference(signal["first_event"]),
        isSignalEventReference(signal["last_event"]),
        let firstEvent = signal["first_event"] as? [String: Any],
        let firstProcessID = firstEvent["process_id"] as? NSNumber,
        firstProcessID.stringValue == expectedProcessID,
        let lastEvent = signal["last_event"] as? [String: Any],
        let lastProcessID = lastEvent["process_id"] as? NSNumber,
        lastProcessID.stringValue == expectedProcessID
      else { return false }
      hasSaturatedCount = hasSaturatedCount || eventCount == String(UInt64.max)
    }

    let expectedCoverageKeys = Set([
      "parent_depth", "parent_depth_limit", "copied_from_initiator", "retention_truncated",
      "parent_depth_limited", "count_saturated",
    ])
    guard Set(coverage.keys) == expectedCoverageKeys,
      let parentDepth = coverage["parent_depth"] as? NSNumber,
      CFGetTypeID(parentDepth) != CFBooleanGetTypeID(),
      parentDepth.stringValue.range(
        of: #"^(?:0|[1-9][0-9]*)$"#,
        options: .regularExpression
      ) != nil,
      let parsedParentDepth = Int(parentDepth.stringValue),
      parsedParentDepth <= 32,
      let parentDepthLimit = coverage["parent_depth_limit"] as? NSNumber,
      CFGetTypeID(parentDepthLimit) != CFBooleanGetTypeID(),
      parentDepthLimit.stringValue == "32",
      let copied = coverage["copied_from_initiator"] as? Bool,
      coverage["retention_truncated"] is Bool,
      let parentDepthLimited = coverage["parent_depth_limited"] as? Bool,
      let countSaturated = coverage["count_saturated"] as? Bool,
      copied == !(profile["initiator_event"] is NSNull),
      !countSaturated || hasSaturatedCount,
      !parentDepthLimited || parsedParentDepth == 32
    else { return false }
    return true
  }

  private func recentJSONObjects(
    at url: URL,
    limit: Int,
    maxRecordBytes: Int,
    recordName: String
  ) throws -> [[String: Any]] {
    guard FileManager.default.fileExists(atPath: url.path), limit > 0 else { return [] }
    let handle = try FileHandle(forReadingFrom: url)
    defer { try? handle.close() }
    let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
    guard let fileSize = (attributes[.size] as? NSNumber)?.uint64Value else {
      throw artifactError("The evidence store size is unavailable")
    }

    var position = fileSize
    var suffix = Data()
    var lines: [Data] = []
    let chunkBytes = UInt64(64 * 1024)
    while position > 0 && lines.count < limit {
      let count = min(position, chunkBytes)
      position -= count
      try handle.seek(toOffset: position)
      guard var block = try handle.read(upToCount: Int(count)) else { break }
      block.append(suffix)
      let parts = block.split(separator: 10, omittingEmptySubsequences: false)
      for part in parts.dropFirst().reversed() where !isBlank(part) {
        guard part.count <= maxRecordBytes else {
          throw artifactError("The evidence store contains an oversized \(recordName)")
        }
        lines.append(Data(part))
        if lines.count == limit { break }
      }
      suffix = parts.first.map { Data($0) } ?? Data()
      if suffix.count > maxRecordBytes {
        throw artifactError("The evidence store contains an oversized \(recordName)")
      }
    }
    if position == 0 && lines.count < limit && !isBlank(suffix) {
      lines.append(suffix)
    }
    lines.reverse()
    return try lines.map { line in
      let value = try JSONSerialization.jsonObject(with: line, options: [])
      guard let object = value as? [String: Any] else {
        throw artifactError("The evidence store contains a malformed \(recordName)")
      }
      return object
    }
  }

  private func isBlank<T: DataProtocol>(_ data: T) -> Bool {
    data.allSatisfy { byte in byte == 9 || byte == 10 || byte == 13 || byte == 32 }
  }

  private func brokerConnected() -> Bool {
    guard let brokerSocketURL else { return true }
    guard
      let attributes = try? FileManager.default.attributesOfItem(atPath: brokerSocketURL.path),
      let type = attributes[.type] as? FileAttributeType
    else { return false }
    return type == .typeSocket
  }

  private func captureMode() -> String {
    if brokerSocketURL != nil || stores.endedSession != nil { return "live" }
    if demoEvidenceEnabled { return "demo" }
    return FileManager.default.fileExists(atPath: eventStoreURL.path) ? "live" : "idle"
  }

  private func sendError(_ message: String, status: Int, to task: WKURLSchemeTask) {
    let body = (try? JSONSerialization.data(withJSONObject: ["error": message], options: []))
      ?? Data("{\"error\":\"Application error\"}".utf8)
    send(body, contentType: "application/json; charset=utf-8", status: status, headers: [:], to: task)
  }

  // Every reply goes through here, from any thread. It reaches WebKit on the
  // main thread, and only while WebKit has not stopped the request.
  private func send(
    _ body: Data,
    contentType: String,
    status: Int,
    headers: [String: String],
    to task: WKURLSchemeTask
  ) {
    guard Thread.isMainThread else {
      DispatchQueue.main.async {
        self.send(body, contentType: contentType, status: status, headers: headers, to: task)
      }
      return
    }
    guard tasks.finish(task) else { return }
    forwarded.removeValue(forKey: ObjectIdentifier(task))
    guard let requestURL = task.request.url,
      let response = HTTPURLResponse(
        url: requestURL,
        statusCode: status,
        httpVersion: "HTTP/1.1",
        headerFields: [
          "Content-Type": contentType,
          "Content-Length": String(body.count),
          "Cache-Control": "no-store",
        ].merging(headers) { _, requested in requested }
      )
    else {
      task.didFailWithError(
        NSError(
          domain: "OriginTrace",
          code: 2,
          userInfo: [NSLocalizedDescriptionKey: "Could not create an application response"]
        )
      )
      return
    }
    task.didReceive(response)
    task.didReceive(body)
    task.didFinish()
  }
}

private final class OriginTraceApp: NSObject, NSApplicationDelegate, WKNavigationDelegate, NSMenuItemValidation, NSMenuDelegate {
  private var window: NSWindow?
  private weak var webView: WKWebView?
  private var contentHandler: LocalContentHandler?
  private var closeGuard: NativeCloseGuard?
  private var clientProjectExport: NativeClientProjectExport?
  private var agentBridge: NativeAgentBridge?
  private var sessionPanel: NativeSessionPanel?
  private var clientProjectSmoke: ClientProjectExportSmoke?
  private var closeSmoke: NativeCloseGuardSmoke?
  private let liveSessionCoordinator = LiveSessionCoordinator()
  private let smokeTest = ProcessInfo.processInfo.environment["REB_APP_SMOKE_TEST"] == "1"
  // The saved capture defaults and data sharing, which the start panel and
  // Settings share (Preferences.swift, with the precedence). An explicit
  // environment switch still decides for its app run.
  private lazy var preferences = PreferencesStore(
    environment: ProcessInfo.processInfo.environment, applicationSupport: originTraceSupportURL())
  // The researcher's capture mode for this app run. It starts from the
  // environment and the saved choice and follows the start panel and
  // Settings, so a later panel or reopen never replaces Metadata with the
  // default.
  private lazy var selectedCaptureMode = LiveCaptureMode.configured(
    ProcessInfo.processInfo.environment, saved: preferences.capture.mode)
  // The session options for this app run, held and saved as the mode is.
  private lazy var selectedOptions = LiveSessionOptions.configured(
    ProcessInfo.processInfo.environment, saved: preferences.capture.options)
  // Whether the session on screen may send evidence to a model provider,
  // taken from the saved setting when it starts.
  private var sessionSharing = SessionSharing()
  private var settingsWindow: SettingsWindow?
  // A --ui-url workspace is a session the app did not start, live while the
  // app runs.
  private var showsExternalSession = false
  // The panel chose this run's mode, so it decides request content over an
  // inherited REB_CAPTURE_REQUEST_CONTENT, in reopens as well.
  private var panelChoseMode = false
  // Continue Offline holds for the rest of the run: a reopen starts nothing.
  private var automaticSessionSuppressed = false
  // The panel shows a start or failure decision. Nothing starts a session
  // behind it, so a reopen while it is open changes nothing.
  private var liveSessionDecisionOpen: Bool { sessionPanel?.decisionOpen ?? false }
  private var localApplicationURL: URL?
  // The live workspace the app last opened, so its page is recognized after
  // its session ends.
  private var liveWorkspaceURL: URL?
  // The session published its workspace while the window was still loading.
  private var openLiveWorkspaceWhenLoaded = false
  // When the app last reloaded after the web content process stopped.
  private var lastContentProcessReload: Date?
  // The stores the app was started with, which the offline workspace shows
  // again once a session opened for review is left by New Live Session.
  private var configuredStores: EvidenceStores?

  func applicationDidFinishLaunching(_ notification: Notification) {
    if smokeTest {
      print("SMOKE_LAUNCH")
    }
    guard let resourcesURL = Bundle.main.resourceURL else {
      presentFatalError("Application resources are missing")
      return
    }

    configureApplicationMenu()
    configureApplicationIcon(resourcesURL: resourcesURL)

    let researchUIURL = resourcesURL.appendingPathComponent("research-ui", isDirectory: true)
    let indexURL = researchUIURL.appendingPathComponent("index.html")
    let eventStoreURL = configuredEventStore(resourcesURL: resourcesURL)
    let traceStoreURL = configuredTraceStore(eventStoreURL: eventStoreURL)
    let signalStoreURL = configuredSignalStore(eventStoreURL: eventStoreURL)
    let artifactStoreURL = configuredArtifactStore(eventStoreURL: eventStoreURL)
    let apiCollectionStoreURL = configuredApiCollectionStore()
    let localAnalystStoreURL = configuredLocalAnalystStore()
    let analystRunnerURL = Bundle.main.bundleURL
      .appendingPathComponent("Contents/MacOS/OriginTraceAnalystRunner")
    let analystRunnerCoreURL = researchUIURL.appendingPathComponent("analyst_runner_core.js")
    let decoderExecutableURL = Bundle.main.bundleURL
      .appendingPathComponent("Contents/MacOS/OriginTraceDecoder")
    let stores = EvidenceStores(
      events: eventStoreURL, trace: traceStoreURL, signals: signalStoreURL, artifacts: artifactStoreURL)
    configuredStores = stores
    let storedBackend = StoredEvidenceBackend(
      executableURL: Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/OriginTraceBackend"),
      arguments: storedBackendArguments(stores))
    let handler = LocalContentHandler(
      indexURL: indexURL,
      stores: stores,
      apiCollectionStoreURL: apiCollectionStoreURL,
      localAnalystStoreURL: localAnalystStoreURL,
      analystRunnerURL: analystRunnerURL,
      analystRunnerCoreURL: analystRunnerCoreURL,
      decoderExecutableURL: decoderExecutableURL,
      brokerSocketURL: configuredBrokerSocket(),
      storedBackend: storedBackend,
      demoEvidenceEnabled: CommandLine.arguments.contains("--demo-evidence")
    )
    contentHandler = handler

    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    configuration.setURLSchemeHandler(handler, forURLScheme: "reb")

    let webView = WKWebView(frame: .zero, configuration: configuration)
    webView.navigationDelegate = self
    webView.setValue(false, forKey: "drawsBackground")

    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1180, height: 790),
      styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
      backing: .buffered,
      defer: false
    )
    window.title = "Origin Trace"
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.isMovableByWindowBackground = true
    window.minSize = NSSize(width: 760, height: 560)
    window.contentView = webView
    window.center()
    window.makeKeyAndOrderFront(nil)
    self.window = window
    self.webView = webView
    let closeGuard = NativeCloseGuard(window: window, webView: webView)
    window.delegate = closeGuard
    self.closeGuard = closeGuard
    // Settings closes with the workspace window, so closing that window still
    // ends the app as the last window.
    NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { [weak self] _ in
      self?.settingsWindow?.window.close()
    }
    let clientProjectExport = NativeClientProjectExport(webView: webView, window: window)
    configuration.userContentController.addScriptMessageHandler(
      clientProjectExport, contentWorld: .page, name: NativeClientProjectExport.handlerName
    )
    configuration.userContentController.addScriptMessageHandler(
      clientProjectExport, contentWorld: .page, name: NativeClientProjectExport.requestHandlerName
    )
    // The stored-evidence document reads the bundled backend; a live workspace
    // document is served by its own loopback backend, which answers it directly.
    let liveDownloads = StoredEvidenceBackend.loopbackSession()
    clientProjectExport.download = { document, path, query, destination, done in
      let reply: (StoredEvidenceBackend.Failure?) -> Void = { done($0?.message) }
      guard document.scheme == "http" else {
        storedBackend.download(path: path, query: query, to: destination, done: reply)
        return
      }
      guard var target = URLComponents(url: document, resolvingAgainstBaseURL: false) else {
        done("Invalid application URL")
        return
      }
      target.percentEncodedPath = path
      target.percentEncodedQuery = query
      target.fragment = nil
      guard let url = target.url else { done("Invalid application URL"); return }
      StoredEvidenceBackend.download(url, to: destination, session: liveDownloads, done: reply)
    }
    self.clientProjectExport = clientProjectExport
    let agentBridge = NativeAgentBridge(webView: webView, window: window)
    configuration.userContentController.addScriptMessageHandler(
      agentBridge, contentWorld: .page, name: NativeAgentBridge.handlerName
    )
    self.agentBridge = agentBridge
    agentBridge.sharingAllowed = { [weak self] in self?.sessionSharing.allowed ?? false }
    agentBridge.sharingSaved = { [weak self] in self?.preferences.settings.dataSharing ?? false }
    agentBridge.openSettings = { [weak self] in self?.showSettings(nil) }
    let sessionPanel = NativeSessionPanel(
      webView: webView,
      siteStoreURL: InvocationSiteSet.storeURL(
        environment: ProcessInfo.processInfo.environment, applicationSupport: originTraceSupportURL()))
    sessionPanel.decide = { [weak self] choice in self?.answerLiveSessionPanel(choice) }
    sessionPanel.openSettings = { [weak self] in self?.showSettings(nil) }
    sessionPanel.held = Set(LiveSessionOptions.held(ProcessInfo.processInfo.environment).keys)
    sessionPanel.modeHeld = LiveCaptureMode.heldBy(ProcessInfo.processInfo.environment) != nil
    configuration.userContentController.addScriptMessageHandler(
      sessionPanel, contentWorld: .page, name: NativeSessionPanel.handlerName
    )
    self.sessionPanel = sessionPanel

    NSApp.setActivationPolicy(.regular)
    if !smokeTest {
      presentOriginTraceWindow()
    }
    let localApplicationURL = URL(string: "reb://app/index.html?native=1")!
    self.localApplicationURL = localApplicationURL
    let requestedUIURL = configuredUIURL()
    if CommandLine.arguments.contains("--ui-url"), requestedUIURL == nil {
      presentFatalError("The live UI URL must be an explicit loopback HTTP address")
      return
    }
    // The first session takes data sharing from the saved setting: the one
    // this window shows now, or the one launch starts below.
    showsExternalSession = requestedUIURL != nil
    sessionStarted()
    load(requestedUIURL ?? localApplicationURL)
    if smokeTest && ProcessInfo.processInfo.environment["REB_APP_SMOKE_LIVE_FAILURE"] == "1" {
      // Exercise the real startup failure path without a browser or modal dialog.
      let content = LiveCaptureContent.resolve(
        environment: ProcessInfo.processInfo.environment, mode: .metadata, modeChosen: false)
      liveSessionCoordinator.start(
        braveExecutableURL: resourcesURL.appendingPathComponent("__missing_smoke_browser__"),
        content: content,
        options: .defaults,
        useSystemKeychain: false,
        ready: { _ in
          print("SMOKE_ERROR Unexpected live session readiness")
          NSApp.terminate(nil)
        },
        failed: { [weak self] failure in
          self?.presentLiveSessionError(failure, content: content)
        }
      )
    }
    if !smokeTest && requestedUIURL == nil && automaticLiveSessionEnabled() {
      requestAutomaticLiveSession()
    }
  }

  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    let reply = closeGuard?.applicationShouldTerminate() ?? .terminateNow
    closeSmoke?.didCheckTermination(reply)
    return reply
  }

  func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
    closeGuard?.navigationWillStart()
    clientProjectExport?.navigationWillStart()
    agentBridge?.navigationWillStart()
    sessionPanel?.navigationWillStart()
  }

  func webView(
    _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    if navigationAction.targetFrame?.isMainFrame == true {
      closeGuard?.navigationWillStart()
      clientProjectExport?.navigationWillStart()
      agentBridge?.navigationWillStart()
      sessionPanel?.navigationWillStart()
    }
    decisionHandler(.allow)
  }

  // The page, and any unsaved work in it, is gone. Reload it once; a page that
  // stops again within 30 seconds of that reload is asked about, so a
  // document that cannot stay up never reloads in a loop.
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    closeGuard?.navigationWillStart()
    clientProjectExport?.navigationWillStart()
    agentBridge?.navigationWillStart()
    sessionPanel?.navigationWillStart()
    // WebKit can forget the page's URL once this callback returns.
    let url = webView.url
    if let last = lastContentProcessReload, Date().timeIntervalSince(last) < 30 {
      // Outside this WebKit callback, which must not run a modal dialog.
      RunLoop.main.perform(inModes: [.default]) { [weak self] in self?.askToReloadAfterRepeatedStop(url) }
    } else {
      reloadAfterContentProcessStop(url)
    }
  }

  // The page that stopped, again with its native capability marker; neither
  // that nor the offline fallback widens what the close guard trusts.
  private func reloadAfterContentProcessStop(_ url: URL?) {
    lastContentProcessReload = Date()
    let page = url.flatMap { $0.scheme == "reb" ? $0 : nativeUIURL($0.absoluteString) }
    if let page, !isEndedLiveWorkspace(url) {
      webView?.load(URLRequest(url: page))
    } else if let localApplicationURL {
      load(localApplicationURL)
    }
  }

  private func askToReloadAfterRepeatedStop(_ url: URL?) {
    guard NSApp.isRunning, window?.isVisible == true else { return }
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "The workspace stopped again"
    alert.informativeText =
      "Its page stopped within 30 seconds of being reloaded, and unsaved edits in it were lost. "
      + "Reload it once more, or leave the window empty."
    alert.addButton(withTitle: "Reload")
    alert.addButton(withTitle: "Not Now")
    guard alert.runModal() == .alertFirstButtonReturn else { return }
    reloadAfterContentProcessStop(url)
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    true
  }

  func applicationDidBecomeActive(_ notification: Notification) {
    guard !smokeTest else { return }
    // Returning to the app with Settings in front keeps it there.
    if let settings = settingsWindow?.window, settings.isVisible, NSApp.orderedWindows.first === settings { return }
    presentOriginTraceWindow()
  }

  func applicationShouldHandleReopen(
    _ sender: NSApplication,
    hasVisibleWindows: Bool
  ) -> Bool {
    guard !smokeTest else { return true }
    presentOriginTraceWindow()
    if automaticLiveSessionEnabled() && !automaticSessionSuppressed {
      requestAutomaticLiveSession()
    }
    return true
  }

  func applicationWillTerminate(_ notification: Notification) {
    clientProjectExport?.navigationWillStart()
    agentBridge?.navigationWillStart()
    closeSmoke?.willTerminate()
    liveSessionCoordinator.stop()
    contentHandler?.stopStoredBackend()
  }

  private let customBraveBundleIdentifier = "com.brave.Browser.development"
  private let customBraveApplicationName = "Brave Browser Development.app"

  // Launch, and a reopen that Continue Offline has not suppressed, start a
  // session with this run's choices and no panel. An open decision in the
  // panel refuses it in startAutomaticLiveSession.
  private func requestAutomaticLiveSession() {
    guard !liveSessionCoordinator.isRunning else { return }
    // REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1 is the advanced route to the macOS
    // Keychain for these automatic sessions; the panel never offers it.
    startAutomaticLiveSession(
      LiveCaptureContent.resolve(
        environment: ProcessInfo.processInfo.environment, mode: selectedCaptureMode, modeChosen: panelChoseMode),
      options: selectedOptions,
      useSystemKeychain: configuredAutomaticSystemKeychain()
    )
  }

  // Opens the start panel in the window for New Live Session. The choices
  // start from this run's last ones; the panel lists the saved invocation
  // sites the capture arms.
  private func presentLiveSessionSetup() {
    guard !liveSessionCoordinator.isRunning, let sessionPanel else { return }
    presentOriginTraceWindow()
    // An inherited REB_CAPTURE_REQUEST_CONTENT=0 holds Metadata only for the
    // app run (LiveCaptureMode.heldBy), and the panel says so.
    let environment = ProcessInfo.processInfo.environment
    sessionPanel.modeNote = LiveCaptureMode.heldBy(environment) != nil ? LiveCaptureMode.optOutNote : nil
    sessionPanel.options = selectedOptions
    sessionPanel.researchProfile = LiveSessionOptions.researchProfile(
      environment: environment, originTrace: originTraceSupportURL(), systemKeychain: false)
    sessionPanel.content = .choose(mode: selectedCaptureMode)
  }

  // The panel already accepted this choice for the decision on screen; it is
  // checked again because the decision can change before this runs.
  private func answerLiveSessionPanel(_ choice: NativeSessionPanel.Choice) {
    guard let sessionPanel else { return }
    switch (choice, sessionPanel.content) {
    // A session the panel starts or retries uses the prompt-free mock
    // Keychain; the page cannot ask for the macOS Keychain.
    case (.start(let mode, let chosen), .choose):
      automaticSessionSuppressed = false
      selectedCaptureMode = mode
      // What the environment holds wins over the panel's choice.
      let options = LiveSessionOptions.configured(ProcessInfo.processInfo.environment, saved: chosen)
      selectedOptions = options
      // The pausing debugger experiment holds for this session only, and a
      // Retry of its start; the next panel and any reopen start without it.
      selectedOptions.nativeDebugger = false
      panelChoseMode = true
      saveLiveSessionPreferences()
      let content = LiveCaptureContent.resolve(
        environment: ProcessInfo.processInfo.environment, mode: mode, modeChosen: true)
      // Not a decision, so the start below is not refused as one behind it.
      sessionPanel.content = .starting(content)
      startAutomaticLiveSession(content, options: options, useSystemKeychain: false)
    // Exactly the failed start's content switches and options, never a new
    // reading of the environment, so the session is the one the panel names;
    // Start Again after a session that ran drops the pausing debugger.
    case (.retry, .failed(let failure, let content)):
      let options = sessionPanel.options.retried(afterStartup: failure.afterStartup)
      // Held before the start, which can fail before it records them: a
      // later Retry must not bring the dropped experiment back.
      sessionPanel.options = options
      sessionPanel.content = .starting(content)
      liveSessionCoordinator.stop()
      startAutomaticLiveSession(content, options: options, useSystemKeychain: false)
    case (.offline, .choose), (.offline, .failed):
      sessionPanel.content = .hidden
      automaticSessionSuppressed = true
      presentOriginTraceWindow()
      leaveEndedLiveWorkspace()
    case (.review(let folder), .failed):
      reviewSession(folder)
    default:
      break
    }
  }

  // The panel's choices become the saved capture defaults, which Settings
  // shows; what the environment holds keeps its saved value.
  private func saveLiveSessionPreferences() {
    do {
      try preferences.saveCapture(mode: selectedCaptureMode, options: selectedOptions)
    } catch {
      // The session still starts with these choices; only the next app run
      // offers the earlier ones.
      NSLog("Origin Trace could not save the start panel choices to %@: %@", preferences.captureURL.path, error.localizedDescription)
    }
    settingsWindow?.refresh()
  }

  // MARK: Settings

  @objc private func showSettings(_ sender: Any?) {
    let settings = settingsWindow ?? makeSettingsWindow()
    settingsWindow = settings
    NSApp.activate(ignoringOtherApps: true)
    settings.show()
  }

  private func makeSettingsWindow() -> SettingsWindow {
    let settings = SettingsWindow(store: preferences) { [weak self] in self?.settingsContext() ?? SettingsContext() }
    settings.captureChanged = { [weak self] in self?.savedCaptureChanged() }
    settings.sharingChanged = { [weak self] in self?.savedSharingChanged() }
    return settings
  }

  private func settingsContext() -> SettingsContext {
    let environment = ProcessInfo.processInfo.environment
    let agent = agentBridge?.savedChoices ?? AgentPreferences()
    let provider = agent.provider ?? .claude
    let auth = agent.auth[provider] ?? (provider.supportsKey ? .key : .subscription)
    let profile = LiveSessionOptions.researchProfile(
      environment: environment, originTrace: originTraceSupportURL(), systemKeychain: false)
    return SettingsContext(
      sessionRunning: liveSessionCoordinator.isRunning || (showsExternalSession && webView?.url?.scheme == "http"),
      sessionSharing: sessionSharing.allowed,
      agentDestination: "\(provider.label) (\(provider.vendor)), \(auth == .key ? "API key" : "subscription")"
        + (agent.provider == nil ? ", the agent dock's default" : ""),
      agentLevel: (agent.permission ?? .readOnly).label + (agent.permission == nil ? ", the agent dock's default" : ""),
      researchProfile: (profile.path as NSString).abbreviatingWithTildeInPath,
      systemKeychain: configuredAutomaticSystemKeychain(),
      braveBinary: configuredBraveBinary)
  }

  // Settings saved new capture defaults: the next session starts from them,
  // as the start panel does. Fresh profile is never saved and keeps this
  // run's choice.
  private func savedCaptureChanged() {
    let environment = ProcessInfo.processInfo.environment
    var options = LiveSessionOptions.configured(environment, saved: preferences.savedOptions)
    if LiveSessionOptions.held(environment)["fresh_profile"] == nil { options.freshProfile = selectedOptions.freshProfile }
    selectedOptions = options
    // After a panel choice, Settings is the later choice; before one,
    // REB_AUTOMATIC_CAPTURE_MODE still decides the automatic session.
    selectedCaptureMode = panelChoseMode
      ? (LiveCaptureMode.heldBy(environment) == nil ? preferences.savedMode : .metadata)
      : LiveCaptureMode.configured(environment, saved: preferences.capture.mode)
    sessionPanel?.adoptSavedDefaults(mode: selectedCaptureMode, options: selectedOptions)
  }

  // Settings changed data sharing: off applies to the session on screen at
  // once and stops a running agent; on waits for the next session.
  private func savedSharingChanged() {
    sessionSharing.savedChanged(to: preferences.settings.dataSharing)
    publishSharing()
  }

  // A session starts: it takes data sharing from the saved setting.
  private func sessionStarted() {
    sessionSharing.sessionStarted(saved: preferences.settings.dataSharing)
    publishSharing()
  }

  private func publishSharing() {
    agentBridge?.sharingChanged()
    sessionPanel?.sharing = .init(on: sessionSharing.allowed, saved: preferences.settings.dataSharing)
    settingsWindow?.refresh()
  }

  private func startAutomaticLiveSession(
    _ content: LiveCaptureContent, options: LiveSessionOptions, useSystemKeychain: Bool
  ) {
    guard !liveSessionCoordinator.isRunning, !liveSessionDecisionOpen else { return }
    guard let braveURL = customBraveApplicationURL(),
      let braveBundle = Bundle(url: braveURL),
      let braveExecutableURL = braveBundle.executableURL
    else {
      presentLiveSessionError(
        .init(
          message: configuredBraveBinary.map {
            "REB_BRAVE_BINARY names \($0), which is not the executable inside a Brave Browser Development app. "
              + "Correct it, or unset it to use the Brave beside Origin Trace."
          } ?? "Origin Trace could not find Brave Browser Development. "
            + "Place it beside Origin Trace or set REB_BRAVE_BINARY.",
          afterStartup: false),
        content: content
      )
      return
    }
    // The panel holds the options of the session starting, so Retry and Start
    // Again repeat them.
    sessionPanel?.options = options
    sessionStarted()
    liveSessionCoordinator.start(
      braveExecutableURL: braveExecutableURL,
      content: content,
      options: options,
      useSystemKeychain: useSystemKeychain,
      ready: { [weak self] liveURL in
        guard let self else { return }
        self.sessionPanel?.content = .hidden
        self.settingsWindow?.refresh()
        guard nativeUIURL(liveURL.absoluteString) != nil else {
          self.presentLiveSessionError(
            .init(message: "Origin Trace received an invalid loopback UI URL.", afterStartup: false),
            content: content
          )
          return
        }
        self.openLiveWorkspace(nil)
      },
      failed: { [weak self] failure in
        self?.settingsWindow?.refresh()
        self?.presentLiveSessionError(failure, content: content)
      }
    )
  }

  // The only way the app replaces the window's document. The close guard and
  // project export trust only the URL loaded here.
  private func load(_ url: URL) {
    closeGuard?.prepareForLoad(url)
    clientProjectExport?.prepareForLoad(url)
    agentBridge?.prepareForLoad(url)
    sessionPanel?.prepareForLoad(url)
    webView?.load(URLRequest(url: url))
    if url.scheme != "reb" { contentHandler?.stopStoredBackend() }
  }

  private var readyLiveWorkspaceURL: URL? {
    guard case .ready(let published) = liveSessionCoordinator.phase else { return nil }
    return nativeUIURL(published.absoluteString)
  }

  // The workspace of a session that has ended, which can no longer load.
  private func isEndedLiveWorkspace(_ url: URL?) -> Bool {
    url != nil && url == liveWorkspaceURL && url != readyLiveWorkspaceURL
  }

  // Shows the running session's workspace, asking first about unsaved work in
  // the current document. After Stay the session keeps running and this menu
  // item opens its workspace later.
  @objc private func openLiveWorkspace(_ sender: Any?) {
    guard let url = readyLiveWorkspaceURL, let webView, webView.url != url else { return }
    guard !webView.isLoading else {
      // Ask about the current document once it has loaded.
      openLiveWorkspaceWhenLoaded = true
      return
    }
    closeGuard?.replaceDocument(.init(
      question: "Open the live workspace with unsaved or unconfirmed changes?",
      actionTitle: "Open Live Workspace"
    ) { [weak self] in
      guard let self, self.readyLiveWorkspaceURL == url else { return }
      self.liveWorkspaceURL = url
      self.load(url)
      self.presentOriginTraceWindow()
    })
  }

  func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
    guard menuItem.action == #selector(openLiveWorkspace(_:)) else { return true }
    guard let url = readyLiveWorkspaceURL else { return false }
    return webView?.url != url
  }

  // An ended session's page can no longer load or save anything. Continue
  // Offline replaces it with the offline workspace, asking first when it still
  // holds unsaved work the researcher may want to copy.
  private func leaveEndedLiveWorkspace() {
    guard isEndedLiveWorkspace(webView?.url), let localApplicationURL else { return }
    closeGuard?.replaceDocument(.init(
      question: "Open the offline workspace with unsaved or unconfirmed changes?",
      actionTitle: "Open Offline Workspace"
    ) { [weak self] in
      self?.load(localApplicationURL)
    })
  }

  // The bundled backend's arguments: these evidence stores and the app's own.
  private func storedBackendArguments(_ stores: EvidenceStores) -> [String] {
    [
      "--store", stores.events.path, "--trace-store", stores.trace.path,
      "--signal-store", stores.signals.path, "--artifacts", stores.artifacts.path,
      "--api-collection", configuredApiCollectionStore().path, "--local-analyst", configuredLocalAnalystStore().path,
      "--js-invocation-site-store", InvocationSiteSet.storeURL(
        environment: ProcessInfo.processInfo.environment, applicationSupport: originTraceSupportURL()).path,
    ]
  }

  // Opens an ended session's folder in the offline workspace, asking first
  // about unsaved work in the current document. A running session keeps
  // running; Open Live Workspace returns to it.
  private func reviewSession(_ folder: URL) {
    guard let contentHandler, let localApplicationURL else { return }
    guard let session = RecordedSession.at(folder) else {
      presentSessionReviewError(
        "\((folder.path as NSString).abbreviatingWithTildeInPath) holds no event store, so it is not a live session folder.")
      return
    }
    guard !RecordedSession.recording(session.folder) else {
      presentSessionReviewError(
        "This session is still recording. Open Live Workspace shows it while it runs; open it here once it has ended.")
      return
    }
    closeGuard?.replaceDocument(.init(
      question: "Open this session with unsaved or unconfirmed changes?",
      actionTitle: "Open Session"
    ) { [weak self] in
      guard let self else { return }
      self.sessionPanel?.content = .hidden
      // As after Continue Offline, a reopen starts nothing behind the review.
      self.automaticSessionSuppressed = true
      let stores = EvidenceStores.session(session.folder)
      contentHandler.open(stores, backendArguments: self.storedBackendArguments(stores))
      self.load(localApplicationURL)
      self.presentOriginTraceWindow()
    })
  }

  private func presentSessionReviewError(_ message: String) {
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "Origin Trace could not open this session"
    alert.informativeText = message
    if let window { alert.beginSheetModal(for: window) } else { alert.runModal() }
  }

  private var recordedSessionsRoot: URL {
    RecordedSession.root(environment: ProcessInfo.processInfo.environment, originTrace: originTraceSupportURL())
  }

  @objc private func openSession(_ sender: Any?) {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.allowsMultipleSelection = false
    panel.canCreateDirectories = false
    panel.directoryURL = recordedSessionsRoot
    panel.prompt = "Open Session"
    panel.message = "Choose a live session folder to open its evidence in the offline workspace."
    let open = { [weak self] (response: NSApplication.ModalResponse) in
      guard response == .OK, let url = panel.url else { return }
      self?.reviewSession(url)
    }
    if let window { panel.beginSheetModal(for: window, completionHandler: open) } else { open(panel.runModal()) }
  }

  @objc private func openRecentSession(_ sender: NSMenuItem) {
    guard let folder = sender.representedObject as? URL else { return }
    reviewSession(folder)
  }

  @objc private func showSessionFolders(_ sender: Any?) {
    try? FileManager.default.createDirectory(
      at: recordedSessionsRoot, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    NSWorkspace.shared.open(recordedSessionsRoot)
  }

  // Open Recent Session lists the newest ended sessions each time it opens.
  func menuNeedsUpdate(_ menu: NSMenu) {
    menu.removeAllItems()
    let sessions = RecordedSession.recent(in: recordedSessionsRoot, limit: 10)
    if sessions.isEmpty {
      menu.addItem(withTitle: "No Ended Sessions", action: nil, keyEquivalent: "").isEnabled = false
    }
    for session in sessions {
      let item = menu.addItem(withTitle: session.title, action: #selector(openRecentSession(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = session.folder
      item.toolTip = (session.folder.path as NSString).abbreviatingWithTildeInPath
    }
    menu.addItem(.separator())
    menu.addItem(withTitle: "Show Session Folders in Finder", action: #selector(showSessionFolders(_:)), keyEquivalent: "")
      .target = self
  }

  private func configuredAutomaticSystemKeychain() -> Bool {
    ProcessInfo.processInfo.environment["REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN"] == "1"
  }

  // Nothing changes, including a running session, until unsaved work in the
  // current document is settled.
  @objc private func newLiveSession(_ sender: Any?) {
    closeGuard?.replaceDocument(.init(
      question: "Start a new live session with unsaved or unconfirmed changes?",
      actionTitle: "Start New Session"
    ) { [weak self] in
      guard let self else { return }
      self.automaticSessionSuppressed = false
      self.liveSessionCoordinator.stop()
      self.sessionPanel?.content = .hidden
      if let contentHandler = self.contentHandler, let configured = self.configuredStores, contentHandler.stores != configured {
        contentHandler.open(configured, backendArguments: self.storedBackendArguments(configured))
      }
      if let localApplicationURL = self.localApplicationURL { self.load(localApplicationURL) }
      self.presentLiveSessionSetup()
    })
  }

  private func automaticLiveSessionEnabled() -> Bool {
    if ProcessInfo.processInfo.environment["REB_DISABLE_AUTOMATIC_LIVE_SESSION"] == "1" {
      return false
    }
    let explicitSessionArguments = Set([
      "--store", "--trace-store", "--signal-store", "--artifacts", "--broker-socket",
      "--ui-url", "--demo-evidence",
    ])
    return explicitSessionArguments.isDisjoint(with: CommandLine.arguments)
  }

  private func presentOriginTraceWindow() {
    guard let window else { return }
    if window.isMiniaturized {
      window.deminiaturize(nil)
    }
    NSApp.activate(ignoringOtherApps: true)
    // Activation and reopen callbacks can run inside an alert's modal loop.
    // Rekeying the evidence window there steals Return from the safe default.
    (NSApp.modalWindow ?? window).makeKeyAndOrderFront(nil)
  }

  private var configuredBraveBinary: String? {
    ProcessInfo.processInfo.environment["REB_BRAVE_BINARY"].flatMap { $0.isEmpty ? nil : $0 }
  }

  // An explicit REB_BRAVE_BINARY names the one browser to use, as it does for
  // the launcher: one that is not Brave Browser Development fails the start
  // instead of quietly starting another build found elsewhere.
  private func customBraveApplicationURL() -> URL? {
    if let configuredBinary = configuredBraveBinary {
      let application = URL(fileURLWithPath: configuredBinary).standardizedFileURL
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
      return isCustomBraveApplication(application) ? application : nil
    }

    var candidates: [URL] = []
    let applicationDirectory = Bundle.main.bundleURL.deletingLastPathComponent()
    let siblingApplication = applicationDirectory.appendingPathComponent(
      customBraveApplicationName,
      isDirectory: true
    )
    candidates.append(siblingApplication)

    // Local packaging records the reused output, which may live outside this checkout.
    if let configurationURL = Bundle.main.url(forResource: "BraveBuild", withExtension: "plist"),
      let configuration = NSDictionary(contentsOf: configurationURL),
      let applicationPath = configuration["ApplicationPath"] as? String
    {
      candidates.append(URL(fileURLWithPath: applicationPath, isDirectory: true))
    }

    let repositoryRoot = applicationDirectory.deletingLastPathComponent()
    candidates.append(
      repositoryRoot.appendingPathComponent(
        "browser/worktree/src/out/Component_arm64/\(customBraveApplicationName)",
        isDirectory: true
      )
    )
    candidates.append(
      repositoryRoot.appendingPathComponent(
        "build/releases/staging/\(customBraveApplicationName)",
        isDirectory: true
      )
    )

    for candidate in candidates where isCustomBraveApplication(candidate) {
      return candidate
    }

    guard let registeredApplication = NSWorkspace.shared.urlForApplication(
      withBundleIdentifier: customBraveBundleIdentifier
    ), isCustomBraveApplication(registeredApplication) else {
      return nil
    }
    return registeredApplication
  }

  private func isCustomBraveApplication(_ applicationURL: URL) -> Bool {
    guard applicationURL.pathExtension == "app",
      let bundle = Bundle(url: applicationURL),
      bundle.bundleIdentifier == customBraveBundleIdentifier,
      let executableURL = bundle.executableURL
    else {
      return false
    }
    return FileManager.default.isExecutableFile(atPath: executableURL.path)
  }

  func webView(
    _ webView: WKWebView,
    didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    let navigationError = error as NSError
    if navigationError.domain == NSURLErrorDomain
      && navigationError.code == NSURLErrorCancelled
    {
      return
    }
    presentFatalError(error.localizedDescription)
  }

  private func configuredEventStore(resourcesURL: URL) -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--store"), storeFlag + 1 < arguments.count {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_EVENT_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    return resourcesURL.appendingPathComponent("events.jsonl")
  }

  private func configuredArtifactStore(eventStoreURL: URL) -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--artifacts"), storeFlag + 1 < arguments.count {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_ARTIFACT_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    return eventStoreURL.deletingLastPathComponent().appendingPathComponent("artifacts")
  }

  private func configuredTraceStore(eventStoreURL: URL) -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--trace-store"), storeFlag + 1 < arguments.count {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_ORIGIN_TRACE_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    return eventStoreURL.deletingLastPathComponent().appendingPathComponent("origin-trace.jsonl")
  }

  private func configuredSignalStore(eventStoreURL: URL) -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--signal-store"), storeFlag + 1 < arguments.count {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_REQUEST_SIGNAL_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    return eventStoreURL.deletingLastPathComponent().appendingPathComponent("request-signals.jsonl")
  }

  private func originTraceSupportURL() -> URL {
    (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
      ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support"))
      .appendingPathComponent("Origin Trace", isDirectory: true)
  }

  private func configuredApiCollectionStore() -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--api-collection"),
      storeFlag + 1 < arguments.count
    {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_API_COLLECTION_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    let base = FileManager.default.urls(
      for: .applicationSupportDirectory,
      in: .userDomainMask
    ).first ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(
      "Library/Application Support"
    )
    return base.appendingPathComponent("Origin Trace/api-collection-v1.json")
  }

  private func configuredLocalAnalystStore() -> URL {
    let arguments = CommandLine.arguments
    if let storeFlag = arguments.firstIndex(of: "--local-analyst"),
      storeFlag + 1 < arguments.count
    {
      return URL(fileURLWithPath: arguments[storeFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_LOCAL_ANALYST_STORE"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    let base = FileManager.default.urls(
      for: .applicationSupportDirectory,
      in: .userDomainMask
    ).first ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(
      "Library/Application Support"
    )
    return base.appendingPathComponent(
      "Origin Trace/local-analyst-workspace-v1.json"
    )
  }

  private func configuredBrokerSocket() -> URL? {
    let arguments = CommandLine.arguments
    if let socketFlag = arguments.firstIndex(of: "--broker-socket"),
      socketFlag + 1 < arguments.count
    {
      return URL(fileURLWithPath: arguments[socketFlag + 1]).standardizedFileURL
    }
    if let configuredPath = ProcessInfo.processInfo.environment["REB_BROKER_SOCKET"],
      !configuredPath.isEmpty
    {
      return URL(fileURLWithPath: configuredPath).standardizedFileURL
    }
    return nil
  }

  private func configuredUIURL() -> URL? {
    let arguments = CommandLine.arguments
    guard let urlFlag = arguments.firstIndex(of: "--ui-url"), urlFlag + 1 < arguments.count else {
      return nil
    }
    return nativeUIURL(arguments[urlFlag + 1])
  }

  private func configureApplicationMenu() {
    let mainMenu = NSMenu()

    let applicationMenuItem = NSMenuItem()
    let applicationMenu = NSMenu(title: "Origin Trace")
    applicationMenu.addItem(
      withTitle: "About Origin Trace",
      action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)),
      keyEquivalent: ""
    )
    applicationMenu.addItem(.separator())
    applicationMenu.addItem(
      withTitle: "Settings…",
      action: #selector(showSettings(_:)),
      keyEquivalent: ","
    ).target = self
    applicationMenu.addItem(.separator())
    let newSessionItem = applicationMenu.addItem(
      withTitle: "New Live Session…",
      action: #selector(newLiveSession(_:)),
      keyEquivalent: "n"
    )
    newSessionItem.target = self
    applicationMenu.addItem(
      withTitle: "Open Live Workspace",
      action: #selector(openLiveWorkspace(_:)),
      keyEquivalent: ""
    ).target = self
    applicationMenu.addItem(
      withTitle: "Open Session…",
      action: #selector(openSession(_:)),
      keyEquivalent: "o"
    ).target = self
    let recentMenu = NSMenu(title: "Open Recent Session")
    recentMenu.delegate = self
    applicationMenu.addItem(withTitle: "Open Recent Session", action: nil, keyEquivalent: "").submenu = recentMenu
    applicationMenu.addItem(.separator())
    applicationMenu.addItem(
      withTitle: "Hide Origin Trace",
      action: #selector(NSApplication.hide(_:)),
      keyEquivalent: "h"
    )
    applicationMenu.addItem(.separator())
    applicationMenu.addItem(
      withTitle: "Quit Origin Trace",
      action: #selector(NSApplication.terminate(_:)),
      keyEquivalent: "q"
    )
    applicationMenuItem.submenu = applicationMenu
    mainMenu.addItem(applicationMenuItem)

    let editMenuItem = NSMenuItem()
    let editMenu = NSMenu(title: "Edit")
    editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
    let redoItem = editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "z")
    redoItem.keyEquivalentModifierMask = [.command, .shift]
    editMenu.addItem(.separator())
    editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
    editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
    editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
    editMenu.addItem(.separator())
    editMenu.addItem(
      withTitle: "Select All",
      action: #selector(NSText.selectAll(_:)),
      keyEquivalent: "a"
    )
    editMenuItem.submenu = editMenu
    mainMenu.addItem(editMenuItem)

    let windowMenuItem = NSMenuItem()
    let windowMenu = NSMenu(title: "Window")
    windowMenu.addItem(
      withTitle: "Minimize",
      action: #selector(NSWindow.performMiniaturize(_:)),
      keyEquivalent: "m"
    )
    windowMenu.addItem(
      withTitle: "Zoom",
      action: #selector(NSWindow.performZoom(_:)),
      keyEquivalent: ""
    )
    windowMenuItem.submenu = windowMenu
    mainMenu.addItem(windowMenuItem)
    NSApp.windowsMenu = windowMenu
    NSApp.mainMenu = mainMenu
  }

  private func configureApplicationIcon(resourcesURL: URL) {
    let iconURL = resourcesURL.appendingPathComponent("OriginTrace.icns")
    guard let icon = NSImage(contentsOf: iconURL) else {
      return
    }
    NSApp.applicationIconImage = icon
  }

  private func presentFatalError(_ message: String) {
    let alert = NSAlert()
    alert.alertStyle = .critical
    alert.messageText = "Origin Trace could not start"
    alert.informativeText = message
    alert.runModal()
    NSApp.terminate(nil)
  }

  // A failed or ended session is a decision in the start panel over whichever
  // workspace the window shows: Retry or Continue Offline for a failed start,
  // Start Again or Review Session for an ended session.
  private func presentLiveSessionError(_ failure: LiveSessionCoordinator.Failure, content: LiveCaptureContent) {
    // No modal any more, so a failure at launch, before the event loop runs,
    // is held by the panel and drawn once the page loads.
    if smokeTest {
      print("SMOKE_LIVE_FAILURE \(failure.message)")
      automaticSessionSuppressed = true
      return
    }
    presentOriginTraceWindow()
    sessionPanel?.content = .failed(failure, content)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    clientProjectExport?.navigationDidFinish(webView)
    agentBridge?.navigationDidFinish(webView)
    sessionPanel?.navigationDidFinish(webView)
    if openLiveWorkspaceWhenLoaded {
      openLiveWorkspaceWhenLoaded = false
      openLiveWorkspace(nil)
    }
    guard smokeTest else { return }
    if ProcessInfo.processInfo.environment["REB_APP_SMOKE_CLIENT_PROJECT"] == "1",
      let window, let clientProjectExport
    {
      if let clientProjectSmoke {
        clientProjectSmoke.didFinishNavigation()
      } else {
        let smoke = ClientProjectExportSmoke(webView: webView, window: window, exporter: clientProjectExport)
        clientProjectSmoke = smoke
        smoke.start()
      }
      return
    }
    if let scenario = ProcessInfo.processInfo.environment["REB_APP_SMOKE_NATIVE_CLOSE"],
      let window, let closeGuard
    {
      guard closeSmoke == nil else { return }
      let smoke = NativeCloseGuardSmoke(
        scenario: scenario, window: window, webView: webView, closeGuard: closeGuard
      )
      closeSmoke = smoke
      smoke.start()
      return
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
      let exerciseCollectionWrite =
        ProcessInfo.processInfo.environment["REB_APP_SMOKE_API_COLLECTION_WRITE"] == "1"
      let exerciseAnalystWrite =
        ProcessInfo.processInfo.environment["REB_APP_SMOKE_LOCAL_ANALYST_WRITE"] == "1"
      let exercise = """
        window.__rebSmokeExerciseError = null;
        window.__rebSmokeAnalyst = null;
        window.__rebSmokeDecoder = null;
        window.__rebSmokeDeobfuscation = null;
        return (async () => {
          const assets = ['index.html', ...[...document.querySelectorAll('script[src], link[rel="stylesheet"]')]
            .map(node => node.getAttribute('src') ?? node.getAttribute('href'))];
          for (const asset of assets) {
            const response = await fetch('/' + asset);
            if (!response.ok || !(await response.text()).length) throw new Error(`Packaged asset failed: ${asset}`);
          }
          window.__rebSmokeAssets = assets.length;
          const projectBridge = window.webkit?.messageHandlers?.rebClientProjectExport;
          if (typeof projectBridge?.postMessage !== 'function') throw new Error('Native client-project save bridge missing');
          let refusedProject = false;
          try { await projectBridge.postMessage({format:'reb-client-project-save-v1',mode:'raw',base64:'AA=='}); }
          catch (error) { refusedProject = String(error).includes('fixed-format validation'); }
          if (!refusedProject) throw new Error('Native client-project save bridge accepted malformed ZIP');
          const projectFrame = document.createElement('iframe');
          projectFrame.src = 'about:blank';
          await new Promise(resolve => {projectFrame.addEventListener('load',resolve,{once:true});document.body.append(projectFrame);});
          let refusedFrame = false;
          try { await projectFrame.contentWindow.webkit.messageHandlers.rebClientProjectExport.postMessage({format:'reb-client-project-save-v1',mode:'raw',base64:'AA=='}); }
          catch (error) { refusedFrame = String(error).includes('owned application document'); }
          projectFrame.remove();
          if (!refusedFrame) throw new Error('Native client-project save bridge did not enforce main-frame ownership');
          window.__rebSmokeClientProject = {available:true,invalidPayloadRefused:true,subframeRefused:true};
          for (const privatePath of ['analyst_runner_core.js', 'analyst_runner_node.js',
            'run-live-session.sh', 'OriginTrace.icns', 'research-ui/app.js']) {
            if ((await fetch('/' + privatePath)).status !== 404) throw new Error(`Private asset exposed: ${privatePath}`);
          }
          window.__rebSmokePrivateAssetsBlocked = true;
          if (typeof mountFloat32Inspector !== 'function' || typeof createFloat32Controller !== 'function' ||
              typeof float32Panel?.controller?.run !== 'function' || typeof float32Panel.controller.snapshot !== 'function') {
            throw new Error('Packaged Float32 module/controller did not load');
          }
          const float32Live = location.protocol === 'http:';
          const float32Disabled = document.querySelector('#float32-run').disabled;
          if (float32Disabled !== !float32Live || Boolean(float32Unavailable(location.protocol)) !== !float32Live) {
            throw new Error('Packaged Float32 backend availability is incorrect');
          }
          let float32Output = null;
          if (float32Live) {
            await float32Panel.controller.run({protocol_version:1,
              input:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['80000000']}},
              reference:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['00000000']}},
              tolerances:{absolute:0,relative:0,ulps:0},detail:{start:0,limit:1}});
            const completed = float32Panel.controller.snapshot();
            if (completed.pending || completed.status !== 'ready' || completed.stale) throw new Error('Packaged Float32 operation did not complete');
            const report=completed.report,row=report.detail.rows[0],comparison=report.comparison;
            float32Output={profile:report.profile,input_sha256:report.input.sha256,reference_sha256:report.reference.sha256,
              input_bits:row.input.bits,reference_bits:row.reference.bits,input_sign_bit:row.input.sign_bit,reference_sign_bit:row.reference.sign_bit,
              input_class:row.input.class,reference_class:row.reference.class,raw_bytes_equal:comparison.raw_bytes_equal,
              all_bits_equal:comparison.all_bits_equal,all_numeric_equal:comparison.all_numeric_equal,
              all_within_tolerance:comparison.all_within_tolerance,finite_pairs:comparison.finite_pairs,
              excluded_nonfinite_pairs:comparison.excluded_nonfinite_pairs,absolute_delta:row.difference.absolute_delta,
              relative_delta:row.difference.relative_delta,ulp_distance:row.difference.ulp_distance,rms_delta:comparison.rms_delta};
          }
          window.__rebSmokeFloat32={module_ready:true,mode:float32Live?'live_http':'stored_native',run_disabled:float32Disabled,output:float32Output};

          const artifacts = await fetch('/api/artifacts?limit=500').then(response => response.json());
          const source = artifacts.artifacts?.find(artifact => artifact.kind === 'javascript');
          if (source) {
            const response = await fetch(`/api/deobfuscation?artifact_id=${encodeURIComponent(source.artifact_id)}&mode=derived`);
            const analysis = await response.json();
            if (!response.ok || analysis.engine !== 'rust-oxc' || analysis.representation?.offset_unit !== 'utf-8-byte') {
              throw new Error('Packaged deobfuscation endpoint failed');
            }
            window.__rebSmokeDeobfuscation = analysis;
          }
          const wasm = artifacts.artifacts?.find(artifact => artifact.kind === 'wasm');
          if (wasm) {
            const response = await fetch(`/api/wasm?artifact_id=${encodeURIComponent(wasm.artifact_id)}`);
            const inspection = await response.json();
            if (!response.ok || !isWasmInspection(inspection, wasm)) throw new Error('Packaged WASM inspection failed');
            window.__rebSmokeWasm = inspection;
          }
          const decoder = await fetch('/api/decoder', {cache: 'no-store'}).then(response => {
            if (!response.ok) throw new Error(`Decoder GET returned ${response.status}`);
            return response.json();
          });
          if (!isDecoderEngine(decoder) || !decoder.available) {
            throw new Error('Packaged decoder contract or executable is unavailable');
          }
          const transformRequest = {protocol_version: 1, action: 'transform', operation_id: 1,
            operation: 'base64-decode', input_base64: 'U0dWc2JHOD0='};
          const transformResponse = await fetch('/api/decoder/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify(transformRequest)
          });
          if (!transformResponse.ok) throw new Error(`Decoder transform returned ${transformResponse.status}`);
          const transform = await transformResponse.json();
          if (!isDecoderTransform(transform, transformRequest) || transform.utf8_text !== 'Hello') {
            throw new Error('Packaged decoder transform result is invalid');
          }
          const verificationResponse = await fetch('/api/decoder/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify({protocol_version: 1, action: 'jwt_verify',
              token: 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMiLCJhZG1pbiI6dHJ1ZX0.4EgcHtcYc2TlAm54RQRAMM4--ALPIGwXRwjRBu6AMoQ',
              secret: 'secret'})
          });
          if (!verificationResponse.ok) {
            throw new Error(`Decoder JWT verification returned ${verificationResponse.status}`);
          }
          const verification = await verificationResponse.json();
          if (!isJwtInspection(verification) || verification.signature_status !== 'verified') {
            throw new Error('Packaged decoder JWT verification result is invalid');
          }
          window.__rebSmokeDecoder = {decoder, transform, verification};
          if (\(exerciseCollectionWrite ? "true" : "false")) {
            const current = await fetch('/api/api-collection', {cache: 'no-store'}).then(response => {
              if (!response.ok) throw new Error(`Collection GET returned ${response.status}`);
              return response.json();
            });
            const folders = current.folders.map(folder => folder.id !== 1 ? folder : ({
              ...folder,
              variables: [...folder.variables.filter(variable => variable.name !== 'native_smoke'),
                {name: 'native_smoke', value: 'verified'}]
            }));
            const requests = current.requests.map(({created_at_ms, updated_at_ms, ...request}) => request);
            const response = await fetch('/api/api-collection/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify({action: 'replace_api_collection',
                expected_generation: current.generation, folders, requests})
            });
            if (!response.ok) throw new Error(`Collection POST returned ${response.status}`);
            const updated = await response.json();
            if (!isApiCollection(updated)) throw new Error('Collection POST returned a malformed document');
            state.apiCollection = updated;
            state.apiCollectionLoaded = true;
            state.apiCollectionEtag = `"api-collection-${updated.generation}"`;
            setCollectionNotice('ready', 'Native API Collection write verified.');
            renderApiCollection();
          }
          if (\(exerciseAnalystWrite ? "true" : "false")) {
            const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => {
              if (!response.ok) throw new Error(`Analyst GET returned ${response.status}`);
              return response.json();
            });
            if (!isLocalAnalystWorkspace(current)) throw new Error('Analyst GET returned a malformed workspace');
            const source = 'console.info("native smoke", WB.Node.Evidence.events().length); return {seed: Utils.getVar("seed")};';
            const retained = current.files.filter(file => file.name !== '__native-smoke.js');
            const scriptID = current.files.find(file => file.name === '__native-smoke.js')?.id
              ?? current.files.reduce((maximum, file) => Math.max(maximum, file.id), 0) + 1;
            const files = [...retained.map(({content_bytes, created_at_ms, updated_at_ms, ...file}) => file), {
              id: scriptID, folder_id: 1, name: '__native-smoke.js', kind: 'analyst-script',
              language: 'javascript', content: source
            }];
            const replacement = await fetch('/api/local-analyst/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify({action: 'replace_local_analyst_workspace',
                expected_generation: current.generation, folders: current.folders, files})
            });
            if (!replacement.ok) throw new Error(`Analyst POST returned ${replacement.status}`);
            const updated = await replacement.json();
            if (!isLocalAnalystWorkspace(updated)) throw new Error('Analyst POST returned a malformed workspace');
            const run = {
              action: 'run_local_analyst_script', protocol_version: 2, run_id: 1, script_id: scriptID,
              library_generation: updated.generation, source, variables: {seed: 'native-verified'},
              evidence: {events: [{sequence_number: '1'}], artifacts: [], trace_edges: [],
                signal_profiles: [], vm_analysis: null, selected_artifact: null,
                summary: {events: 1}},
              confirmed: true, confirmed_sensitive: false
            };
            const runResponse = await fetch('/api/local-analyst/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify(run)
            });
            if (!runResponse.ok) throw new Error(`Analyst run returned ${runResponse.status}`);
            const result = await runResponse.json();
            if (!isLocalAnalystResult(result, run) || !result.ok) {
              throw new Error('Analyst runner returned an invalid result');
            }
            state.localAnalyst = updated;
            state.localAnalystLoaded = true;
            state.localAnalystEtag = `"local-analyst-${updated.generation}"`;
            window.__rebSmokeAnalyst = {workspace: updated, result};
            renderLocalAnalyst();
          }
        [...document.querySelectorAll('.request-row')]
          .find(row => row.textContent.includes('live'))?.click();
        document.querySelector('#trace-origin')?.click();
        showScreen('vm');
        window.__rebSmokeNativeWorkspace = {
          visible: document.querySelector('#screen-vm')?.hidden === false,
          nativeConsolePresent: Boolean(document.querySelector('#native-console-panel')),
          exportPresent: Boolean(document.querySelector('#captured-export-dialog')),
          retiredDebuggerAbsent: !document.querySelector('#screen-experiments') &&
            typeof setExperimentMode === 'undefined' && typeof runDebuggerAction === 'undefined'
        };
        return true;
        })().catch(error => { window.__rebSmokeExerciseError = String(error); return false; });
        """
      webView.callAsyncJavaScript(exercise, arguments: [:], in: nil, in: .page) { result in
        if case .failure(let exerciseError) = result {
          print("SMOKE_ERROR \(exerciseError.localizedDescription)")
          NSApp.terminate(nil)
          return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
          let inspection = """
            JSON.stringify({
              title: document.title,
              location: location.href,
              captureMode: state.sessionMode,
              packageAssetCount: window.__rebSmokeAssets,
              packagePrivateAssetsBlocked: window.__rebSmokePrivateAssetsBlocked === true,
              nativeClientProject: window.__rebSmokeClientProject,
              float32: window.__rebSmokeFloat32,
              stylesLoaded: [...document.styleSheets].some(sheet => sheet.href?.endsWith('/app.css')),
              nativeShell: document.documentElement.classList.contains('native-shell'),
              requests: document.querySelectorAll('.request-row').length,
              fields: document.querySelectorAll('.field-row').length,
              artifacts: document.querySelectorAll('.source-tree-row[data-artifact-id]').length,
              sourceLines: document.querySelectorAll('.source-line').length,
              broker: document.querySelector('#broker-status .ev-chip-text')?.textContent,
              retiredLiveControlsAbsent: !Object.hasOwn(state, 'debuggerSession') &&
                !document.querySelector('#websocket-inspector, #runtime-hook-traffic, #request-memory-pivot'),
              nativeWorkspace: window.__rebSmokeNativeWorkspace,
              apiCollectionContractValid: isApiCollection(state.apiCollection),
              apiCollectionGeneration: state.apiCollection?.generation,
              apiCollectionStoreVisible: document.querySelector('#collection-generation')?.textContent,
              apiCollectionWriteExercised: \(exerciseCollectionWrite ? "true" : "false"),
              localAnalystContractValid: isLocalAnalystWorkspace(state.localAnalyst),
              localAnalystGeneration: state.localAnalyst?.generation,
              localAnalystRunnerAvailable: state.localAnalystRunner?.available === true,
              localAnalystWriteExercised: \(exerciseAnalystWrite ? "true" : "false"),
              localAnalystRunOutcome: window.__rebSmokeAnalyst?.result?.outcome ?? null,
              localAnalystRunResult: window.__rebSmokeAnalyst?.result?.result_text ?? null,
              decoderContractValid: isDecoderEngine(window.__rebSmokeDecoder?.decoder),
              decoderAvailable: window.__rebSmokeDecoder?.decoder?.available === true,
              decoderTransformText: window.__rebSmokeDecoder?.transform?.utf8_text ?? null,
              decoderSignatureStatus: window.__rebSmokeDecoder?.verification?.signature_status ?? null,
              nativeWasmStatus: window.__rebSmokeWasm?.status ?? null,
              nativeWasmInstructions: window.__rebSmokeWasm?.instructions ?? null,
              nativeDeobfuscationEngine: window.__rebSmokeDeobfuscation?.engine ?? null,
              nativeDeobfuscationText: window.__rebSmokeDeobfuscation?.representation?.text ?? null,
              smokeExerciseError: window.__rebSmokeExerciseError,
              traceEnabled: !document.querySelector('#trace-origin')?.disabled,
              traceSteps: document.querySelectorAll('#backtrace-steps .trace-step').length,
              traceCoverage: document.querySelector('#coverage-value')?.textContent,
              traceReachedCanvas: [...document.querySelectorAll('.step-title')]
                .some(step => step.textContent === 'canvas · api_call'),
              viewport: [window.innerWidth, window.innerHeight, window.devicePixelRatio],
              trafficColumns: getComputedStyle(document.querySelector('.traffic-grid')).gridTemplateColumns
            })
            """
          webView.evaluateJavaScript(inspection) { result, error in
            if let error {
              print("SMOKE_ERROR \(error.localizedDescription)")
            } else {
              print("SMOKE_OK \(result ?? "no result")")
            }
            NSApp.terminate(nil)
          }
        }
      }
    }
  }
}

@main
private enum OriginTraceMain {
  static func main() {
    if CommandLine.arguments.contains("--check-native-ui-url") {
      checkNativeUIURLs()
      return
    }
    let application = NSApplication.shared
    let delegate = OriginTraceApp()
    application.delegate = delegate
    application.run()
  }
}
