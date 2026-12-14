import Cocoa
import CoreFoundation
import CryptoKit
import Darwin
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
      case "/app.css", "/wasm_readable.css", "/xrefs_view.css", "/wasm_runner.css", "/entropy_map.css", "/wasm_identification.css", "/backend_map.css", "/block_graph.css", "/wasm_diff_view.css", "/value_flow_view.css", "/flow_graph.css", "/flow_workspace.css", "/agent_panel.css", "/session_panel.css", "/debugger_sidebar.css", "/debugger_pause.css", "/evidence_chips.css":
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
