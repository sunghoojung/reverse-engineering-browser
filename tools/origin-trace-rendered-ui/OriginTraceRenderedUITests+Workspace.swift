import XCTest

// Phrases of controls that belonged to removed CDP features. Native evidence
// must not advertise them anywhere in the shipped UI.
let removedFeaturePhrases = [
  "WebSocket", "Breakpoint", "breakpoint", "Paused frame", "paused frame", "Call stack", "Live scripts",
  "Cookie import", "Import cookies", "Element screenshot", "Marker execution", "Run marker", "Local override",
  "Find in Memory", "Runtime hook", "Resume", "Step over", "Step into", "API catalog", "Passive security report", "Capture actions",
  "Include headers and bodies", "Use selected as baseline", "Clear baseline", "Field trace", "Live Debugger",
]

extension OriginTraceRenderedUITests {
  // An open dock dragged to its widest leaves the workspace the 540 px its
  // divider keeps (pane_layout.js); the tab filters then keep their own line,
  // clear of each other. Home on the divider forgets the drag.
  @MainActor
  func widestDock(_ ui: Harness, _ dock: String, divider: String, then checks: () async throws -> Void) async throws {
    try await ui.waitUntil("!document.querySelector('#pane-divider-\(divider)').hidden", "\(dock): the dock has no divider")
    try await dragWorkspaceDivider(ui, divider, toWorkspace: true, dock)
    try await ui.waitUntil("Math.abs(document.querySelector('.main').getBoundingClientRect().width - 540) < 1", "\(dock): the workspace did not take its narrowest width")
    try await assertTrafficScopeClear(ui, "\(dock) at its widest", inline: false)
    try await checks()
    _ = try await ui.value("(document.querySelector('#pane-divider-\(divider)').focus(), 1)")
    try await ui.key(115, "\u{F729}")
    try await ui.waitUntil("document.querySelector('.main').getBoundingClientRect().width > 550 && !('\(divider)' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}'))",
      "\(dock): Home on the divider did not bring the workspace back")
  }

  // Drags a workspace divider from its middle to past its limit: toward the
  // workspace, or toward the window edge past the Console or dock. Nothing
  // may cover the divider where the pointer takes it.
  @MainActor
  private func dragWorkspaceDivider(_ ui: Harness, _ divider: String, toWorkspace: Bool, _ context: String,
                                    file: StaticString = #filePath, line: UInt = #line) async throws {
    let points = try await ui.json("""
      (() => { const d = document.querySelector('#pane-divider-\(divider)'), r = d.getBoundingClientRect(), w = document.querySelector('#workspace').getBoundingClientRect();
        const x = r.left + r.width / 2, y = r.top + r.height / 2, horizontal = d.dataset.axis === 'x';
        const to = \(toWorkspace) ? (horizontal ? w.left + 20 : w.top + 20) : (horizontal ? innerWidth - 2 : innerHeight - 2);
        return {x, y, toX: horizontal ? to : x, toY: horizontal ? y : to, taken: !d.hidden && document.elementFromPoint(x, y) === d}; })()
      """)
    XCTAssertEqual(points["taken"] as? Bool, true, "\(context): the \(divider) divider takes the pointer: \(points)", file: file, line: line)
    try await ui.drag(from: NSPoint(x: points["x"] as? Double ?? 0, y: points["y"] as? Double ?? 0),
                      to: NSPoint(x: points["toX"] as? Double ?? 0, y: points["toY"] as? Double ?? 0))
  }

