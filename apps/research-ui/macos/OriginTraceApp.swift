import Cocoa
import Foundation
import WebKit

// The reb:// routes of the offline workspace: the packaged research-ui files
// it loads and the stored-evidence answers. Reads that only the bundled backend
// answers go to it (StoredEvidenceBackend.swift); LocalContentHandler answers
// the rest. Checks under tools/ read this route list here.
extension LocalContentHandler {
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
      case "/app.css", "/traffic_inspector.css", "/fingerprinting.css", "/sources_view.css", "/tool_workspaces.css", "/shell_layout.css", "/traffic_ledger.css", "/console_workbench.css", "/evidence_notebook.css", "/vm_workspace.css", "/vm_workbench.css", "/vm_states.css", "/screen_polish.css", "/workbench_polish.css", "/control_system.css", "/color_system.css", "/wasm_readable.css", "/xrefs_view.css", "/wasm_runner.css", "/entropy_map.css", "/wasm_identification.css", "/backend_map.css", "/block_graph.css", "/wasm_diff_view.css", "/value_flow_view.css", "/flow_graph.css", "/flow_workspace.css", "/agent_panel.css", "/session_panel.css", "/debugger_sidebar.css", "/debugger_pause.css", "/evidence_chips.css", "/wasm_comments.css":
        response = (
          try Data(contentsOf: indexURL.deletingLastPathComponent().appendingPathComponent(String(requestURL.path.dropFirst()))),
          "text/css; charset=utf-8", 200, [:]
        )
      case "/block_graph.js", "/block_graph_view.js", "/block_graph_panels.js", "/wasm_readable.js", "/block_graph_model.js", "/block_graph_layout.js", "/wasm_diff_view.js", "/wasm_comments.js", "/wasm_carry.js", "/graph_layout_client.js", "/flow_graph.js", "/flow_graph_viewport.js", "/flow_graph_draw.js", "/flow_graph_select.js", "/flow_graph_details.js", "/flow_graph_input.js", "/flow_graph_model.js", "/flow_graph_layout_order.js", "/flow_graph_layout_place.js", "/flow_graph_layout_route.js", "/flow_graph_layout.js", "/flow_graph_worker.js", "/flow_timeline.js", "/flow_workspace.js", "/flow_workspace_cfg.js", "/flow_workspace_related.js", "/flow_workspace_keys.js", "/pane_layout.js", "/fingerprint_canvas.js", "/fingerprint_view.js", "/vm_lab_sections.js", "/vm_lab_workspace.js", "/vm_lab.js", "/traffic_list.js", "/traffic_requests.js", "/traffic_selection.js", "/request_inspector.js", "/origin_trace_view.js", "/api_collection.js", "/local_analyst.js", "/local_analyst_view.js", "/decoder_tools.js", "/local_analyst_actions.js", "/source_catalog.js", "/source_window.js", "/source_content.js", "/source_deobfuscation.js", "/source_loading.js", "/evidence_poll.js", "/screen_controls.js", "/app_start.js", "/app.js", "/agent_panel.js", "/agent_panel_model.js", "/agent_panel_choices.js", "/agent_panel_transcript.js", "/agent_panel_tools.js", "/agent_panel_loop.js", "/agent_panel_session.js", "/agent_panel_menus.js", "/agent_panel_surface.js", "/session_panel.js", "/command_palette.js", "/count_text.js", "/evidence_chips.js", "/app_state.js", "/evidence_models.js", "/evidence_models_vm_records.js", "/evidence_models_request_records.js", "/evidence_models_responses.js", "/evidence_models_requests.js", "/evidence_models_vm.js", "/evidence_models_vm_opcodes.js", "/evidence_models_vm_dispatch.js", "/evidence_models_vm_workspace.js", "/evidence_records.js", "/evidence_observations.js", "/evidence_package.js", "/float32_inspector.js", "/evidence_comparison.js", "/source_syntax.js", "/source_syntax_mapping.js", "/source_syntax_pretty.js", "/source_syntax_tokens.js", "/source_syntax_highlight.js", "/source_format.js", "/code_view.js", "/source_facts.js", "/source_search.js", "/source_tree.js", "/investigation_navigation.js", "/investigation_notebook.js", "/evidence_names.js", "/wasm_function_names.js", "/invocation_sites.js", "/entropy_map.js", "/wasm_identification.js", "/backend_map.js", "/wasm_inspection.js", "/request_stack.js", "/traffic_view.js", "/traffic_view_rows.js", "/traffic_view_coverage.js", "/traffic_payload_model.js", "/traffic_payload.js", "/traffic_index.js", "/traffic_filter.js", "/traffic_columns.js", "/traffic_overview.js", "/traffic_copy.js", "/network_scope.js", "/request_tabs.js", "/traffic_response.js", "/traffic_headers.js", "/traffic_cookies.js", "/captured_client_templates.js", "/captured_client.js", "/captured_export_dialog.js", "/captured_export_formats.js", "/vm_semantics.js", "/vm_static.js", "/vm_static_view.js", "/vm_analysis_packs.js", "/vm_opcode_ledger.js", "/vm_opcode_ledger_view.js", "/vm_states_model.js", "/vm_states_draw.js", "/vm_states_values.js", "/vm_states_program.js", "/vm_states_time.js", "/vm_states_steps.js", "/vm_states.js", "/vm_contextual.js", "/vm_contextual_evidence.js", "/vm_contextual_view.js", "/vm_debugger.js", "/vm_program_workspace.js", "/xrefs_view.js", "/value_flow_view.js", "/wasm_runner.js", "/native_console_completion.js", "/native_console_transcript.js", "/native_console_results.js", "/native_console_document_start.js", "/native_console.js", "/debugger_sidebar.js", "/debugger_sidebar_records.js", "/debugger_sidebar_dom.js", "/debugger_sidebar_threads.js", "/debugger_sidebar_watch.js", "/debugger_sidebar_observations.js", "/debugger_sidebar_mount.js", "/debugger_pause.js":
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
        response = (Data("{\"contract_version\":2,\"available\":false,\"state\":\"idle\",\"session_id\":null,\"message\":\"The Console works in a live session: start one to use it. Captured evidence can be read without it.\"}".utf8), "application/json; charset=utf-8", 200, [:])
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
      sendError(error.message, status: error.status, code: error.code, to: urlSchemeTask)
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
}

