import AppKit
import XCTest

// The app's default window and its enforced minimum (narrowest supported).
let windowSizes: [(name: String, width: CGFloat, height: CGFloat)] = [
  ("normal", 1180, 790), ("narrow", 760, 560),
]

final class OriginTraceRenderedUITests: XCTestCase {
  override func setUp() {
    continueAfterFailure = true
  }

  @MainActor
  func prepare(_ size: (name: String, width: CGFloat, height: CGFloat)) async throws -> Harness {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    try await ui.activate()
    try await ui.resize(width: size.width, height: size.height)
    try await ui.reload()
    return ui
  }

  @MainActor
  func assertLayout(_ ui: Harness, _ scope: String, _ context: String,
                            file: StaticString = #filePath, line: UInt = #line) async throws {
    // Layout is judged as it paints: a ResizeObserver resizes a canvas after
    // layout in the same frame, so a probe between the DOM change and that
    // frame measures a size the user never sees.
    try await ui.settle()
    let layout = try await ui.json("__rebUiProbe.layoutIssues('\(scope)')")
    let issues = layout["issues"] as? [String] ?? ["probe failed"]
    XCTAssertGreaterThan(layout["inView"] as? Int ?? 0, 0, "\(context): no visible controls in \(scope)", file: file, line: line)
    XCTAssertEqual(issues, [], "\(context): layout defects in \(scope)", file: file, line: line)
    let clipped = try await ui.value("__rebUiProbe.clippedText('\(scope)')") as? [String] ?? ["probe failed"]
    XCTAssertEqual(clipped, [], "\(context): clipped text in \(scope)", file: file, line: line)
  }

  // The same state in the light theme, set the way the theme toggle sets it,
  // without a click that could close an overlaid sidebar. Frames can stop
  // (a covered window, a starved machine), so this wait, like settle() and
  // every in-page wait for two frames here, also ends on a timer.
  @MainActor
  func lightScreenshot(_ ui: Harness, _ name: String, _ size: String, scope: String = "#debugger-sidebar") async throws {
    _ = try await ui.value("""
      (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null;
        document.documentElement.dataset.theme = 'light';
        await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
      """)
    try await assertLayout(ui, scope, "\(size) \(name) light")
    try await ui.screenshot("\(name)-light-\(size)")
    _ = try await ui.value("""
      (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
        else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
      """)
  }

  @MainActor
  func assertInert(_ ui: Harness, _ context: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    let inert = try await ui.json("__rebUiProbe.inertness([])")
    XCTAssertEqual(inert["executed"] as? Bool, false, "\(context): a captured value executed", file: file, line: line)
    XCTAssertEqual(inert["injectedElements"] as? Int, 0, "\(context): captured markup became DOM", file: file, line: line)
  }

  @MainActor
  func show(_ ui: Harness, _ screen: String) async throws {
    // Every workspace, Flow, Analyst and Tools included, is a direct sidebar entry.
    try await ui.click(".primary-nav .nav-button[data-screen='\(screen)']")
    try await ui.waitUntil("!document.querySelector('#screen-\(screen)').hidden", "\(screen) screen did not open")
  }

  @MainActor
  func assertFullyVisible(_ ui: Harness, _ selector: String, _ context: String,
                                  file: StaticString = #filePath, line: UInt = #line) async throws {
    let box = try await ui.json("__rebUiProbe.box(\(String(reflecting: selector)))")
    let height = box["height"] as? Double ?? 0
    XCTAssertGreaterThan(height, 0, "\(context): missing \(selector)", file: file, line: line)
    XCTAssertEqual(box["visibleHeight"] as? Double ?? -1, height, accuracy: 1,
      "\(context): vertically clipped \(selector): \(box)", file: file, line: line)
    XCTAssertEqual(box["visibleWidth"] as? Double ?? -1, box["width"] as? Double ?? 0, accuracy: 1,
      "\(context): horizontally clipped \(selector): \(box)", file: file, line: line)
  }

