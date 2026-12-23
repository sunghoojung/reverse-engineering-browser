import XCTest

extension OriginTraceRenderedUITests {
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
    // The tools are one row, so nothing of them wraps down over the cards the view opened clear of them.
    let tools = try await ui.json("""
      (() => { const tools = document.querySelector('#flow-graph-host .flow-graph-tools');
        return {height: tools.getBoundingClientRect().height, control: Math.max(...[...tools.children].map(child => child.getBoundingClientRect().height))}; })()
      """)
    XCTAssertLessThan(tools["height"] as? Double ?? 999, 1.5 * (tools["control"] as? Double ?? 0), "\(name): the Graph tools wrap: \(tools)")
    try await ui.screenshot("flow-graph-start-\(name)")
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
    // The key opens inside the pane from its first line with the keyboard on
    // it, End reaches its last line, and Escape closes it.
    let legend = "document.querySelector('#flow-graph-host .flow-graph-legend')"
    try await ui.click("#flow-graph-host .flow-graph-key-toggle")
    try await ui.settle()
    let key = try await ui.json("""
      (() => { const legend = \(legend), box = legend.getBoundingClientRect(), pane = document.querySelector('#flow-graph-host').getBoundingClientRect();
        const first = legend.querySelector('h4').getBoundingClientRect(), hit = document.elementFromPoint(first.left + 4, first.top + first.height / 2);
        return {inside: box.top >= pane.top - 0.5 && box.bottom <= pane.bottom + 0.5 && box.left >= pane.left - 0.5 && box.right <= pane.right + 0.5,
          first: legend.contains(hit), focused: document.activeElement === legend, cut: legend.scrollWidth > legend.clientWidth + 0.5,
          box: [box.top, box.bottom], pane: [pane.top, pane.bottom]}; })()
      """)
    XCTAssertEqual(key["inside"] as? Bool, true, "\(name): the key leaves the Graph pane: \(key)")
    XCTAssertEqual(key["first"] as? Bool, true, "\(name): the key's first heading is covered: \(key)")
    XCTAssertEqual(key["focused"] as? Bool, true, "\(name): the key did not take the keyboard: \(key)")
    XCTAssertEqual(key["cut"] as? Bool, false, "\(name): the key is cut at its side: \(key)")
    try await ui.screenshot("flow-graph-key-\(name)")
    try await ui.key(119, "\u{F72B}", modifiers: [.function])
    try await ui.waitUntil("\(legend).scrollTop + \(legend).clientHeight >= \(legend).scrollHeight - 1", "\(name): End did not reach the key's last line")
    try await ui.key(53, "\u{1B}")
    try await ui.waitUntil("(() => { const toggle = document.querySelector('#flow-graph-host .flow-graph-key-toggle'); return toggle.getAttribute('aria-expanded') === 'false' && document.activeElement === toggle; })()", "\(name): Escape did not close the key and return to its button")
  }
}
