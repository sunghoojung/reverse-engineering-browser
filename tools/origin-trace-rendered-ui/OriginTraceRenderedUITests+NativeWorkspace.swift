import AppKit
import XCTest

extension OriginTraceRenderedUITests {
  // The bundled reb:// workspace answers its requests natively. A request the
  // page no longer owns, because the page reloaded while a run that never
  // ends held it, must not be answered: WebKit raises on a reply to a stopped
  // request, which ended the app. A run has no deadline, so stopping its
  // request must terminate the runner and free its slot, and the next run
  // gets its own answer instead of 409.
  @MainActor
  func test21StoppedRequestIsNotAnswered() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let arguments = ProcessInfo.processInfo.arguments
    let store = arguments.firstIndex(of: "--local-analyst").flatMap { arguments.indices.contains($0 + 1) ? arguments[$0 + 1] : nil }
    guard let store, store.contains("reb-rendered-ui-") else {
      throw HarnessError("The bundled workspace must use the harness Analyst store, not Application Support: \(arguments)")
    }
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object' && state.localAnalystLoaded",
      timeout: 30, "the bundled workspace did not load")
    let runner = "fetch('/api/local-analyst/runner', {cache: 'no-store'}).then(response => response.json())"
    let post = "{method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)}"
    // Save a script that never returns, then run it without awaiting its answer.
    let saved = try await ui.json(
      """
      (async () => {
        const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json());
        const files = current.files.map(({content_bytes, created_at_ms, updated_at_ms, ...file}) => file);
        const id = Math.max(0, ...files.map(file => file.id)) + 1, source = 'for (;;) {}';
        let body = {action: 'replace_local_analyst_workspace', expected_generation: current.generation, folders: current.folders,
          files: [...files, {id, folder_id: 1, name: '__stopped-request.js', kind: 'analyst-script', language: 'javascript', content: source},
            {id: id + 1, folder_id: 1, name: '__next-run.js', kind: 'analyst-script', language: 'javascript', content: 'return 1;'}]};
        const library = await fetch('/api/local-analyst/actions', \(post)).then(response => response.json());
        window.__rebRun = {action: 'run_local_analyst_script', protocol_version: 2, run_id: 1, script_id: id,
          library_generation: library.generation, source, variables: {}, evidence: {events: [], artifacts: [], trace_edges: [],
          signal_profiles: [], vm_analysis: null, selected_artifact: null, summary: {}}, confirmed: true, confirmed_sensitive: false};
        body = window.__rebRun;
        fetch('/api/local-analyst/actions', \(post)).catch(() => {});
        return {run: JSON.stringify(window.__rebRun), files: JSON.stringify(files), generation: library.generation};
      })()
      """)
    let run = try XCTUnwrap(saved["run"] as? String)
    try await ui.waitUntil("\(runner).then(state => state.active_run_id === 1)", timeout: 10, "the analyst runner did not start")
    _ = try await ui.script("window.__rebOutgoingDocument = true; return true;")
    ui.webView.reload()
    try await ui.waitUntil("window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not reload")
    // The reload stops the request, which terminates the runner at once.
    try await ui.waitUntil("\(runner).then(state => state.active_run_id === null)", timeout: 10, "stopping the request did not end its run")
    let second = try await ui.json(
      "(async () => { const run = JSON.parse(\(String(reflecting: run))); " +
      "const body = {...run, run_id: 2, script_id: run.script_id + 1, source: 'return 1;'}; " +
      "const response = await fetch('/api/local-analyst/actions', \(post)); return {status: response.status, outcome: (await response.json()).outcome}; })()")
    XCTAssertEqual(second["status"] as? Int, 200, "the next run gets its own answer: \(second)")
    XCTAssertEqual(second["outcome"] as? String, "completed", "the next run reaches the runner: \(second)")
    let files = try XCTUnwrap(saved["files"] as? String)
    let generation = try XCTUnwrap(saved["generation"] as? Int)
    _ = try await ui.value(
      "(async () => { const body = {action: 'replace_local_analyst_workspace', expected_generation: \(generation), " +
      "folders: (await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json())).folders, files: JSON.parse(\(String(reflecting: files)))}; " +
      "return (await fetch('/api/local-analyst/actions', \(post))).status; })()")
    try await returnToHarness(ui, harnessURL)
  }

  // Ends the page's web content process with SIGKILL, as a crash would. Its
  // process ID comes from WebKit's testing interface; WebKit's own kill request
  // is not reported to the app as a stop. Page JavaScript cannot run until
  // something reloads the page, so whether a reload starts is observed natively.
  @MainActor
  private func stopContentProcess(_ ui: Harness) async throws -> NSKeyValueObservation {
    guard ui.webView.responds(to: Selector(("_webProcessIdentifier"))),
      let pid = (ui.webView.value(forKey: "_webProcessIdentifier") as? NSNumber)?.int32Value, pid > 0
    else { throw XCTSkip("This WebKit does not name its content process") }
    _ = try await ui.script("window.__rebOutgoingDocument = true; return true;")
    reloadStarted = false
    let observation = ui.webView.observe(\.isLoading, options: [.new]) { [weak self] view, _ in
      if view.isLoading { self?.reloadStarted = true }
    }
    guard kill(pid, SIGKILL) == 0 else { throw HarnessError("Could not stop web content process \(pid): errno \(errno)") }
    return observation
  }

  // A web content process that stops leaves an empty window. The app reloads
  // its workspace once; if it stops again soon after, it asks before reloading.
  @MainActor
  func test23WorkspaceReloadsAfterContentProcessStops() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)
    try await ui.reload(activating: false)
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let reloaded = "window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object' && state.requests.length > 0"
    var observation = try await stopContentProcess(ui)
    try await waitFor("the workspace to reload after its content process stopped", timeout: 10) { reloadStarted }
    observation.invalidate()
    try await ui.waitUntil(reloaded, timeout: 30, "the reloaded workspace did not show its evidence")
    XCTAssertEqual(ui.webView.url, harnessURL, "the same workspace reloads")
    try await ui.screenshot("content-process-reloaded")
    let backstop = Timer(timeInterval: 60, repeats: false) { _ in if NSApp.modalWindow != nil { NSApp.abortModal() } }
    RunLoop.main.add(backstop, forMode: .modalPanel)
    defer { backstop.invalidate() }
    observation = try await stopContentProcess(ui)
    defer { observation.invalidate() }
    do {
      try await waitFor("the repeated-stop decision") { NSApp.modalWindow != nil || reloadStarted }
      XCTAssertFalse(reloadStarted, "a second stop within 30 seconds must ask before reloading")
      let panel = try XCTUnwrap(NSApp.modalWindow)
      XCTAssertTrue(texts(panel).contains("The workspace stopped again"), "\(texts(panel))")
      try await Task.sleep(nanoseconds: 1_500_000_000)
      try ui.screenshot(window: panel, "content-process-stopped-again")
      try XCTUnwrap(button(panel, "Reload")).performClick(nil)
    } catch {
      if NSApp.modalWindow != nil { NSApp.abortModal() }
      throw error
    }
    try await waitFor("Reload to start", timeout: 10) { reloadStarted }
    try await ui.waitUntil(reloaded, timeout: 30, "Reload did not restore the workspace")
    XCTAssertEqual(ui.webView.url, harnessURL)
  }
}