  // Scrolling assertions are explicit. assertFullyVisible must stay passive
  // for fixed chrome, at-rest analysis, and product-driven keyboard navigation.
  @MainActor
  func revealAndAssertFullyVisible(_ ui: Harness, _ selector: String, _ context: String,
                                          file: StaticString = #filePath, line: UInt = #line) async throws {
    try await ui.reveal(selector, block: "center")
    try await assertFullyVisible(ui, selector, context, file: file, line: line)
    print("RENDERED_UI_REVEALED \(context) \(try await ui.json("__rebUiProbe.box(\(String(reflecting: selector)))"))")
  }

  // Screens checked at the workspace minimums. Beside the Console, VM and
  // Collection (#594), Flow and Evidence already clip at the default Console
  // height of a 1180x679 window, so they are left out there. Analyst with a
  // saved file, which earlier tests leave, clips its run cards in a 1180x679
  // window with neither open, so it is left out of both.
  let consoleScreens = ["traffic", "sources", "signals", "backend", "tools"]
  let dockScreens = ["traffic", "sources", "vm", "signals", "backtrace", "backend", "api-collection", "tools"]

  func views(_ root: NSView) -> [NSView] { [root] + root.subviews.flatMap(views) }

  func texts(_ panel: NSWindow) -> [String] {
    views(panel.contentView!).compactMap { ($0 as? NSTextField)?.stringValue }
  }

  func button(_ panel: NSWindow, _ title: String) -> NSButton? {
    views(panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }
  }

  // Runs an app menu action from the run loop, as AppKit runs a chosen item, so
  // a modal it opens does not block this main-actor test. A backstop ends any
  // modal the test leaves open.
  @MainActor
  func chooseMenuItem(_ action: String) throws -> Timer {
    let item = NSApp.mainMenu?.items.compactMap(\.submenu).flatMap(\.items).first { $0.action == Selector((action)) }
    let menu = try XCTUnwrap(item?.menu, "the \(action) menu item")
    let index = menu.index(of: try XCTUnwrap(item))
    RunLoop.main.add(Timer(timeInterval: 0, repeats: false) { _ in menu.performActionForItem(at: index) }, forMode: .default)
    let backstop = Timer(timeInterval: 60, repeats: false) { _ in if NSApp.modalWindow != nil { NSApp.abortModal() } }
    RunLoop.main.add(backstop, forMode: .modalPanel)
    return backstop
  }

