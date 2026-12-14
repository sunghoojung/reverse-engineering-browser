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

  // The Graph pane draws the session's stacks from paged answers and keeps
  // its words whole: the heading's title, count and state, and the footer's
  // stack count, are never cut. A card lights its stacks once they are read,
  // V draws their lineage alone, Fit reaches the whole session, and Details
  // lists every caller and callee. With REB_RENDERED_UI_FLOW_STORES the same
  // pane also opens that large session from its own backend.
  @MainActor
  func test45FlowGraphPane() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      // The worker's request is in the session that holds the stacks.
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.workerStackHost)
      try await show(ui, "backtrace")
      try await flowGraphPane(ui, size.name, ready: 60)
    }
    guard let large = ProcessInfo.processInfo.environment["REB_RENDERED_UI_FLOW_URL"].flatMap(URL.init(string:)) else { return }
    let ui = try await prepare(windowSizes[0])
    let harnessPage = try XCTUnwrap(ui.webView.url)
    try await ui.load(large)
    try await ui.activate()
    // A lag monitor from the first frame: the longest the page went without
    // running a task while the pane read, folded and drew the session.
    _ = try await ui.value("""
      (() => { window.__rebFlowLag = {max: 0, started: performance.now()}; let last = performance.now();
        const tick = () => { const now = performance.now(); window.__rebFlowLag.max = Math.max(window.__rebFlowLag.max, now - last); last = now; window.__rebFlowLag.timer = setTimeout(tick, 16); };
        tick(); return true; })()
      """)
    // Flow takes its session from the captured requests, so the list is
    // read first.
    try await show(ui, "traffic")
    try await ui.waitUntil("document.querySelector('#screen-traffic .request-row') !== null", timeout: 600, "large: the session's requests were not listed")
    // Each state the pane passes through, timed from Flow being shown.
    _ = try await ui.value("""
      (() => { const host = document.querySelector('#flow-graph-host'), box = host.querySelector('.flow-graph-state'), started = performance.now();
        const phases = window.__rebFlowPhases = [];
        const note = () => { const phase = `${host.dataset.state}: ${box.hidden ? '' : box.querySelector('strong')?.textContent ?? ''}`;
          if (phases.at(-1)?.phase !== phase) phases.push({phase, at: Math.round(performance.now() - started) / 1000}); };
        new MutationObserver(note).observe(host, {attributes: true, attributeFilter: ['data-state'], subtree: false});
        new MutationObserver(note).observe(box, {childList: true, subtree: true, characterData: true, attributes: true});
        // WebKit slows a page whose window is hidden or in the background.
        const mark = phase => phases.push({phase, at: Math.round(performance.now() - started) / 1000});
        document.addEventListener('visibilitychange', () => mark(`page ${document.visibilityState}`));
        window.addEventListener('blur', () => mark('window blurred'));
        window.addEventListener('focus', () => mark('window focused'));
        note(); return true; })()
      """)
    let reportPhases: () async throws -> Void = {
      let phases = try await ui.value("window.__rebFlowPhases.map(item => `${item.phase} at ${item.at} s`).join(' → ')") as? String ?? ""
      print("RENDERED_UI_FLOW large phases: \(phases)")
    }
    try await show(ui, "backtrace")
    do { try await flowGraphPane(ui, "large", ready: 1800) } catch { try? await reportPhases(); throw error }
    try await reportPhases()
    let lag = try await ui.json("({max: Math.round(window.__rebFlowLag.max), seconds: Math.round(performance.now() - window.__rebFlowLag.started) / 1000})")
    print("RENDERED_UI_FLOW large session: longest task gap \(lag["max"] ?? "?") ms over \(lag["seconds"] ?? "?") s")
    // Triskel in the background: Cancel stops a run in progress and offers
    // the realms it left; asked, Triskel counts its seconds beside Cancel
    // over the layered drawing, and Cancel stops it and offers it again.
    let triskel = "document.querySelector('#flow-graph-host .flow-graph-triskel')"
    let elapsed = "document.querySelector('#flow-graph-host .flow-graph-engine-run')"
    let engine = "document.querySelector('#flow-graph-host .flow-graph-engine')"
    try await ui.waitUntil("!\(triskel).hidden || (\(elapsed).hidden && !/waiting/.test(\(engine).title))", timeout: 600, "large: Triskel's state was not shown")
    if try await ui.value("!\(triskel).hidden && \(triskel).textContent === 'Cancel'") as? Bool == true {
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("\(elapsed).hidden && !/waiting/.test(\(engine).title)", timeout: 60, "large: Cancel did not stop the unasked realms")
    }
    if try await ui.value("!\(triskel).hidden && \(triskel).textContent === 'Lay out with Triskel'") as? Bool == true {
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("\(triskel).textContent === 'Cancel' && /^Laying out with Triskel · \\d+ s$/.test(\(elapsed).textContent) && document.querySelector('#flow-graph-host .flow-graph-state').hidden",
        timeout: 60, "large: Lay out with Triskel did not run Triskel over the drawing")
      try await assertLayout(ui, "#flow-graph-host .flow-graph-status", "large Graph status while Triskel runs")
      try await ui.screenshot("flow-graph-triskel-large")
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("!\(triskel).hidden && \(triskel).textContent === 'Lay out with Triskel' && \(elapsed).hidden && /Triskel was stopped/.test(\(engine).title)",
        timeout: 60, "large: Cancel did not stop Triskel")
      print("RENDERED_UI_FLOW large: Lay out with Triskel ran over the drawing and Cancel stopped it")
    } else {
      print("RENDERED_UI_FLOW large: Triskel laid out every realm unasked")
    }
    // The narrow window shows one pane at a time; the heading keeps its
    // whole text with the large session's counts there too.
    try await ui.resize(width: windowSizes[1].width, height: windowSizes[1].height)
    if try await ui.value("document.querySelector('#flow-pane-graph').dataset.shown !== 'true'") as? Bool == true {
      try await ui.click("#flow-tab-graph")
    }
    try await ui.waitUntil("document.querySelector('#flow-graph-host').dataset.state === 'ready'", timeout: 60, "large narrow: the Graph pane did not draw")
    try await assertFlowHeading(ui, "large narrow")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-tools", "large narrow Graph tools")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-status", "large narrow Graph status")
    try await ui.screenshot("flow-graph-narrow-large")
    try await ui.load(harnessPage)
  }

  // Every part of the Flow graph heading shows its whole text, whatever the
  // tools and an open Details drawer take, and its counts are grouped; the
  // tools wrap left of the drawer rather than run under it.
  @MainActor
  private func assertFlowHeading(_ ui: Harness, _ name: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    try await ui.settle()
    let heading = try await ui.json("""
      (() => { const graph = document.querySelector('#flow-graph-host'), parts = [...graph.querySelectorAll('.flow-graph-heading > *')];
        const tools = graph.querySelector('.flow-graph-tools').getBoundingClientRect(), box = graph.querySelector('.flow-graph-heading').getBoundingClientRect();
        const drawer = graph.querySelector('.flow-graph-inspector'), edge = drawer && !drawer.hidden ? drawer.getBoundingClientRect().left : Infinity;
        return {cut: parts.filter(part => part.textContent && part.scrollWidth > part.clientWidth + 0.5).map(part => part.textContent),
          text: parts.map(part => part.textContent).join(' '), overlap: !(tools.top >= box.bottom || tools.left >= box.right),
          underDrawer: box.right > edge + 0.5, toolsUnderDrawer: tools.right > edge + 0.5}; })()
      """)
    print("RENDERED_UI_FLOW \(name) heading: \(heading["text"] ?? "?")")
    XCTAssertEqual(heading["cut"] as? [String], [], "\(name): the heading is cut: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["overlap"] as? Bool, false, "\(name): the tools cover the heading: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["underDrawer"] as? Bool, false, "\(name): Details covers the heading: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["toolsUnderDrawer"] as? Bool, false, "\(name): Details covers the tools: \(heading)", file: file, line: line)
    let text = heading["text"] as? String ?? ""
    XCTAssertTrue(text.contains("stack"), "\(name): the heading names the stacks: \(heading)", file: file, line: line)
    XCTAssertNil(text.range(of: #"\d{4}"#, options: .regularExpression), "\(name): a heading count is not grouped: \(heading)", file: file, line: line)
  }

  @MainActor
  private func flowGraphPane(_ ui: Harness, _ name: String, ready: TimeInterval) async throws {
    // One pane at a time in a narrow window: the Graph is the first.
    if try await ui.value("document.querySelector('#flow-pane-graph').dataset.shown !== 'true'") as? Bool == true {
      try await ui.click("#flow-tab-graph")
    }
    let started = Date()
    try await ui.waitUntil("['ready', 'empty', 'error', 'unavailable'].includes(document.querySelector('#flow-graph-host').dataset.state)",
      timeout: ready, "\(name): the Graph pane did not draw")
    let state = try await ui.json("({state: document.querySelector('#flow-graph-host').dataset.state, text: document.querySelector('#flow-graph-host .flow-graph-state').innerText})")
    XCTAssertEqual(state["state"] as? String, "ready", "\(name): the Graph pane did not draw: \(state)")
    guard state["state"] as? String == "ready" else { return }
    print(String(format: "RENDERED_UI_FLOW %@: drawn in %.1f s", name, Date().timeIntervalSince(started)))
    try await assertFlowHeading(ui, name)
    // An empty timeline is a strip, never a dock of empty space.
    let dock = try await ui.json("""
      ({state: document.querySelector('#flow-timeline').dataset.state ?? '', height: document.querySelector('#flow-pane-timeline').getBoundingClientRect().height,
        shown: document.querySelector('#flow-pane-timeline').dataset.shown})
      """)
    if ["idle", "empty"].contains(dock["state"] as? String ?? ""), dock["shown"] as? String == "true" {
      XCTAssertLessThanOrEqual(dock["height"] as? Double ?? 999, 34, "\(name): an empty timeline keeps only its head: \(dock)")
    }
    // The footer's count stays whole however long the line before it.
    let footerInside: () async throws -> [String: Any] = {
      try await ui.json("""
        (() => { const line = document.querySelector('#flow-graph-host .flow-graph-selection').getBoundingClientRect(),
          count = document.querySelector('#flow-graph-host .flow-graph-selection-count').getBoundingClientRect();
          return {inside: count.left >= line.left - 0.5 && count.right <= line.right + 0.5 && count.width > 0, title: document.querySelector('#flow-graph-host .flow-graph-selection').title}; })()
        """)
    }
    let count = "document.querySelector('#flow-graph-host .flow-graph-selection-count')?.textContent ?? ''"
    _ = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-canvas').focus({focusVisible: true})")
    // A chosen request lights the stacks its record named, read on demand.
    if try await ui.value("document.querySelector('#flow-graph-host .flow-graph-selection-what').textContent.startsWith('Selected request')") as? Bool == true {
      try await ui.waitUntil("/^[\\d,]+ stacks? · [\\d,]+ cards?$/.test(\(count))", timeout: 60, "\(name): the selected request's stacks were not read")
      let footer = try await footerInside()
      XCTAssertEqual(footer["inside"] as? Bool, true, "\(name): the request's counts are cut from the footer: \(footer)")
      try await ui.screenshot("flow-graph-request-\(name)")
      try await ui.key(53, "\u{1B}")
    }
    // A card from the keyboard: its stacks are read on demand.
    try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
    try await ui.waitUntil("/^[\\d,]+ stacks?$/.test(\(count))", timeout: 60, "\(name): the selected card's stacks were not read")
    let footer = try await footerInside()
    XCTAssertEqual(footer["inside"] as? Bool, true, "\(name): the stack count is cut from the footer: \(footer)")
    try await ui.screenshot("flow-graph-selected-\(name)")
    // V draws the lit stacks alone, left to right, and V again returns.
    try await ui.key(9, "v")
    try await ui.waitUntil("document.querySelector('#flow-graph-host').hasAttribute('data-lineage') && document.querySelector('#flow-graph-host .flow-graph-engine').textContent.startsWith('Lineage')",
      timeout: 60, "\(name): V did not draw the lineage")
    try await ui.screenshot("flow-graph-lineage-\(name)")
    try await ui.key(9, "v")
    try await ui.waitUntil("!document.querySelector('#flow-graph-host').hasAttribute('data-lineage')", "\(name): V again did not return to the session")
    // Details lists every caller and callee; nothing is counted as more.
    try await ui.key(34, "i")
    try await ui.waitUntil("!document.querySelector('#flow-graph-host .flow-graph-inspector').hidden", "\(name): I did not open Details")
    let details = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-inspector').innerText") as? String ?? ""
    XCTAssertNil(details.range(of: #"\b\d[\d,]* more\b"#, options: .regularExpression), "\(name): Details counts entries it does not list: \(details)")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-inspector", "\(name) Graph details")
    try await assertFlowHeading(ui, "\(name) with Details")
    try await ui.screenshot("flow-graph-details-\(name)")
    _ = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-canvas').focus({focusVisible: true})")
    try await ui.key(53, "\u{1B}")
    try await ui.key(53, "\u{1B}")
    // Fit shows the whole session: below the box zoom, one block per realm.
    try await ui.key(29, "0")
    try await ui.settle()
    let zoom = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-zoom').textContent") as? String ?? ""
    print("RENDERED_UI_FLOW \(name): Fit at \(zoom)")
    try await ui.screenshot("flow-graph-fit-\(name)")
    // The tools float over the canvas by design; the probe covers them alone.
    try await lightScreenshot(ui, "flow-graph-fit", name, scope: "#flow-graph-host .flow-graph-tools")
    try await assertInert(ui, "\(name) flow graph")
  }

  @MainActor
  func test15BacktraceTimeAdjacentRow() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "adjacent.trace.test")
      try await ui.waitUntil(
        "(document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.innerText ?? '').includes('adjacent.trace.test')",
        "\(size.name): adjacent.trace.test was not selected")
      try await show(ui, "backtrace")
      try await ui.waitUntil("document.querySelectorAll('#backtrace-steps .trace-row').length === 3",
        "\(size.name): the time-adjacent trace did not load")
      let rows = try await ui.value("""
        [...document.querySelectorAll('#backtrace-steps .trace-row')].map(row => ({
          gap: row.parentElement.classList.contains('gap'),
          title: row.querySelector('.step-title')?.textContent ?? '',
          kind: row.querySelector('.step-kind')?.textContent ?? '',
          label: row.querySelector('.trace-link-type')?.textContent ?? '',
          style: row.querySelector('.trace-link-type')?.className ?? ''}))
        """) as? [[String: Any]] ?? []
      XCTAssertEqual(rows.count, 3, "\(size.name): target, gap and adjacency rows: \(rows)")
      guard rows.count == 3 else { continue }
      XCTAssertEqual(rows[0]["kind"] as? String, "Selected request", "\(size.name): \(rows[0])")
      XCTAssertEqual(rows[1]["gap"] as? Bool, true, "\(size.name): the missing-predecessor gap stays in place: \(rows[1])")
      XCTAssertEqual(rows[2]["title"] as? String, "network · request_initiated", "\(size.name): \(rows[2])")
      XCTAssertEqual(rows[2]["kind"] as? String, "Time-adjacent record · no recorded link", "\(size.name): \(rows[2])")
      XCTAssertEqual(rows[2]["label"] as? String, "Time-adjacent only", "\(size.name): \(rows[2])")
      XCTAssertTrue((rows[2]["style"] as? String ?? "").contains("adjacency"), "\(size.name): weaker class styling: \(rows[2])")
      let coverage = try await ui.value("document.querySelector('#coverage-value').textContent") as? String ?? ""
      XCTAssertTrue(coverage.hasPrefix("0% trace coverage"), "\(size.name): proximity does not raise coverage: \(coverage)")
      XCTAssertTrue(coverage.contains("1 time-adjacent record, excluded from coverage"), "\(size.name): \(coverage)")

      // Arrow keys move from the selected request through the gap to the
      // adjacency row, which then owns visible focus and the inspector. WebKit
      // does not focus a button on click; enter the list the way a loaded
      // trace focuses its selected row, with focusVisible so ArrowDown keeps
      // the keyboard ring. Product focus scrolls the row into view.
      _ = try await ui.value("document.querySelector('#backtrace-steps .trace-row').focus({focusVisible:true})")
      for _ in 0..<2 { try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad]) }
      try await assertFullyVisible(ui, "#backtrace-steps .trace-step:last-child .trace-row", "\(size.name) arrow-focused row")
      let focus = try await ui.json("__rebUiProbe.focusState()")
      let selected = try await ui.value("document.activeElement?.closest('.trace-row')?.getAttribute('aria-pressed') ?? ''") as? String
      XCTAssertEqual(selected, "true", "\(size.name): ArrowDown selects the adjacency row: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): adjacency row shows keyboard focus: \(focus)")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): \(focus)")
      let details = try await ui.value("document.querySelector('#trace-step-details').innerText") as? String ?? ""
      XCTAssertTrue(details.contains("Not a predecessor and not value flow"), "\(size.name): inspector names the class: \(details)")
      try await revealAndAssertFullyVisible(ui, "#backtrace-steps .trace-step:last-child .trace-row", "\(size.name) adjacency row")
      // Coverage lives above the steps scroller, so centering the last row
      // cannot scroll it away or cover earlier rows.
      try await assertFullyVisible(ui, "#coverage-value", "\(size.name) coverage line")
      try await assertInert(ui, "\(size.name) flow lineage")
      // The flow graph's tools float over its own canvas by design, so the
      // layout probe covers the Flow head, toolbar and Lineage, and the pane
      // switch where the narrow window shows one pane at a time.
      let scopes = ["#screen-backtrace > .flow-head", "#screen-backtrace > .flow-toolbar", "#flow-pane-lineage"] + (size.name == "narrow" ? ["#flow-tabs"] : [])
      for scope in scopes {
        try await assertLayout(ui, scope, "\(size.name) time-adjacent lineage \(scope)")
      }
      try await ui.screenshot("flow-lineage-time-adjacent-\(size.name)")
    }
  }

  // The Console transcript keeps every entry and draws only the rows near the
  // viewport. This test's page fetch stands in for a live capture document
  // that logs twelve thousand messages of mixed heights and then one of 1 MiB,
  // so WebKit itself lays out the window: the drawn rows stay few and always
  // cover the viewport, the scroll offset, PageDown, Home, End and Command-Up
  // and -Down reach every part of the transcript, Home lands on the start and
  // stays there even when pressed while PageDown still moves, the large
  // message is drawn whole and inside its wrap width, and search finds a row
  // that is not in the document.
  @MainActor
  func test45ConsoleTranscriptKeepsEveryEntry() async throws {
    // The rows in the document, the largest gap between visible rows, and the
    // message numbers drawn, in order. Gaps and the end are whole pixels, since
    // rows lay out at fractions of one.
    let window = """
      (() => {
        const scroll = document.querySelector('#native-console-scroll'), view = scroll.getBoundingClientRect();
        const top = view.top + scroll.clientTop, bottom = top + scroll.clientHeight;
        const rows = [...document.querySelector('#native-console-output').children], boxes = rows.map(row => row.getBoundingClientRect());
        const number = row => Number(/^rendered message (\\d+)/.exec(row.querySelector('pre')?.textContent ?? '')?.[1] ?? -1);
        let edge = top, gap = 0;
        for (const box of boxes.filter(box => box.bottom > top + 0.5 && box.top < bottom - 0.5)) { gap = Math.max(gap, box.top - edge); edge = Math.max(edge, box.bottom); }
        gap = Math.max(gap, bottom - edge);
        const numbers = rows.map(number).filter(value => value >= 0), visible = rows.findIndex((row, index) => boxes[index].bottom > top + 0.5);
        const large = rows.findIndex(row => row.querySelector('pre')?.textContent.length === 1 << 20);
        return {drawn: rows.length, gap: Math.floor(gap), numbers: numbers.length, first: numbers[0] ?? -1, last: numbers.at(-1) ?? -1,
          contiguous: numbers.every((value, index) => !index || value === numbers[index - 1] + 1),
          visible: visible < 0 ? -2 : number(rows[visible]), firstDrawn: rows[0]?.textContent.slice(0, 40) ?? '',
          large: large >= 0, largeHeight: large < 0 ? 0 : Math.round(boxes[large].height), largeEnd: large < 0 ? 0 : Math.floor(Math.abs(boxes[large].bottom - bottom)),
          offset: Math.round(scroll.scrollTop), end: Math.round(scroll.scrollHeight - scroll.clientHeight),
          count: document.querySelector('#native-console-output-count').textContent};
      })()
      """
    let frames = "new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))"
    // Records each scroll, scrollend, key and layout write on the transcript,
    // and each frame whose geometry changed, so a failed wait shows how the
    // transcript got where it is. Scrolls are seen before the transcript's
    // own listener can answer them. A step is a scroll the layout did not write;
    // the app's WebKit fires scrollend after each one, so scrollend does not
    // say a scroll is over. keys() says, for each key, how many steps came
    // since the key before it, whether the transcript handled it, and how many
    // writes followed it. paging() describes the last PageDown as WebKit's
    // smooth scroll, which moves 1000 px a second for at most 200 ms by the
    // clock: its steps, how far they went and so how long it ran, the frames
    // that began 10 ms or more into it and before its end, the layout's
    // writes while it ran, and when the next key went down and how far the
    // scroll had gone by then, with the keys, steps, writes and frame times
    // it is read from. A write that stops it part way also ends its steps
    // early, so writes count until the frame after its last step where that
    // is later; the layout settles a scroll no sooner than two frames after
    // the one with its last step. relay() posts rebTranscriptStep on the
    // first step after the next PageDown. still(ms) resolves once the
    // transcript has not scrolled for that long.
    let recorder = """
      (() => {
        const scroll = document.querySelector('#native-console-scroll'), output = document.querySelector('#native-console-output');
        const offset = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollTop'), log = [], keys = [], marks = [], stamps = [];
        const geometry = () => `top ${offset.get.call(scroll)} height ${scroll.scrollHeight} padding ${output.style.paddingTop} ${output.style.paddingBottom}`;
        let moved = performance.now(), last = '', repeats = 0, steps = 0, written = null, relay = false;
        const note = text => { log.push(`${performance.now().toFixed(1)} ${text}`); if (log.length > 500) log.splice(0, 100); last = ''; };
        const mark = (kind, value) => { marks.push([performance.now(), kind, value]); if (marks.length > 500) marks.splice(0, 100); };
        Object.defineProperty(scroll, 'scrollTop', {configurable: true, get() { return offset.get.call(this); },
          set(value) {
            note(`write ${value} over ${geometry()}`); offset.set.call(this, value); written = offset.get.call(this); mark('w', written);
            if (keys.length) ++keys[keys.length - 1].writes;
          }});
        document.addEventListener('scroll', event => {
          if (event.target !== scroll) return;
          moved = performance.now(); note(`scroll ${geometry()}`);
          if (offset.get.call(scroll) === written) { written = null; return; }
          ++steps; mark('s', offset.get.call(scroll));
          if (relay && keys.at(-1)?.key === 'PageDown') { relay = false; note('relay'); window.webkit.messageHandlers.rebTranscriptStep.postMessage(true); }
        }, true);
        document.addEventListener('scrollend', event => { if (event.target === scroll) note(`scrollend ${geometry()}`); }, true);
        document.addEventListener('keydown', event => {
          keys.push({key: event.key, steps, handled: false, writes: 0}); steps = 0;
          mark('k', {key: event.key, top: offset.get.call(scroll)});
          note(`keydown ${event.key}${event.metaKey ? ' with Command' : ''}`);
        }, true);
        document.addEventListener('keydown', event => { if (keys.length) keys[keys.length - 1].handled = event.defaultPrevented; });
        document.addEventListener('keyup', event => note(`keyup ${event.key}`), true);
        (function frame(time) {
          if (time) { stamps.push(time); if (stamps.length > 500) stamps.splice(0, 100); }
          const now = geometry();
          if (now !== last) { note(`frame ${now}`); last = now; repeats = 1; }
          else log[log.length - 1] = log[log.length - 1].replace(/ x\\d+$/, '') + ` x${++repeats}`;
          requestAnimationFrame(frame);
        })();
        window.__rebTranscript = {
          log: () => log.slice(-200).join('\\n'),
          keys: () => keys.slice(-8),
          paging: () => {
            const index = marks.findLastIndex(([, kind, value]) => kind === 'k' && value.key === 'PageDown');
            if (index < 0) return {};
            const [at, , {top: start}] = marks[index], next = marks.findIndex(([, kind], position) => position > index && kind === 'k');
            const during = marks.slice(index + 1, next < 0 ? marks.length : next), moves = during.filter(([, kind]) => kind === 's');
            const distance = (moves.at(-1)?.[2] ?? start) - start, duration = Math.min(200, distance);
            const last = moves.at(-1)?.[0] ?? at, until = Math.max(at + duration, stamps.find(time => time > last) ?? Infinity);
            const shown = ([time, kind, value]) => `${Math.round(time - at)}${kind}${kind === 'k' ? `${value.key}@${value.top}` : value}`;
            return {steps: moves.length, distance, duration, inside: stamps.filter(time => time >= at + 10 && time <= at + duration).length,
              writes: during.filter(([time, kind]) => kind === 'w' && time <= until).length,
              next: next < 0 ? null : {key: marks[next][2].key, after: Math.round(marks[next][0] - at), moved: marks[next][2].top - start},
              timeline: `${marks.slice(index, next < 0 ? marks.length : next + 1).map(shown).join(' ')}; frames ${stamps.filter(time => time > at - 50 && time < at + 400).map(time => Math.round(time - at)).join(' ')}`};
          },
          relay: () => { relay = true; return true; },
          still: ms => new Promise(done => (function frame(now) { if (now - moved >= ms) done(true); else requestAnimationFrame(frame); })(performance.now())),
        };
        return true;
      })()
      """
    // Where the lines of the 1 MiB message end, against its wrap width. The
    // message is one character repeated in a monospace font, so every line
    // but the last holds as many as fit, and the last holds the rest. Line
    // boxes alone miss the fault, since WebKit reports them from the same
    // drifting widths, so the line count and the last line's width are
    // checked too. WebKit counts content within 1/64 px of the width as fitting.
    let wrap = """
      (() => {
        const pre = [...document.querySelectorAll('#native-console-output pre')].find(node => node.textContent.length === 1 << 20);
        if (!pre) return {found: false};
        const style = getComputedStyle(pre), box = pre.getBoundingClientRect(), side = name => parseFloat(style[name]), round = value => Math.round(value * 10) / 10;
        const start = box.left + side('borderLeftWidth') + side('paddingLeft'), edge = box.right - side('borderRightWidth') - side('paddingRight');
        const height = box.height - side('borderTopWidth') - side('paddingTop') - side('paddingBottom') - side('borderBottomWidth');
        const sample = document.createElement('span');
        sample.style.cssText = 'position: absolute; visibility: hidden; white-space: pre';
        for (const name of ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontStretch', 'letterSpacing']) sample.style[name] = style[name];
        sample.textContent = pre.textContent.slice(0, 1000); document.body.append(sample);
        const advance = sample.getBoundingClientRect().width / 1000; sample.remove();
        const length = pre.textContent.length, fits = Math.floor((edge - start + 1 / 64) / advance), lines = Math.round(height / side('lineHeight'));
        const expected = Math.ceil(length / fits), remainder = length - (expected - 1) * fits;
        const range = document.createRange(); range.selectNodeContents(pre);
        const boxes = [...range.getClientRects()].filter(rect => rect.width > 0), top = boxes[boxes.length - 1].top;
        const last = boxes.filter(rect => Math.abs(rect.top - top) < 1), lastLeft = Math.min(...last.map(rect => rect.left)), lastRight = Math.max(...last.map(rect => rect.right));
        const widest = Math.max(...boxes.map(rect => rect.right));
        return {found: true, runs: pre.querySelectorAll('wbr').length + 1, start: round(start), edge: round(edge), advance, fits, lines, expected,
          lastLeft: round(lastLeft), lastRight: round(lastRight), lastWidth: round(lastRight - lastLeft), remainderWidth: round(remainder * advance), widest: round(widest),
          inside: lines === expected && Math.abs(lastLeft - start) <= 0.5 && Math.abs(lastRight - lastLeft - remainder * advance) <= 0.5 && lastRight <= edge + 0.5 && widest <= edge + 0.5};
      })()
      """
    // A wait that says where the transcript was, and how it got there, if it times out.
    func wait(_ ui: Harness, _ condition: String, timeout: TimeInterval = 15, _ message: String) async throws {
      do { try await ui.waitUntil(condition, timeout: timeout, message) }
      catch {
        let state = (try? await ui.json(window)) ?? [:]
        let events = (try? await ui.value("window.__rebTranscript?.log() ?? ''")) as? String ?? ""
        let keys = (try? await ui.value("JSON.stringify(window.__rebTranscript?.keys() ?? [])")) as? String ?? ""
        throw HarnessError("\(error) \(state)\nkeys \(keys)\n\(events)")
      }
    }
    for size in windowSizes {
      let ui = try await prepare(size)
      _ = try await ui.script(
        """
        const original = window.fetch.bind(window);
        const reply = value => new Response(JSON.stringify(value), {status: 200, headers: {'Content-Type': 'application/json'}});
        const total = 12000, page = 1000;
        let session = null, sent = 0, large = false;
        const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
        const listing = () => ({...state(), document_source: 'live_capture', live_available: true, binding_id: '5', truncated: false,
          selected_target_id: session ? '31' : null, document_start_supported: false, message: 'live capture',
          targets: [{id: '31', origin: 'https://authorized.test', label: 'top #31', url: 'https://authorized.test/', main_frame: true}]});
        window.fetch = async (input, init) => {
          const path = typeof input === 'string' ? input : input.url;
          if (path === '/api/native-console') return reply(listing());
          if (path.startsWith('/api/native-console/document-start')) return reply({contract_version: 4, available: true,
            state: session ? 'ready' : 'idle', session_id: session, document_start: {status: 'unavailable', permitted: false, scripts: [],
              message: 'This live capture does not permit document-start scripts'},
            limits: {record_bytes: 4294967295, page_bytes: 8388608, retained_bytes: 67108864}});
          if (path !== '/api/native-console/actions') return original(input, init);
          const action = JSON.parse(init.body);
          if (action.action === 'connect_live') { session = '77'; return reply(listing()); }
          if (action.action === 'stop') { session = null; return reply(state()); }
          if (action.command?.operation !== 'poll') return reply({...state(), request_id: '1', runtime: {status: 'ok', text: 'Complete'}});
          // A page of a thousand messages at a time, every 97th two lines
          // tall, then the 1 MiB message alone, as the bridge pages a backlog.
          const messages = [], time = Date.now();
          if (sent < total) for (const end = sent + page; sent < end; ++sent) messages.push({level: sent % 7 ? 'info' : 'warning',
            text: sent % 97 ? `rendered message ${sent}` : `rendered message ${sent}\\nsecond line`, time});
          else if (!large) { large = true; messages.push({level: 'info', text: 'x'.repeat(1 << 20), time}); }
          return reply({...state(), request_id: '1', runtime: {status: 'ok', messages, dropped: 0, more: sent < total || !large}});
        };
        return true;
        """)
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("!document.querySelector('#native-console-mode').disabled", "\(size.name): the Console did not finish its availability check")
      _ = try await ui.value(
        """
        (() => { const mode = document.querySelector('#native-console-mode'); mode.value = 'live_capture'; mode.dispatchEvent(new Event('change')); return true; })()
        """)
      try await ui.waitUntil("document.querySelectorAll('#native-console-target option[value=\"31\"]').length === 1",
        "\(size.name): the live capture document was not listed")
      _ = try await ui.value(
        """
        (() => { const target = document.querySelector('#native-console-target'); target.value = '31'; target.dispatchEvent(new Event('change'));
          const consent = document.querySelector('#native-console-live-consent'); consent.checked = true; consent.dispatchEvent(new Event('change'));
          document.querySelector('#native-console-start').click(); return true; })()
        """)
      try await wait(ui, "(() => { const state = \(window); return state.large && state.largeEnd === 0; })()", timeout: 60,
        "\(size.name): the transcript did not follow to the end of twelve thousand messages and the 1 MiB one")
      _ = try await ui.value(frames)

      // At the end the 1 MiB message is drawn whole, below the last small rows.
      let end = try await ui.json(window)
      let entries = Int((end["count"] as? String ?? "").split(separator: " ").first ?? "") ?? 0
      XCTAssertGreaterThan(entries, 12000, "\(size.name): every message is an entry: \(end)")
      XCTAssertEqual(end["large"] as? Bool, true, "\(size.name): the 1 MiB message is drawn whole: \(end)")
      XCTAssertGreaterThan(end["largeHeight"] as? Int ?? 0, 100_000, "\(size.name): the 1 MiB message wraps in full: \(end)")
      XCTAssertLessThan(end["drawn"] as? Int ?? .max, 250, "\(size.name): only rows near the viewport are drawn: \(end)")
      XCTAssertEqual(end["offset"] as? Int, end["end"] as? Int, "\(size.name): the transcript follows its end: \(end)")
      XCTAssertEqual(end["gap"] as? Double, 0, "\(size.name): drawn rows cover the viewport at the end: \(end)")
      let wrapped = try await ui.json(wrap)
      XCTAssertEqual(wrapped["inside"] as? Bool, true, "\(size.name): every line of the 1 MiB message stays inside its wrap width: \(wrapped)")
      try await ui.screenshot("console-transcript-end-\(size.name)")

      // A quarter of the way down is the middle of the small rows, which are
      // estimated until drawn. Each scroll step there draws only what it
      // reaches and leaves no gap.
      _ = try await ui.value("(() => { const scroll = document.querySelector('#native-console-scroll'); scroll.scrollTop = scroll.scrollHeight / 4; return true; })()")
      _ = try await ui.value(frames)
      let middle = try await ui.json(window)
      let visible = middle["visible"] as? Int ?? -1
      XCTAssertTrue((1000...11000).contains(visible), "\(size.name): a quarter of the way down reaches the middle rows: \(middle)")
      let steps = try await ui.json(
        """
        (async () => {
          const scroll = document.querySelector('#native-console-scroll');
          let gap = 0, drawn = 0, contiguous = true, moved = 0;
          const start = (\(window)).visible;
          for (let step = 0; step < 40; ++step) {
            scroll.scrollTop += step < 20 ? 137 : -211;
            await \(frames);
            const state = \(window);
            gap = Math.max(gap, state.gap); drawn = Math.max(drawn, state.drawn); contiguous &&= state.contiguous; moved = state.visible - start;
          }
          return {gap, drawn, contiguous, moved};
        })()
        """)
      XCTAssertEqual(steps["gap"] as? Double, 0, "\(size.name): every scroll step leaves the viewport covered: \(steps)")
      XCTAssertLessThan(steps["drawn"] as? Int ?? .max, 250, "\(size.name): scrolling draws only rows near the viewport: \(steps)")
      XCTAssertEqual(steps["contiguous"] as? Bool, true, "\(size.name): the drawn rows are consecutive messages: \(steps)")
      XCTAssertLessThan(steps["moved"] as? Int ?? 0, 0, "\(size.name): scrolling up moved back past where it started: \(steps)")
      try await assertLayout(ui, "#native-console-panel", "\(size.name) Console transcript middle")
      try await ui.screenshot("console-transcript-middle-\(size.name)")

      // The keyboard scrolls the focused transcript. PageDown is WebKit's own
      // smooth scroll, which a frame shows where the clock says, so each frame
      // drawn while it runs is a step and a frame longer than the whole scroll
      // sees it only arrive. A lone one takes a step in each of at least three
      // frames, or in each frame that began while it ran where fewer did, and
      // the layout never writes the offset while it runs, since a write stops
      // it part way.
      _ = try await ui.value(recorder)
      _ = try await ui.value("(() => { document.querySelector('#native-console-scroll').focus({focusVisible: true}); return true; })()")
      let before = try await ui.json(window)
      try await ui.key(121, "\u{F72D}", modifiers: [.function])
      try await wait(ui, "(\(window)).visible > \(before["visible"] as? Int ?? 0)", "\(size.name): PageDown did not scroll the transcript")
      _ = try await ui.value("window.__rebTranscript.still(300)")
      let paged = try await ui.json(window)
      let lone = try await ui.json("window.__rebTranscript.paging()")
      let pressed = try await ui.json("window.__rebTranscript.keys().at(-1)")
      print("RENDERED_UI_PAGEDOWN \(size.name) lone \(lone)")
      XCTAssertEqual(paged["gap"] as? Double, 0, "\(size.name): PageDown leaves the viewport covered: \(paged)")
      XCTAssertEqual(pressed["handled"] as? Bool, false, "\(size.name): PageDown is WebKit's own scroll: \(pressed)")
      XCTAssertEqual(lone["writes"] as? Int, 0, "\(size.name): the layout wrote the offset while PageDown moved: \(lone)")
      let inside = lone["inside"] as? Int ?? 0
      XCTAssertGreaterThanOrEqual(lone["steps"] as? Int ?? 0, min(3, max(1, inside)),
        "\(size.name): a lone PageDown takes a step in each frame drawn while it moves, at least three where \(inside) were: \(lone)")

      // Home pressed while a second PageDown still moves lands on the start,
      // in one write by the transcript, and stays there. The page reports
      // PageDown's first step and the test presses Home from that report, with
      // no script call between them. A try counts when Home went down after
      // that step and before PageDown had gone as far as a lone one; one that
      // did not is made again, up to five times. None counting fails, unless
      // every Home went down after a lone PageDown's time was over, as on a
      // runner whose frames are longer than the whole scroll.
      let relay = PageSignal { [weak ui] in try? ui?.press(115, "\u{F729}", modifiers: [.function]) }
      let pages = ui.webView.configuration.userContentController
      pages.add(relay, contentWorld: .page, name: "rebTranscriptStep")
      defer { pages.removeScriptMessageHandler(forName: "rebTranscriptStep", contentWorld: .page) }
      let distance = lone["distance"] as? Int ?? 0, duration = lone["duration"] as? Int ?? 0
      var home: [String: Any] = [:], overlapped = false, late = true, tries: [String] = []
      for attempt in 0..<5 {
        _ = try await ui.value("window.__rebTranscript.relay()")
        try await ui.key(121, "\u{F72D}", modifiers: [.function], settling: false)
        try await wait(ui, "window.__rebTranscript.keys().at(-1)?.key === 'Home'", "\(size.name): Home was not pressed on PageDown's first step")
        try await wait(ui, "(\(window)).offset === 0", "\(size.name): Home pressed while PageDown moved did not reach the start of the transcript")
        home = try await ui.json("window.__rebTranscript.keys().at(-1)")
        let paging = try await ui.json("window.__rebTranscript.paging()"), next = paging["next"] as? [String: Any] ?? [:]
        tries.append("\(home) \(paging)")
        overlapped = (home["steps"] as? Int ?? 0) >= 1 && (next["moved"] as? Int ?? .max) < distance
        late = late && (next["after"] as? Int ?? 0) >= duration
        if overlapped || attempt == 4 { break }
        _ = try await ui.value("(() => { document.querySelector('#native-console-scroll').scrollTop = \(paged["offset"] as? Int ?? 0); return true; })()")
        _ = try await ui.value("window.__rebTranscript.still(300)")
      }
      if !overlapped && late {
        print("RENDERED_UI_PAGEDOWN \(size.name) no Home went down while PageDown moved; each came after its \(duration) ms: \(tries)")
      } else if !overlapped {
        XCTFail("\(size.name): in none of 5 tries did Home go down while PageDown still moved (after its first step and short of \(distance) px): \(tries)")
      }
      XCTAssertEqual(home["handled"] as? Bool, true, "\(size.name): the transcript went to its start itself: \(home)")
      _ = try await ui.value("window.__rebTranscript.still(300)")
      let start = try await ui.json(window)
      XCTAssertEqual(start["offset"] as? Int, 0, "\(size.name): Home stays at the start once PageDown's steps were due: \(start)")
      XCTAssertEqual(start["first"] as? Int, 0, "\(size.name): the first message is drawn at the start: \(start)")
      XCTAssertEqual(start["firstDrawn"] as? String, "Context selected: top #31 · https://auth", "\(size.name): the first entry is kept: \(start)")
      XCTAssertEqual(start["gap"] as? Double, 0, "\(size.name): drawn rows cover the viewport at the start: \(start)")
      try await ui.screenshot("console-transcript-start-\(size.name)")

      // End, Command-Up and Command-Down reach their edges the same way.
      let atEnd = "(() => { const state = \(window); return state.large && state.largeEnd === 0; })()"
      try await ui.key(119, "\u{F72B}", modifiers: [.function])
      try await wait(ui, atEnd, "\(size.name): End did not return to the 1 MiB message")
      try await ui.key(126, "\u{F700}", modifiers: [.command, .function, .numericPad])
      try await wait(ui, "(\(window)).offset === 0", "\(size.name): Command-Up did not reach the start of the transcript")
      try await ui.key(125, "\u{F701}", modifiers: [.command, .function, .numericPad])
      try await wait(ui, atEnd, "\(size.name): Command-Down did not return to the 1 MiB message")
      let edges = try await ui.value("window.__rebTranscript.keys().slice(-3).map(key => `${key.key} ${key.handled}`).join(', ')") as? String ?? ""
      let keys = try await ui.value("JSON.stringify(window.__rebTranscript.keys())") as? String ?? ""
      XCTAssertEqual(edges, "End true, ArrowUp true, ArrowDown true", "\(size.name): the transcript went to each edge itself: \(keys)")

      // Search runs over every entry, drawn or not, and Escape restores them.
      try await ui.click("#native-console-search")
      _ = try await ui.value(
        """
        (() => { const filter = document.querySelector('#native-console-filter'); filter.value = 'rendered message 4242'; filter.dispatchEvent(new Event('input')); return true; })()
        """)
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === '1 / \(entries) entries'",
        "\(size.name): search did not find the one undrawn match")
      _ = try await ui.value(frames)
      let found = try await ui.json(window)
      XCTAssertEqual(found["numbers"] as? Int, 1, "\(size.name): search draws only its match: \(found)")
      XCTAssertEqual(found["first"] as? Int, 4242, "\(size.name): search drew the matching message: \(found)")
      try await assertLayout(ui, "#native-console-panel", "\(size.name) Console transcript search")
      try await ui.screenshot("console-transcript-search-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === '\(entries) entries'",
        "\(size.name): closing search did not restore every entry")
    }
  }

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