final class OriginTraceApp: NSObject, NSApplicationDelegate, WKNavigationDelegate, NSMenuItemValidation, NSMenuDelegate {
  private(set) var window: NSWindow?
  private(set) weak var webView: WKWebView?
  private(set) var contentHandler: LocalContentHandler?
  private(set) var closeGuard: NativeCloseGuard?
  private(set) var harSave: NativeHarSave?
  private(set) var agentBridge: NativeAgentBridge?
  private(set) var sessionPanel: NativeSessionPanel?
  var harSaveSmoke: HarSaveSmoke?
  var closeSmoke: NativeCloseGuardSmoke?
  let liveSessionCoordinator = LiveSessionCoordinator()
  let smokeTest = ProcessInfo.processInfo.environment["REB_APP_SMOKE_TEST"] == "1"
  // The saved capture defaults and data sharing, which the start panel and
  // Settings share (Preferences.swift, with the precedence). An explicit
  // environment switch still decides for its app run.
  private(set) lazy var preferences = PreferencesStore(
    environment: ProcessInfo.processInfo.environment, applicationSupport: originTraceSupportURL())
  // The researcher's capture mode for this app run. It starts from the
  // environment and the saved choice and follows the start panel and
  // Settings, so a later panel or reopen never replaces Metadata with the
  // default.
  lazy var selectedCaptureMode = LiveCaptureMode.configured(
    ProcessInfo.processInfo.environment, saved: preferences.capture.mode)
  // The session options for this app run, held and saved as the mode is.
  lazy var selectedOptions = LiveSessionOptions.configured(
    ProcessInfo.processInfo.environment, saved: preferences.capture.options)
  // Whether the session on screen may send evidence to a model provider,
  // taken from the saved setting when it starts.
  private(set) var sessionSharing = SessionSharing()
  var settingsWindow: SettingsWindow?
  private(set) var appearance: NativeAppearance?
  // A --ui-url workspace is a session the app did not start, live while the
  // app runs.
  private(set) var showsExternalSession = false
  // The panel chose this run's mode, so it decides request content over an
  // inherited REB_CAPTURE_REQUEST_CONTENT, in reopens as well.
  var panelChoseMode = false
  // Continue Offline holds for the rest of the run: a reopen starts nothing.
  var automaticSessionSuppressed = false
  private(set) var localApplicationURL: URL?
  // The live workspace the app last opened, so its page is recognized after
  // its session ends.
  var liveWorkspaceURL: URL?
  // The session published its workspace while the window was still loading.
  var openLiveWorkspaceWhenLoaded = false
  // When the app last reloaded after the web content process stopped.
  var lastContentProcessReload: Date?
  // The stores the app was started with, which the offline workspace shows
  // again once a session opened for review is left by New Live Session.
  private(set) var configuredStores: EvidenceStores?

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

    // The appearance is set before any window or document draws.
    let appearance = NativeAppearance(controller: configuration.userContentController)
    appearance.apply(preferences.settings.appearance)
    appearance.chosen = { [weak self] choice in
      guard let self else { return }
      self.preferences.saveAppearance(choice)
      self.appearance?.apply(choice)
      self.settingsWindow?.refresh()
    }
    self.appearance = appearance