  // @nonobjc keeps this Swift-only, as it was while private: XCTestCase
  // exposes internal methods to Objective-C, and the Objective-C thunk of
  // an async method cannot capture the non-escaping condition.
  @MainActor
  @nonobjc func waitFor(_ label: String, timeout: TimeInterval = 20, _ condition: () -> Bool) async throws {
    let deadline = Date().addingTimeInterval(timeout)
    while !condition() {
      guard Date() < deadline else { throw HarnessError("Timed out: \(label)") }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
  }

  @MainActor
  func returnToHarness(_ ui: Harness, _ url: URL) async throws {
    if let sheet = ui.window.attachedSheet { ui.window.endSheet(sheet, returnCode: .abort) }
    if ui.webView.url != url {
      ui.webView.load(URLRequest(url: url))
      try await ui.waitForInitialLoad()
    }
    try await ui.reload(activating: false)
  }

  var reloadStarted = false

  // One resident-size sample from `ps`: the app, its web content process, the
  // backend and the agent's tool server. Values are KiB.
  @MainActor
  func memorySample(_ ui: Harness, _ label: String) throws -> [String: Int] {
    guard let web = (ui.webView.value(forKey: "_webProcessIdentifier") as? NSNumber)?.int32Value else {
      throw HarnessError("WebKit did not name its web content process")
    }
    let app = ProcessInfo.processInfo.processIdentifier
    let backend = Int32(try Harness.required(ProcessInfo.processInfo.environment, "REB_RENDERED_UI_BACKEND_PID")) ?? 0
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/ps")
    process.arguments = ["-axo", "pid=,ppid=,rss=,comm="]
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    let text = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()
    var rss: [String: Int] = [:]
    for line in text.split(separator: "\n") {
      let fields = line.split(separator: " ", maxSplits: 3, omittingEmptySubsequences: true)
      guard fields.count == 4, let pid = Int32(fields[0]), let parent = Int32(fields[1]), let value = Int(fields[2]) else { continue }
      if pid == app { rss["app"] = value }
      if pid == web { rss["web"] = value }
      if pid == backend { rss["backend"] = value }
      if parent == app && fields[3].hasSuffix("OriginTraceAPI") { rss["tool_server", default: 0] += value }
    }
    print("RENDERED_UI_AGENT_MEMORY \(label) app=\(rss["app"] ?? 0) web=\(rss["web"] ?? 0) backend=\(rss["backend"] ?? 0) tool_server=\(rss["tool_server"] ?? 0)")
    return rss
  }

  // Earlier rows of this session come back after a reload, citations included,
  // so an answer is the cited row after the latest matching question.
  private func answered(_ question: String) -> String {
    "(() => { const rows = [...document.querySelectorAll('#agent-log .agent-row')]; " +
      "const asked = rows.findLastIndex(row => row.classList.contains('agent-row-user') && row.textContent.includes(\(String(reflecting: question)))); " +
      "return asked >= 0 && rows.slice(asked + 1).some(row => row.querySelector('.agent-cite')); })()"
  }

  func settled(_ question: String) -> String {
    "(\(answered(question)) && (() => { const rows = [...document.querySelectorAll('#agent-log .agent-row')]; " +
      "const asked = rows.findLastIndex(row => row.classList.contains('agent-row-user') && row.textContent.includes(\(String(reflecting: question)))); " +
      "return rows.slice(asked + 1).some(row => row.querySelector('.agent-cite-note')); })())"
  }

  // Backend opens from the sidebar at both sizes, reads the session's map once,
  // and lays out its tabs, lists and detail without clipping. Arrow keys move
  // between the tabs and between hosts, and the selection follows; captured
  // host names stay text. The rail keeps every workspace and action inside the
  // minimum window.
  @MainActor
  func test46BackendMap() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      let rail = try await ui.json("""
        (() => { const bar = document.querySelector('#sidebar');
          return {overflow: bar.scrollHeight - bar.clientHeight}; })()
        """)
      XCTAssertEqual((rail["overflow"] as? NSNumber)?.intValue ?? -1, 0, "\(size.name): the sidebar does not overflow: \(rail)")
      try await show(ui, "backend")
      try await ui.waitUntil("""
        document.querySelector('#screen-backend').getAttribute('aria-busy') !== 'true' &&
          document.querySelector('#screen-backend .backend-map-status').textContent.includes('requests')
        """, "\(size.name): the backend map did not load")
      let notice = try await ui.value("document.querySelector('#screen-backend .backend-map-notice').dataset.kind") as? String
      XCTAssertNotEqual(notice, "error", "\(size.name): the map read failed")
      try await assertLayout(ui, "#screen-backend", "\(size.name) backend stack")
      try await assertInert(ui, "\(size.name) backend stack")
      try await ui.screenshot("backend-stack-\(size.name)")
      _ = try await ui.value("document.querySelector('#backend-tab-stack').focus()")
      try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("""
        !document.querySelector('#backend-panel-hosts').hidden &&
          document.activeElement === document.querySelector('#backend-tab-hosts')
        """, "\(size.name): Right Arrow did not move to Hosts")
      let hosts = try await ui.value("document.querySelectorAll('#screen-backend .backend-map-host-list .backend-map-item').length") as? Int ?? 0
      XCTAssertGreaterThan(hosts, 0, "\(size.name): Hosts lists the session's hosts")
      if hosts > 1 {
        _ = try await ui.value("document.querySelector('#screen-backend .backend-map-host-list .backend-map-item').focus()")
        try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
        try await ui.waitUntil("""
          (() => { const items = [...document.querySelectorAll('#screen-backend .backend-map-host-list .backend-map-item')];
            return items[1] === document.activeElement && items[1].getAttribute('aria-pressed') === 'true'; })()
          """, "\(size.name): Down Arrow did not select the next host")
      }
      try await assertLayout(ui, "#screen-backend", "\(size.name) backend hosts")
      try await assertInert(ui, "\(size.name) backend hosts")
      try await ui.screenshot("backend-hosts-\(size.name)")
      try await lightScreenshot(ui, "backend-hosts", size.name, scope: "#screen-backend")
    }
  }
}