  // A workspace divider sits centered in the 6 px gap between the workspace
  // and `pane` and follows the pointer to both minimums. Tab reaches it with
  // visible focus; arrows move it 10 px, 50 px with Shift, and stop at the
  // minimum; Home restores the default split and forgets the change.
  @MainActor
  private func assertWorkspaceDivider(_ ui: Harness, _ divider: String, beside pane: String, minimums: (Double, Double), _ context: String,
                                      shot: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    let id = "#pane-divider-\(divider)"
    try await ui.waitUntil("!document.querySelector('\(id)').hidden", "\(context): the \(divider) divider is missing")
    let state = """
      (() => { const d = document.querySelector('\(id)'), r = d.getBoundingClientRect(), horizontal = d.dataset.axis === 'x';
        const a = document.querySelector('#workspace > .main').getBoundingClientRect(), b = document.querySelector('\(pane)').getBoundingClientRect();
        const middle = horizontal ? r.left + r.width / 2 : r.top + r.height / 2, edges = horizontal ? [a.right, b.left] : [a.bottom, b.top];
        return {shown: !d.hidden, now: Number(d.getAttribute('aria-valuenow')), min: Number(d.getAttribute('aria-valuemin')), max: Number(d.getAttribute('aria-valuemax')),
          workspace: horizontal ? a.width : a.height, pane: horizontal ? b.width : b.height, gap: edges[1] - edges[0], offset: middle - (edges[0] + edges[1]) / 2,
          saved: '\(divider)' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}')}; })()
      """
    func number(_ values: [String: Any], _ key: String) -> Double { values[key] as? Double ?? .nan }
    let start = try await ui.json(state)
    print("RENDERED_UI_WORKSPACE_DIVIDER \(context) \(start)")
    XCTAssertEqual(number(start, "gap"), 6, accuracy: 0.5, "\(context): the panels keep their gap: \(start)", file: file, line: line)
    XCTAssertEqual(number(start, "offset"), 0, accuracy: 0.5, "\(context): the divider is centered in the gap: \(start)", file: file, line: line)
    XCTAssertEqual(number(start, "min"), minimums.0, "\(context): the workspace keeps its minimum: \(start)", file: file, line: line)

    try await dragWorkspaceDivider(ui, divider, toWorkspace: true, context, file: file, line: line)
    let narrowest = try await ui.json(state)
    XCTAssertEqual(number(narrowest, "workspace"), minimums.0, accuracy: 1, "\(context): a drag stops at the workspace minimum: \(narrowest)", file: file, line: line)
    XCTAssertEqual(number(narrowest, "now"), number(narrowest, "min"), accuracy: 1, "\(context): the divider reports the minimum: \(narrowest)", file: file, line: line)
    try await ui.screenshot("\(shot)-workspace-minimum")
    try await dragWorkspaceDivider(ui, divider, toWorkspace: false, context, file: file, line: line)
    let widest = try await ui.json(state)
    XCTAssertEqual(number(widest, "pane"), minimums.1, accuracy: 1, "\(context): a drag stops at the \(pane) minimum: \(widest)", file: file, line: line)
    XCTAssertEqual(number(widest, "now"), number(widest, "max"), accuracy: 1, "\(context): the divider reports its maximum: \(widest)", file: file, line: line)

    // Tab from the control before the divider reaches it, as a keyboard
    // user does; the drag above focused it with the pointer.
    let previous = try await ui.value("""
      (() => { const d = document.querySelector('\(id)');
        const stops = [...document.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex]')].filter(element =>
          element.tabIndex >= 0 && !element.disabled && element.getClientRects().length && getComputedStyle(element).visibility === 'visible' && !element.closest('[inert]'));
        const before = stops[stops.indexOf(d) - 1]; before?.focus({preventScroll: true}); return before ? __rebUiProbe.describe(before) : 'none'; })()
      """) as? String ?? "none"
    try await ui.tab()
    let focus = try await ui.json("__rebUiProbe.focusState()")
    XCTAssertEqual(focus["id"] as? String, "pane-divider-\(divider)", "\(context): Tab from \(previous) reaches the divider: \(focus)", file: file, line: line)
    XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(context): the divider matches :focus-visible: \(focus)", file: file, line: line)
    XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(context): the divider shows a focus indicator: \(focus)", file: file, line: line)
    // Up or Left moves the divider toward the workspace, never past its
    // minimum: a short range has no room for a whole step.
    let arrow: (UInt16, String) = divider == "native-console" ? (126, "\u{F700}") : (123, "\u{F702}")
    try await ui.key(arrow.0, arrow.1, modifiers: [.function, .numericPad])
    let step = try await ui.json(state)
    XCTAssertEqual(number(step, "now"), max(number(step, "min"), number(widest, "now") - 10), accuracy: 1,
      "\(context): an arrow moves the divider 10 px: \(step)", file: file, line: line)
    try await ui.key(arrow.0, arrow.1, modifiers: [.shift, .function, .numericPad])
    let shifted = try await ui.json(state)
    XCTAssertEqual(number(shifted, "now"), max(number(shifted, "min"), number(step, "now") - 50), accuracy: 1,
      "\(context): Shift moves the divider 50 px: \(shifted)", file: file, line: line)
    try await ui.screenshot("\(shot)-focus")
    let remaining = max(0, Int(((number(shifted, "now") - number(shifted, "min")) / 50).rounded(.up))) + 1
    for _ in 0..<min(remaining, 40) { try await ui.key(arrow.0, arrow.1, modifiers: [.shift, .function, .numericPad]) }
    let floor = try await ui.json(state)
    XCTAssertEqual(number(floor, "workspace"), minimums.0, accuracy: 1, "\(context): the keyboard stops at the workspace minimum: \(floor)", file: file, line: line)
    try await ui.key(115, "\u{F729}")
    let reset = try await ui.json(state)
    XCTAssertEqual(number(reset, "now"), number(start, "now"), accuracy: 1, "\(context): Home restores the default split: \(reset)", file: file, line: line)
    XCTAssertEqual(reset["saved"] as? Bool, false, "\(context): Home forgets the saved split: \(reset)", file: file, line: line)
  }