    let webView = WKWebView(frame: .zero, configuration: configuration)
    appearance.attach(webView)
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
    let harSave = NativeHarSave(webView: webView, window: window)
    configuration.userContentController.addScriptMessageHandler(
      harSave, contentWorld: .page, name: NativeHarSave.handlerName
    )
    // The stored-evidence document reads the bundled backend; a live workspace
    // document is served by its own loopback backend, which answers it directly.
    let liveDownloads = StoredEvidenceBackend.loopbackSession()
    harSave.download = { document, path, query, destination, done in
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
    self.harSave = harSave
    let agentBridge = NativeAgentBridge(webView: webView, window: window)
    configuration.userContentController.addScriptMessageHandler(
      agentBridge, contentWorld: .page, name: NativeAgentBridge.handlerName
    )
    self.agentBridge = agentBridge
    agentBridge.sharingAllowed = { [weak self] in self?.sessionSharing.allowed ?? false }
    agentBridge.sharingSaved = { [weak self] in self?.preferences.settings.dataSharing ?? false }
    agentBridge.openSettings = { [weak self] in self?.openSettings(pane: "agents") }
    let sessionPanel = NativeSessionPanel(
      webView: webView,
      siteStoreURL: InvocationSiteSet.storeURL(
        environment: ProcessInfo.processInfo.environment, applicationSupport: originTraceSupportURL()))
    sessionPanel.decide = { [weak self] choice in self?.answerLiveSessionPanel(choice) }
    sessionPanel.openSettings = { [weak self] in self?.openSettings(pane: "agents") }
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
    harSave?.navigationWillStart()
    agentBridge?.navigationWillStart()
    closeSmoke?.willTerminate()
    liveSessionCoordinator.stop()
    contentHandler?.stopStoredBackend()
  }

  let customBraveBundleIdentifier = "com.brave.Browser.development"
  let customBraveApplicationName = "Brave Browser Development.app"

  // Settings changed data sharing: off applies to the session on screen at
  // once and stops a running agent; on waits for the next session.
  func savedSharingChanged() {
    sessionSharing.savedChanged(to: preferences.settings.dataSharing)
    publishSharing()
  }

  // A session starts: it takes data sharing from the saved setting.
  func sessionStarted() {
    sessionSharing.sessionStarted(saved: preferences.settings.dataSharing)
    publishSharing()
  }

  private func publishSharing() {
    agentBridge?.sharingChanged()
    sessionPanel?.sharing = .init(on: sessionSharing.allowed, saved: preferences.settings.dataSharing)
    settingsWindow?.refresh()
  }

  // The only way the app replaces the window's document. The close guard and
  // HAR save trust only the URL loaded here.
  func load(_ url: URL) {
    closeGuard?.prepareForLoad(url)
    harSave?.prepareForLoad(url)
    agentBridge?.prepareForLoad(url)
    sessionPanel?.prepareForLoad(url)
    webView?.load(URLRequest(url: url))
    if url.scheme != "reb" { contentHandler?.stopStoredBackend() }
  }

  // The bundled backend's arguments: these evidence stores, the app's own, and
  // where the program that replays a recording is. That program belongs to one
  // build of the browser and stands beside it. The backend gets none of the
  // app's environment, so what names another one there goes along here.
  func storedBackendArguments(_ stores: EvidenceStores) -> [String] {
    let environment = ProcessInfo.processInfo.environment
    var arguments = [
      "--store", stores.events.path, "--trace-store", stores.trace.path,
      "--signal-store", stores.signals.path, "--artifacts", stores.artifacts.path,
      "--api-collection", configuredApiCollectionStore().path, "--local-analyst", configuredLocalAnalystStore().path,
      "--js-invocation-site-store", InvocationSiteSet.storeURL(
        environment: environment, applicationSupport: originTraceSupportURL()).path,
    ]
    for (flag, name) in [
      ("--replay-program", "REB_REPLAY_PROGRAM"), ("--replay-launcher", "REB_REPLAY_LAUNCHER"),
      ("--replay-global", "REB_REPLAY_GLOBAL"), ("--replay-worker-global", "REB_REPLAY_WORKER_GLOBAL"),
    ] {
      if let path = environment[name], !path.isEmpty { arguments += [flag, URL(fileURLWithPath: path).path] }
    }
    if let browser = customBraveApplicationURL() { arguments += ["--replay-browser", browser.path] }
    return arguments
  }

  func presentOriginTraceWindow() {
    guard let window else { return }
    if window.isMiniaturized {
      window.deminiaturize(nil)
    }
    NSApp.activate(ignoringOtherApps: true)
    // Activation and reopen callbacks can run inside an alert's modal loop.
    // Rekeying the evidence window there steals Return from the safe default.
    (NSApp.modalWindow ?? window).makeKeyAndOrderFront(nil)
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

  func originTraceSupportURL() -> URL {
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

  private func configureApplicationIcon(resourcesURL: URL) {
    let iconURL = resourcesURL.appendingPathComponent("OriginTrace.icns")
    guard let icon = NSImage(contentsOf: iconURL) else {
      return
    }
    NSApp.applicationIconImage = icon
  }

  func presentFatalError(_ message: String) {
    let alert = NSAlert()
    alert.alertStyle = .critical
    alert.messageText = "Origin Trace could not start"
    alert.informativeText = message
    alert.runModal()
    NSApp.terminate(nil)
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