  @MainActor
  func test3InvestigationNavigation() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await show(ui, "sources")
      try await ui.waitUntil("!document.querySelector('#investigation-navigation').hidden && !document.querySelector('#investigation-back').disabled", "investigation history did not record the request")
      try await assertLayout(ui, "#investigation-navigation", "\(size.name) investigation navigation")
      try await ui.screenshot("investigation-back-available-\(size.name)")
      // Alt+Left is the documented keyboard route back to the previous stop.
      try await ui.key(123, "\u{F702}", modifiers: [.option, .function, .numericPad])
      try await ui.waitUntil("!document.querySelector('#screen-traffic').hidden", "Alt+Left did not return to Traffic")
      let selected = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"], #screen-traffic .request-row.selected')?.innerText ?? ''") as? String ?? ""
      XCTAssertTrue(selected.contains("item-3.scroll.test"), "\(size.name): Back restores the selected request: \(selected)")
      try await ui.screenshot("investigation-returned-\(size.name)")
      try await ui.click("#investigation-forward")
      try await ui.waitUntil("!document.querySelector('#screen-sources').hidden", "Forward did not reopen Sources")
    }
  }

  // A workspace opened by its shortcut starts on what it is used through, Tab
  // goes from the list into the open request, the arrows walk a menu, and Escape
  // closes what is open around the workspace after the keyboard has left it.
  // tools/check-workspace-keyboard.mjs has every case in a DOM model; this is
  // WebKit's own focus, its ring and its Tab.
  @MainActor
  func test48WorkspaceKeyboard() async throws {
    let shortcuts: [(key: String, code: UInt16, screen: String, control: String)] = [
      ("3", 20, "vm", "#vm-list .vm-row"), ("6", 22, "backend", ".backend-map-tabs [role=\"tab\"]"),
      ("8", 28, "analyst", "#analyst-tree .analyst-tree-row, #analyst-new-script"), ("9", 25, "tools", "#decoder-input"),
    ]
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "vm")
      try await ui.waitUntil("document.querySelector('#vm-list .vm-row') !== null", timeout: 60, "\(size.name): the VM findings did not load")
      try await show(ui, "traffic")
      for (key, code, screen, control) in shortcuts {
        try await ui.key(code, key, modifiers: [.command])
        try await ui.waitUntil("!document.querySelector('#screen-\(screen)').hidden && document.activeElement?.matches(\(String(reflecting: control)))",
          "\(size.name): ⌘\(key) did not put the keyboard on \(control)")
        let focused = try await ui.json("__rebUiProbe.focusState()")
        XCTAssertEqual(focused["focusVisible"] as? Bool, true, "\(size.name) \(screen): \(focused)")
        XCTAssertEqual(focused["inViewport"] as? Bool, true, "\(size.name) \(screen): \(focused)")
        try await ui.screenshot("keyboard-shortcut-\(screen)-\(size.name)")
      }

      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(size.name): the request did not open")
      _ = try await ui.value("(document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]').focus(), true)")
      try await ui.tab()
      try await ui.waitUntil("document.activeElement?.matches('.inspector-tab[aria-selected=\"true\"]')", "\(size.name): Tab did not enter the open request")
      try await ui.screenshot("keyboard-tab-into-request-\(size.name)")

      try await show(ui, "backend")
      for (name, opener, pane, inside) in [("Console", "#native-console-toggle", "#native-console-panel", "#native-console-close"),
                                           ("Cross-references", "#xrefs-toggle", "#xrefs-dock", "#xrefs-close")] {
        try await ui.click(opener)
        try await ui.waitUntil("!document.querySelector('\(pane)').hidden", "\(size.name): \(name) did not open")
        _ = try await ui.value("(document.querySelector('\(inside)').focus(), document.querySelector('#backend-tab-stack').focus(), true)")
        try await ui.key(53, "\u{1B}")
        try await ui.waitUntil("document.querySelector('\(pane)').hidden && document.activeElement?.id === 'backend-tab-stack'",
          "\(size.name): Escape from outside did not close \(name) and leave the keyboard where it was")
      }
      try await ui.click("#investigation-navigation summary")
      try await ui.waitUntil("document.querySelector('#investigation-navigation details').open", "\(size.name): History did not open")
      try await ui.screenshot("keyboard-history-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("!document.querySelector('#investigation-navigation details').open", "\(size.name): Escape did not close History")

      try await show(ui, "vm")
      _ = try await ui.value("(document.querySelector('.vm-menu summary').focus(), true)")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("document.querySelector('.vm-menu').open && document.activeElement === document.querySelector('.vm-menu button:not(:disabled)')",
        "\(size.name): Down did not open the menu and enter it")
      try await ui.screenshot("keyboard-vm-menu-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("!document.querySelector('.vm-menu').open && document.activeElement?.matches('.vm-menu summary')", "\(size.name): Escape did not close the menu")
    }
  }

  // The dock follows the selection, lists recorded links only and is keyboard
  // reachable. Long values stay inert text and truncate with an ellipsis.
  @MainActor
  func test24CrossReferencesDock() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "adjacent.trace.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.key(7, "x")
      try await ui.waitUntil("document.querySelector('#xrefs-counts').textContent.includes(' in')", "cross-references did not load")
      let loaded = try await ui.json("""
        ({counts: document.querySelector('#xrefs-counts').textContent, active: document.activeElement.id,
          open: document.querySelector('#workspace').dataset.xrefsOpen ?? '',
          rows: [...document.querySelectorAll('#xrefs-rows .xrefs-row')].map(row => row.innerText),
          selected: document.querySelector('#xrefs-rows .xrefs-row[aria-selected="true"]')?.innerText ?? ''})
        """)
      XCTAssertEqual(loaded["open"] as? String, "true", "\(size.name): X opens the dock")
      XCTAssertEqual(loaded["active"] as? String, "xrefs-rows", "\(size.name): X moves focus to the list")
      XCTAssertEqual(loaded["counts"] as? String, "1 in · 2 out", "\(size.name): the request's recorded links: \(loaded)")
      let firstRows = loaded["rows"] as? [String] ?? []
      XCTAssertTrue(firstRows.first?.contains("initiator") == true, "\(size.name): the renderer initiator is listed: \(firstRows)")
      try await assertLayout(ui, "#xrefs-dock", "\(size.name) dock")
      // The toggle lives in the title bar so the sidebar rail fits the minimum window.
      try await assertLayout(ui, ".titlebar", "\(size.name) title bar")
      try await assertLayout(ui, ".sidebar", "\(size.name) sidebar beside the dock")
      try await assertInert(ui, "\(size.name) dock")
      try await ui.screenshot("xrefs-dock-\(size.name)")

      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("document.querySelector('#xrefs-rows .xrefs-row[aria-selected=\"true\"]')?.innerText.includes('lifecycle')", "ArrowDown did not reach the next row")
      let identity = try await ui.value("document.querySelector('#xrefs-detail code').textContent") as? String ?? ""
      XCTAssertTrue(identity.contains("session") && identity.contains("seq"), "\(size.name): correlation identifiers stay reachable: \(identity)")

      try await ui.key(44, "/")
      try await ui.waitUntil("document.activeElement.id === 'xrefs-filter'", "/ did not focus the filter")
      try await ui.screenshot("xrefs-filter-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.activeElement.id === 'xrefs-rows'", "Escape did not return to the list")

      try await ui.click("#theme-toggle")
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "light theme did not apply")
      try await assertLayout(ui, "#xrefs-dock", "\(size.name) dock light")
      try await ui.screenshot("xrefs-dock-light-\(size.name)")
      try await ui.click("#theme-toggle")

      try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
      try await ui.waitUntil("document.querySelector('#xrefs-target').textContent.includes('scroll.test')", "the dock did not follow the selection")
      // The list beside the dock keeps its tab filters clear, also with the
      // dock at its widest, where its divider keeps the workspace 540 px. The
      // narrow window lays the dock over the list, so only the normal one
      // checks the list's controls for anything covering them.
      try await assertTrafficScopeClear(ui, "\(size.name) cross-references dock", layout: size.name == "normal")
      if size.name == "normal" {
        try await widestDock(ui, "cross-references dock", divider: "xrefs") { try await ui.screenshot("traffic-xrefs-dock-widest") }
      }

      try await ui.click("#xrefs-close")
      try await ui.waitUntil("document.querySelector('#xrefs-dock').hidden && !document.querySelector('#workspace').dataset.xrefsOpen", "the dock did not close")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) traffic after dock")
    }
  }

  // The Console, Cross-references and Agent dividers sit in the gap between
  // the workspace panels (#585). Each moves its pane by pointer and keyboard
  // and stops at the minimums, where every screen still lays out. A dock's
  // divider runs beside the open Console and moves it too. The smallest
  // window leaves the Console no room to move; a narrow window lays a dock
  // over the workspace edge, with no divider, above the Console's. Wider than
  // 1520 px, Traffic beside a dock at its widest stacks its inspector.
  @MainActor
  func test47WorkspaceDividers() async throws {
    // Analyst is judged with a saved file, as a researcher reaches it (#601).
    let seed = try Harness()
    try await seed.waitForInitialLoad()
    let savedFile = try await saveAnalystFile(seed)
    for size in windowSizes + [("wide", 1600, 900)] {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("!document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not open")
      try await assertTrafficListInOrder(ui, "\(size.name) beside the default Console", compact: size.name == "narrow")
      if size.name == "narrow" {
        // The default Console leaves the workspace its minimum already.
        try await ui.waitUntil("Math.abs(document.querySelector('#workspace > .main').getBoundingClientRect().height - 246) < 1 && document.querySelector('#pane-divider-native-console').hidden",
          "narrow: the Console's split has no room and no divider")
        try await assertScreensLayOut(ui, consoleScreens, "narrow beside the default Console")
        try await ui.resize(width: size.width, height: 640)
        try await assertDividerFocusSurvivesShrink(ui, size)
      }
      try await assertWorkspaceDivider(ui, "native-console", beside: "#native-console-panel", minimums: (246, 240),
        "\(size.name) Console divider", shot: "workspace-divider-console-\(size.name)")
      try await dragWorkspaceDivider(ui, "native-console", toWorkspace: true, "\(size.name) Console at its tallest")
      try await ui.waitUntil("Math.abs(document.querySelector('#workspace > .main').getBoundingClientRect().height - 246) < 1", "\(size.name): the Console did not take its tallest height")
      try await assertScreensLayOut(ui, consoleScreens, "\(size.name) beside the tallest Console")
      _ = try await ui.value("(document.querySelector('#pane-divider-native-console').focus(), 1)")
      try await ui.key(115, "\u{F729}")
      if size.name == "narrow" {
        try await ui.click("#xrefs-toggle")
        try await ui.waitUntil("!document.querySelector('#xrefs-dock').hidden", "narrow: the dock did not open")
        let overlay = try await ui.json("""
          (() => { const bar = document.querySelector('#pane-divider-native-console').getBoundingClientRect(), dock = document.querySelector('#xrefs-dock').getBoundingClientRect();
            const hit = document.elementFromPoint((dock.left + dock.right) / 2, bar.top + bar.height / 2);
            return {divider: document.querySelector('#pane-divider-xrefs').hidden, covered: Boolean(hit?.closest('#xrefs-dock'))}; })()
          """)
        XCTAssertEqual(overlay["divider"] as? Bool, true, "narrow: a dock laid over the workspace has no divider: \(overlay)")
        XCTAssertEqual(overlay["covered"] as? Bool, true, "narrow: the dock covers the Console divider under it: \(overlay)")
        try await ui.screenshot("workspace-divider-overlay-narrow")
        try await ui.click("#xrefs-toggle")
      } else {
        for (toggle, dock, divider, minimum) in [("#xrefs-toggle", "#xrefs-dock", "xrefs", 260.0), ("#agent-toggle", "#agent-dock", "agent", 300.0)] {
          try await ui.click(toggle)
          try await ui.waitUntil("!document.querySelector('\(dock)').hidden", "\(size.name): \(dock) did not open")
          try await assertWorkspaceDivider(ui, divider, beside: dock, minimums: (540, minimum),
            "\(size.name) \(divider) divider", shot: "workspace-divider-\(divider)-\(size.name)")
          // The dock's divider runs beside the Console, and a drag moves the
          // Console's divider with the workspace edge.
          try await dragWorkspaceDivider(ui, divider, toWorkspace: true, "\(size.name) \(divider) beside the Console")
          let beside = try await ui.json("""
            (() => { const d = document.querySelector('#pane-divider-\(divider)').getBoundingClientRect(), dock = document.querySelector('\(dock)').getBoundingClientRect();
              const bar = document.querySelector('#pane-divider-native-console').getBoundingClientRect(), main = document.querySelector('#workspace > .main').getBoundingClientRect();
              return {dividerBottom: d.bottom, dockBottom: dock.bottom, consoleRight: bar.right, mainRight: main.right}; })()
            """)
          XCTAssertEqual(beside["dividerBottom"] as? Double ?? 0, beside["dockBottom"] as? Double ?? 1, accuracy: 1, "\(size.name): the \(divider) divider runs beside the Console: \(beside)")
          XCTAssertEqual(beside["consoleRight"] as? Double ?? 0, beside["mainRight"] as? Double ?? 1, accuracy: 1, "\(size.name): the Console divider follows the dock: \(beside)")
          // The dock at its widest leaves the workspace 540 px and the Console its
          // default height: VM beside both clipped its handler controls (#594).
          try await assertScreensLayOut(ui, dockScreens, "\(size.name) beside the widest \(divider) dock and the default Console")
          if divider == "xrefs" {
            try await ui.click("#native-console-toggle")
            try await ui.waitUntil("document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not close beside the dock")
            try await assertScreensLayOut(ui, dockScreens, "\(size.name) beside the widest dock")
            try await assertTrafficStackedBesideDock(ui, "\(size.name) beside the widest dock")
            try await ui.click("#native-console-toggle")
            try await ui.waitUntil("!document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not open again")
          }
          _ = try await ui.value("(document.querySelector('#pane-divider-\(divider)').focus(), 1)")
          try await ui.key(115, "\u{F729}")
          try await ui.click(toggle)
          try await ui.waitUntil("document.querySelector('\(dock)').hidden && document.querySelector('#pane-divider-\(divider)').hidden", "\(size.name): \(dock) did not close")
        }
      }
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("document.querySelector('#native-console-panel').hidden && document.querySelector('#pane-divider-native-console').hidden", "\(size.name): the Console did not close")
      let saved = try await ui.value("Object.keys(JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}')).filter(key => ['native-console', 'xrefs', 'agent'].includes(key)).join()") as? String ?? "?"
      XCTAssertEqual(saved, "", "\(size.name): no workspace split stays saved for later tests")
      if size.name != "narrow" { try await assertScreensBesideDefaultConsole(ui, size) }
    }
    if let savedFile { try await removeAnalystFile(seed, id: savedFile) }
  }

  // The VM header ends where its tabs end at every workspace width. WebKit kept
  // the height the header had at the last width on about half of these changes
  // while the screen's rows were `auto`, so the capture notice covered the
  // second line of tabs, or one line of tabs had an empty line under it.
  @MainActor
  func test47bVmHeaderFollowsItsTabs() async throws {
    for size in [("normal", 1180, 679), ("wide", 1600, 900)] as [(name: String, width: CGFloat, height: CGFloat)] {
      let ui = try await prepare(size)
      try await show(ui, "vm")
      try await ui.waitUntil("document.querySelectorAll('#vm-list .vm-row').length > 0", "\(size.name): VM findings did not load")
      let result = try await ui.script("""
        const frame = () => new Promise(done => { requestAnimationFrame(() => done()); setTimeout(done, 100); });
        const divider = document.querySelector('#pane-divider-xrefs'), toggle = document.querySelector('#xrefs-toggle');
        const press = (key, shiftKey = false) => divider.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey, bubbles: true, cancelable: true}));
        const wrong = [], lines = new Set();
        for (let turn = 0; turn < 12; turn += 1) {
          for (const change of [() => toggle.click(), () => { for (let step = 0; step < 12; step += 1) press('ArrowLeft', true); },
            () => press('Home'), () => toggle.click()]) {
            change(); await frame(); await frame();
            const head = document.querySelector('#screen-vm > .screen-head').getBoundingClientRect();
            const tabs = document.querySelector('#screen-vm .vm-workspace-switch').getBoundingClientRect();
            lines.add(Math.round(tabs.height));
            if (Math.abs(head.bottom - tabs.bottom) > 2) wrong.push(`${Math.round(head.width)} px wide: the header ends at ${head.bottom}, its tabs at ${tabs.bottom}`);
          }
        }
        return {wrong, lines: lines.size};
        """) as? [String: Any]
      XCTAssertEqual(result?["wrong"] as? [String], [], "\(size.name): the VM header has the height of its tabs")
      XCTAssertGreaterThan(result?["lines"] as? Int ?? 0, 1, "\(size.name): the tabs took one line and two")
    }
  }

  // The CI normal window is 1180x679, shorter than the app's default, and the
  // Console opens at its default height there (#594). Every screen keeps its
  // controls reachable, by scrolling where it is short. Evidence opens from a
  // selected request, so it and the screens that follow the selection are
  // judged after one is chosen. The narrow window cannot choose a request in
  // the 246 px the default Console leaves the workspace, so it is left out.
  @MainActor
  private func assertScreensBesideDefaultConsole(_ ui: Harness, _ size: (name: String, width: CGFloat, height: CGFloat),
                                                 file: StaticString = #filePath, line: UInt = #line) async throws {
    for height in size.name == "normal" ? [679, size.height] : [size.height] {
      let context = "\(size.name) \(Int(size.width))x\(Int(height))"
      try await ui.resize(width: size.width, height: height)
      try await show(ui, "traffic")
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("!document.querySelector('#native-console-panel').hidden", "\(context): the Console did not open")
      // An open request beside the list narrows it, so its filters and footer
      // wrap and the same height is too short for the overview.
      try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(context): request detail did not open beside the Console")
      try await assertTrafficListInOrder(ui, "\(context) beside the default Console and an open request", compact: true)
      try await assertScreensLayOut(ui, consoleScreens, "\(context) beside the default Console", file: file, line: line)
      try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(context): request detail did not open")
      _ = try await ui.value("(showScreen('evidence'), 1)")
      try await ui.waitUntil("!document.querySelector('#screen-evidence').hidden && Boolean(document.querySelector('#evidence-previous'))", "\(context): Evidence did not open")
      try await assertScreenLaysOut(ui, "evidence", "\(context) beside the default Console", file: file, line: line)
      try await ui.screenshot("workspace-console-evidence-\(context)")
      try await assertScreensLayOut(ui, ["vm", "backtrace"], "\(context) beside the default Console with a request selected", file: file, line: line)
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("document.querySelector('#native-console-panel').hidden", "\(context): the Console did not close")
    }
    try await ui.resize(width: size.width, height: size.height)
  }

  // The Console divider hides when the window leaves its split no range
  // (760x560 under the default Console). Keyboard focus on it must go to a
  // control that is still shown, so the next Tab continues from there instead
  // of from the top of the document (#603).
  @MainActor
  private func assertDividerFocusSurvivesShrink(_ ui: Harness, _ size: (name: String, width: CGFloat, height: CGFloat),
                                                file: StaticString = #filePath, line: UInt = #line) async throws {
    let id = "#pane-divider-native-console"
    try await ui.waitUntil("!document.querySelector('\(id)').hidden", "\(size.name): the Console divider is missing at 640 px tall")
    _ = try await ui.value("""
      (() => { const d = document.querySelector('\(id)');
        const stops = [...document.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex]')].filter(element =>
          element.tabIndex >= 0 && !element.disabled && element.getClientRects().length && getComputedStyle(element).visibility === 'visible' && !element.closest('[inert]'));
        stops[stops.indexOf(d) - 1]?.focus({preventScroll: true}); return 1; })()
      """)
    try await ui.tab()
    let focused = try await ui.json("__rebUiProbe.focusState()")
    XCTAssertEqual(focused["id"] as? String, "pane-divider-native-console", "\(size.name): Tab reaches the Console divider: \(focused)", file: file, line: line)
    try await ui.resize(width: size.width, height: size.height)
    try await ui.waitUntil("document.querySelector('\(id)').hidden", "\(size.name): the Console divider did not retire at \(Int(size.height)) px tall")
    let inConsole = "({...__rebUiProbe.focusState(), inConsole: Boolean(document.activeElement?.closest('#native-console-panel'))})"
    let kept = try await ui.json(inConsole)
    XCTAssertEqual(kept["inConsole"] as? Bool, true, "\(size.name): focus moves into the Console when its divider retires: \(kept)", file: file, line: line)
    XCTAssertEqual(kept["focusVisible"] as? Bool, true, "\(size.name): the new focus is visible: \(kept)", file: file, line: line)
    XCTAssertNotEqual(kept["indicator"] as? String, "none", "\(size.name): the new focus shows an indicator: \(kept)", file: file, line: line)
    try await ui.screenshot("workspace-divider-focus-kept-\(size.name)")
    try await ui.tab()
    let next = try await ui.json(inConsole)
    XCTAssertEqual(next["inConsole"] as? Bool, true, "\(size.name): the next Tab continues in the Console, not from the top of the page: \(next)", file: file, line: line)
    XCTAssertNotEqual(next["element"] as? String, kept["element"] as? String, "\(size.name): the next Tab moves on: \(next)", file: file, line: line)
    try await ui.resize(width: size.width, height: 640)
  }

  // Analyst with a saved file is the state a researcher reaches (#601).
  // Earlier tests may leave one behind; this one must not depend on that.
  // Returns the file's id when it saved one, to remove afterwards.
  @MainActor
  private func saveAnalystFile(_ ui: Harness) async throws -> Int? {
    let saved = try await ui.value("""
      (async () => {
        const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json());
        if (current.files.length > 0) return null;
        const body = {action: 'replace_local_analyst_workspace', expected_generation: current.generation, folders: current.folders,
          files: [{id: 1, folder_id: current.folders[0].id, name: '__layout-saved.js', kind: 'analyst-script', language: 'javascript', content: 'return 1;'}]};
        const response = await fetch('/api/local-analyst/actions', {method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)});
        return response.status === 200 ? 1 : null;
      })()
      """)
    return saved as? Int
  }

  @MainActor
  private func removeAnalystFile(_ ui: Harness, id: Int) async throws {
    _ = try await ui.value("""
      (async () => {
        const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json());
        const files = current.files.map(({content_bytes, created_at_ms, updated_at_ms, ...file}) => file).filter(file => file.id !== \(id));
        const body = {action: 'replace_local_analyst_workspace', expected_generation: current.generation, folders: current.folders, files};
        return (await fetch('/api/local-analyst/actions', {method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)})).status;
      })()
      """)
  }

  // Each screen lays out in the workspace as it stands, as assertLayout
  // judges it, then Traffic is shown again. The Flow graph's tools float over
  // its canvas by design (flow_graph.css), so meeting that canvas is no defect.
  @MainActor
  private func assertScreensLayOut(_ ui: Harness, _ screens: [String], _ context: String,
                                   file: StaticString = #filePath, line: UInt = #line) async throws {
    for screen in screens {
      try await show(ui, screen)
      try await assertScreenLaysOut(ui, screen, context, file: file, line: line)
    }
    try await show(ui, "traffic")
  }

  @MainActor
  private func assertScreenLaysOut(_ ui: Harness, _ screen: String, _ context: String,
                                   file: StaticString = #filePath, line: UInt = #line) async throws {
    try await ui.settle()
    let layout = try await ui.json("__rebUiProbe.layoutIssues('#workspace > .main')")
    let issues = (layout["issues"] as? [String] ?? ["probe failed"]).filter { issue in
      !(issue.contains("canvas \"Flow graph of every recorded stack\"") && (issue.hasPrefix("overlap: ") || issue.hasPrefix("covered: canvas ")))
    }
    XCTAssertGreaterThan(layout["inView"] as? Int ?? 0, 0, "\(context) \(screen): no visible controls", file: file, line: line)
    XCTAssertEqual(issues, [], "\(context) \(screen): layout defects in the workspace", file: file, line: line)
    let clipped = try await ui.value("__rebUiProbe.clippedText('#workspace > .main')") as? [String] ?? ["probe failed"]
    XCTAssertEqual(clipped, [], "\(context) \(screen): clipped text in the workspace", file: file, line: line)
  }

  // Beside a dock at its widest, Traffic stacks the inspector under the list
  // at any window width: side by side, the inspector would get no width. The
  // screen's container query leaves overlays fixed to the window where they are.
  @MainActor
  private func assertTrafficStackedBesideDock(_ ui: Harness, _ context: String) async throws {
    try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
    try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(context): request detail did not open")
    try await ui.settle()
    let split = try await ui.json("""
      (() => { const grid = document.querySelector('#screen-traffic .traffic-grid'), list = grid.querySelector('.request-pane').getBoundingClientRect();
        const detail = grid.querySelector('.detail-pane').getBoundingClientRect(), probe = document.createElement('div');
        probe.style.cssText = 'position: fixed; left: 0; top: 0; width: 1px; height: 1px'; grid.querySelector('.request-pane').append(probe);
        const fixed = probe.getBoundingClientRect(); probe.remove();
        return {stacked: detail.top >= list.bottom - 1, listWidth: list.width, detailWidth: detail.width, fixed: [fixed.left, fixed.top],
          rows: !document.querySelector('#pane-divider-traffic').hidden, columns: !document.querySelector('#pane-divider-traffic-columns').hidden}; })()
      """)
    print("RENDERED_UI_TRAFFIC_BESIDE_DOCK \(context) \(split)")
    XCTAssertEqual(split["stacked"] as? Bool, true, "\(context): the inspector sits under the list: \(split)")
    XCTAssertEqual(split["detailWidth"] as? Double ?? 0, split["listWidth"] as? Double ?? 1, accuracy: 1, "\(context): the inspector takes the list's width: \(split)")
    XCTAssertEqual(split["rows"] as? Bool, true, "\(context): the stacked split has its row divider: \(split)")
    XCTAssertEqual(split["columns"] as? Bool, false, "\(context): no column divider is left: \(split)")
    XCTAssertEqual(split["fixed"] as? [Double] ?? [], [0, 0], "\(context): an overlay fixed to the window stays there: \(split)")
    try await assertLayout(ui, "#screen-traffic", "\(context) traffic detail")
    try await ui.screenshot("workspace-divider-traffic-\(context.replacingOccurrences(of: " ", with: "-"))")
  }

  @MainActor
  func test5KeyboardFocusOrder() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      // Start from the first sidebar entry so the order is deterministic.
      try await ui.click(".primary-nav .nav-button[data-screen='traffic']")
      var stops: [[String: Any]] = []
      for _ in 0..<30 {
        try await ui.tab()
        stops.append(try await ui.json("__rebUiProbe.focusState()"))
      }
      let names = stops.map { $0["element"] as? String ?? "?" }
      print("RENDERED_UI_FOCUS \(size.name) \(names)")
      XCTAssertTrue(names.first?.contains("Sources") == true, "\(size.name): Tab follows the sidebar order: \(names.prefix(6))")
      for (index, stop) in stops.enumerated() {
        let name = stop["element"] as? String ?? "?"
        XCTAssertNotEqual(name, "none", "\(size.name): Tab \(index + 1) lost focus")
        XCTAssertEqual(stop["focusVisible"] as? Bool, true, "\(size.name): \(name) matches :focus-visible")
        XCTAssertNotEqual(stop["indicator"] as? String, "none", "\(size.name): \(name) shows a focus indicator")
        XCTAssertEqual(stop["inViewport"] as? Bool, true, "\(size.name): \(name) is scrolled into view")
      }
      try await ui.screenshot("keyboard-focus-\(size.name)")
      let forward = names.last
      try await ui.tab(shift: true)
      let back = try await ui.json("__rebUiProbe.focusState()")["element"] as? String
      XCTAssertEqual(back, names[names.count - 2], "\(size.name): Shift+Tab reverses from \(forward ?? "?")")
    }
  }

  @MainActor
  func test6RemovedFeaturesAreAbsent() async throws {
    let ui = try await prepare(windowSizes[0])
    for screen in ["traffic", "api-collection", "sources", "vm", "signals"] {
      try await show(ui, screen)
      if screen == "sources" {
        // The debugger sidebar is open so its sections are read too.
        try await ui.click("#source-debugger-toggle")
        try await ui.waitUntil("Boolean(document.querySelector('#debugger-sidebar [data-debugger-native=\"availability\"]'))", "the debugger sidebar did not read its state")
      }
      // The pausing words have a native meaning only inside the debugger
      // sidebar: the statement of the availability get_native_debugger
      // reports, read here and compared, and sections registered as native
      // pausing ones. Inside those two markers only the paused-state words are
      // left out of the text; every other removed phrase still fails there, and
      // a marker anywhere else is a failure. While the backend reports the
      // debugger unsupported or the sidebar's last read is not ready, every
      // control in a native pausing section is a really disabled form control.
      let read = try await ui.json("""
        (async () => {
          const root = document.querySelector('#screen-\(screen)');
          const exempt = '#debugger-sidebar [data-debugger-native="availability"], #debugger-sidebar [data-debugger-native="pausing"]';
          const statement = root.querySelector('#debugger-sidebar [data-debugger-native="availability"]');
          const allowed = new Set(document.querySelectorAll(exempt));
          const stray = [...document.querySelectorAll('[data-debugger-native]')].filter(node => !allowed.has(node)).map(node => node.outerHTML.slice(0, 80));
          const native = [...root.querySelectorAll(exempt)];
          const pausedFree = text => text.replace(/breakpoint|paused frame|call stack|step over|step into|resume/gi, ' ');
          const nativeText = native.map(node => pausedFree(node.innerText)).join(' ');
          native.forEach(node => { node.hidden = true; });
          const text = `${root.innerText} ${nativeText}`;
          native.forEach(node => { node.hidden = false; });
          const reported = statement ? (await (await fetch('/api/native-debugger', {cache: 'no-store'})).json()).availability : null;
          const controls = 'button, input, select, textarea, a[href], details, summary, [tabindex], [role]:not([role="presentation"]):not([role="none"]), [contenteditable]:not([contenteditable="false"])';
          const disabled = control => ['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA'].includes(control.tagName) && control.matches(':disabled');
          const enabled = [...root.querySelectorAll('#debugger-sidebar .debugger-section[data-debugger-native="pausing"] > .debugger-section-body')]
            .flatMap(body => [...body.querySelectorAll(controls)]).filter(control => !disabled(control)).map(control => control.innerText || control.tagName);
          const ready = document.querySelector('#debugger-sidebar')?.dataset.state === 'ready';
          return {text, stray, statement: statement?.dataset.availability ?? null, reported, enabled, ready,
            controls: statement ? statement.querySelectorAll('button, input, select, textarea, a, summary, [tabindex]').length : 0};
        })()
        """)
      XCTAssertEqual(read["stray"] as? [String], [], "\(screen): native debugger markers appear only inside the sidebar, with a known value")
      let text = read["text"] as? String ?? ""
      for phrase in removedFeaturePhrases {
        XCTAssertFalse(text.contains(phrase), "\(screen) still offers removed CDP feature text: \(phrase)")
      }
      if screen == "sources" {
        XCTAssertEqual(read["statement"] as? String, read["reported"] as? String, "the pausing state is the reported availability: \(read)")
        XCTAssertEqual(read["controls"] as? Int, 0, "the pausing state offers no control")
        if read["reported"] as? String != "available" || read["ready"] as? Bool != true {
          XCTAssertEqual(read["enabled"] as? [String], [], "no pausing control is enabled while the debugger is unsupported or unread")
        }
        // Docked, the sidebar narrows the editor and Debugger may move into More.
        try await ui.click("#debugger-sidebar .debugger-sidebar-close")
      }
    }
    for id in ["websocket-inspector", "runtime-hook-traffic", "request-memory-pivot", "screen-memory", "screen-experiments",
      "open-api-catalog", "api-catalog", "passive-security", "traffic-capture-export", "request-search-scope",
      "inspector-tab-compare", "traffic-comparison",
      "screen-field-provenance", "decoder-field-origin"] {
      let count = try await ui.value("document.querySelectorAll('#\(id)').length") as? Int ?? -1
      XCTAssertEqual(count, 0, "#\(id) must be removed, not hidden")
    }
  }
}
