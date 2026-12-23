import XCTest

extension OriginTraceRenderedUITests {
  @MainActor
  private func usesCompactVmLayout(_ ui: Harness) async throws -> Bool {
    // AppKit may clamp a requested window to its display. Test the media query
    // against the actual CSS viewport instead of the requested dimensions.
    let compact = try await ui.value("matchMedia('(max-width: 900px), (max-height: 650px)').matches") as? Bool
    return try XCTUnwrap(compact)
  }

  @MainActor
  private func assertCompleteCompactFindings(_ ui: Harness, _ context: String) async throws {
    guard try await usesCompactVmLayout(ui) else { return }
    let complete = """
      (() => { const list = document.querySelector('#vm-list').getBoundingClientRect();
        const rows = [...document.querySelectorAll('#vm-list .vm-row')].map(row => row.getBoundingClientRect());
        const visible = rows.filter(row => Math.min(row.bottom, list.bottom) - Math.max(row.top, list.top) > 1);
        return visible.length === 2 && visible.every(row => row.top >= list.top - 1 && row.bottom <= list.bottom + 1); })()
      """
    try await ui.waitUntil(complete, "\(context): the compact Findings list must settle on two complete findings")
    try await assertFullyVisible(ui, "#vm-list .vm-row[aria-selected='true']", "\(context) selected finding")
  }

  @MainActor
  private func assertHandlerColumns(_ ui: Harness, _ context: String) async throws {
    let columns = try await ui.json("""
      (() => { const row = document.querySelector('.vm-workbench-listing .vm-handler-row');
        const opcode = row.querySelector('.vm-handler-opcode');
        const text = document.createRange(); text.selectNodeContents(opcode);
        return {textRight: text.getBoundingClientRect().right,
          labelLeft: row.querySelector('.vm-handler-label').getBoundingClientRect().left}; })()
      """)
    print("RENDERED_UI_HANDLER_COLUMNS \(context) \(columns)")
    XCTAssertGreaterThanOrEqual((columns["labelLeft"] as? Double ?? 0) - (columns["textRight"] as? Double ?? .infinity), 5,
      "\(context): opcode text keeps a readable gap before the operation label")
  }

  @MainActor
  private func assertVmDock(_ ui: Harness, _ context: String) async throws {
    let geometry = try await ui.json("""
      (() => { const box = __rebUiProbe.box; return {
        grid: box('#vm-findings-workspace > .vm-grid'), detail: box('#vm-detail'),
        panels: box('.vm-workbench-panels'), tabs: box('.vm-workbench-tabs'),
        footer: box('.vm-program-example > summary'), status: box('.statusbar')}; })()
      """)
    print("RENDERED_UI_VM_DOCK \(context) \(geometry)")
    let grid = geometry["grid"] as? [String: Double] ?? [:]
    let detail = geometry["detail"] as? [String: Double] ?? [:]
    let panels = geometry["panels"] as? [String: Double] ?? [:]
    let tabs = geometry["tabs"] as? [String: Double] ?? [:]
    let footer = geometry["footer"] as? [String: Double] ?? [:]
    let status = geometry["status"] as? [String: Double] ?? [:]
    if try await usesCompactVmLayout(ui) {
      XCTAssertEqual(detail["width"] ?? -1, grid["width"] ?? 0, accuracy: 1,
        "\(context): compact findings give the full column to evidence")
    }
    XCTAssertEqual(panels["bottom"] ?? -1, tabs["top"] ?? 0, accuracy: 1,
      "\(context): analysis scroller ends exactly at the tab strip")
    XCTAssertLessThanOrEqual(footer["bottom"] ?? .infinity, status["top"] ?? 0,
      "\(context): example footer ends before the status bar")
    try await assertFullyVisible(ui, ".vm-program-example > summary", "\(context) example footer")
    try await assertFullyVisible(ui, ".vm-workbench-tabs", "\(context) analysis tabs")
  }

  // Findings lists findings before the opcode workspace behind the Handlers
  // list and handler listing, and its host links, arrive; each arrival
  // rebuilds the detail. A test that selects a finding and reads its analysis
  // waits until the detail and the tree are no longer busy, not only for the
  // findings.
  @MainActor
  private func openVmFindings(_ ui: Harness) async throws {
    try await show(ui, "vm")
    try await ui.waitUntil("document.querySelectorAll('#vm-list .vm-row').length > 0", "VM findings did not load")
    try await ui.waitUntil("document.querySelector('#vm-detail[aria-busy=\"false\"]') !== null && " +
      "document.querySelector('#vm-symbol-list[aria-busy=\"false\"]') !== null",
      "the opcode workspace and host links behind the selected finding did not load")
  }

  @MainActor
  private func setVmAnalysisExpanded(_ ui: Harness, _ expanded: Bool) async throws {
    let toggle = try await ui.json("""
      ({...__rebUiProbe.box('#vm-analysis-toggle'),
        expanded: document.querySelector('#vm-analysis-toggle')?.getAttribute('aria-expanded') === 'true'})
      """)
    if (toggle["visibleHeight"] as? Double ?? 0) > 0 && toggle["expanded"] as? Bool != expanded {
      try await ui.click("#vm-analysis-toggle")
    }
  }

  @MainActor
  func test10VmAnalysisPaneAcrossDockTabs() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      let tabs = try await ui.value("[...document.querySelectorAll('.vm-workbench-tabs [data-vm-panel]')].map(tab => tab.dataset.vmPanel)") as? [String] ?? []
      XCTAssertGreaterThan(tabs.count, 1)
      var initialHeight: Double?
      for tab in tabs {
        try await ui.click("[data-vm-panel='\(tab)']")
        let pane = try await ui.json("""
          (() => { const box = __rebUiProbe.box;
            const toggle = document.querySelector('#vm-analysis-toggle');
            const collapsed = box('#vm-analysis-toggle').visibleHeight > 0 && toggle?.getAttribute('aria-expanded') === 'false';
            const top = collapsed ? box('#vm-analysis-toggle').top : box('#vm-findings-workspace > .vm-grid').top;
            const bottom = box('.vm-workbench-inspector').top;
            return {collapsed, top, bottom, height: bottom - top,
              header: box('#vm-analysis-toggle'), tree: box('.vm-list-pane'), body: box('.vm-workbench-body')}; })()
          """)
        print("RENDERED_UI_ANALYSIS_PANE \(size.name) \(tab) \(pane)")
        let height = pane["height"] as? Double ?? 0
        if pane["collapsed"] as? Bool == true {
          try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) collapsed analysis header")
          let header = pane["header"] as? [String: Double] ?? [:]
          XCTAssertEqual(height, header["height"] ?? 0, accuracy: 1, "\(size.name): collapsed pane contains only its complete header")
          for key in ["tree", "body"] {
            let hidden = pane[key] as? [String: Double] ?? [:]
            XCTAssertEqual(hidden["visibleHeight"] ?? -1, 0, "\(size.name): collapsed \(key) leaves no text fragments")
          }
        } else {
          // These must fit together at rest, including just above the compact
          // breakpoint. Revealing them here would hide a squeezed-pane defect.
          XCTAssertGreaterThanOrEqual(height, 120, "\(size.name): analysis needs space for its header and a complete row")
          try await assertFullyVisible(ui, ".vm-workbench-listing .vm-workspace-heading", "\(size.name) analysis heading")
          try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row", "\(size.name) analysis row")
        }
        if let initialHeight {
          XCTAssertEqual(height, initialHeight, accuracy: 1, "\(size.name): changing dock tabs must not resize analysis")
        } else { initialHeight = height }
        if ["native-wasm", "host-links"].contains(tab) {
          try await ui.screenshot("vm-analysis-\(tab)-\(size.name)")
        }
      }
      if try await usesCompactVmLayout(ui) {
        let header = try await ui.json("__rebUiProbe.box('#vm-analysis-toggle')")
        XCTAssertGreaterThan(header["visibleHeight"] as? Double ?? 0, 0, "\(size.name): compact analysis has an expandable header")
        if (header["visibleHeight"] as? Double ?? 0) == 0 { continue }
        try await setVmAnalysisExpanded(ui, true)
        try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) expanded analysis header")
        try await assertFullyVisible(ui, ".vm-list-head", "\(size.name) Findings heading")
        try await assertFullyVisible(ui, "#vm-list .vm-row", "\(size.name) first finding")
        try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol")
        let viewport = try await ui.json("__rebUiProbe.box('#vm-findings-workspace > .vm-grid')")
        XCTAssertGreaterThanOrEqual(viewport["visibleHeight"] as? Double ?? 0, 120, "\(size.name): expanded analysis has a useful viewport")
        try await ui.click("#vm-symbol-list .vm-symbol-row")
        try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row", "\(size.name) reachable handler")
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): navigation from Handlers leaves no clipped tree fragment above the evidence")
        try await ui.screenshot("vm-analysis-expanded-\(size.name)")
        try await ui.click("#vm-analysis-toggle")
        // WebKit on macOS does not focus buttons on a pointer click. Reach
        // the disclosure through native keyboard navigation before Space.
        try await ui.tab(shift: true)
        print("RENDERED_UI_ANALYSIS_FOCUS_BEFORE \(size.name) \(try await ui.json("__rebUiProbe.focusState()"))")
        try await ui.tab()
        let focus = try await ui.json("__rebUiProbe.focusState()")
        print("RENDERED_UI_ANALYSIS_FOCUS \(size.name) \(focus)")
        XCTAssertTrue((focus["element"] as? String ?? "").contains("#vm-analysis-toggle"), "\(size.name): keyboard reaches the analysis header")
        XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): analysis header has visible keyboard focus")
        try await ui.key(49, " ")
        let expanded = try await ui.value("document.querySelector('#vm-analysis-toggle').getAttribute('aria-expanded')") as? String
        XCTAssertEqual(expanded, "true", "\(size.name): Space expands the analysis header")
        try await ui.key(49, " ")
        try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) keyboard collapse")
      }
    }
  }

  // Weak findings are counted and folded under the strong ones, one press away
  // and never over a row. The fold keeps the keyboard, and Tab goes on into it.
  @MainActor
  func test10bVmWeakFindingsFold() async throws {
    let rows = "document.querySelectorAll('#vm-list .vm-row').length"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      let strong = try await ui.value(rows) as? Int ?? 0
      let count = try await ui.value("document.querySelector('#vm-count').textContent") as? String ?? ""
      let weak = Int(count.split(separator: " ").dropLast().last ?? "") ?? 0
      XCTAssertEqual(count, "\(strong) strong · \(weak) weak", "\(size.name): the heading counts both kinds")
      XCTAssertGreaterThan(weak, 0, "\(size.name): the fixture holds weak findings")
      let line = try await ui.value("document.querySelector('.vm-weak-toggle').innerText") as? String ?? ""
      XCTAssertTrue(line.contains("\(weak) weak findings") && line.contains("Score under 60, no runtime samples"),
        "\(size.name): the fold says how many and why: \(line)")
      try await assertLayout(ui, "#screen-vm", "\(size.name) closed fold")

      try await ui.click(".vm-weak-toggle")
      try await ui.waitUntil("\(rows) === \(strong + weak)", "\(size.name): the fold did not list every finding")
      try await assertFullyVisible(ui, ".vm-weak-toggle", "\(size.name) open fold")
      try await assertLayout(ui, "#screen-vm", "\(size.name) open fold")
      try await ui.tab()
      let focus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertTrue((focus["element"] as? String ?? "").contains("Weak · score"), "\(size.name): Tab enters the weak findings: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): a weak finding shows keyboard focus")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('.vm-finding-why') !== null", "\(size.name): Return did not open the weak finding")
      try await revealAndAssertFullyVisible(ui, ".vm-finding-why", "\(size.name) weak reason")
      let evidence = try await ui.value("document.querySelector('.vm-finding-provenance').open") as? Bool
      XCTAssertEqual(evidence, true, "\(size.name): a finding without handlers shows its evidence")
      try await assertLayout(ui, "#screen-vm", "\(size.name) weak finding")
      try await ui.screenshot("vm-weak-finding-\(size.name)")

      try await ui.click(".vm-weak-toggle")
      try await ui.waitUntil("\(rows) === \(strong)", "\(size.name): the fold did not close")
      try await assertFullyVisible(ui, "#vm-list .vm-row[aria-selected='true']", "\(size.name) strong finding after folding")
      try await assertLayout(ui, "#screen-vm", "\(size.name) folded again")
      try await ui.screenshot("vm-weak-folded-\(size.name)")
    }
  }

  @MainActor
  func test12VmRetainedSiteNavigation() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='dispatch']")
      try await ui.click("[data-vm-panel-content='dispatch'] button", containing: "Select retained site")
      try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row[aria-selected='true']", "\(size.name) retained site navigation")
      if try await usesCompactVmLayout(ui) {
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): navigation starts at the evidence without a clipped tree fragment")
      }
      try await ui.screenshot("vm-retained-site-navigation-\(size.name)")
    }
  }

  @MainActor
  func test11VmOpcodeHeaderSpacing() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 18446744073709551615")
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.click("#vm-symbol-list .vm-symbol-row")
      try await assertFullyVisible(ui, ".vm-workspace-title", "\(size.name) opcode header")
      try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row[aria-selected='true']", "\(size.name) opcode navigation")
      if try await usesCompactVmLayout(ui) {
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): opcode navigation leaves no partial tree above the evidence")
      }
      let spacing = try await ui.json("""
        (() => { const head = document.querySelector('.vm-workspace-title');
          const evidence = head.nextElementSibling;
          return {gap: evidence.getBoundingClientRect().top - head.getBoundingClientRect().bottom,
            head: __rebUiProbe.box('.vm-workspace-title'), evidence: evidence.outerHTML,
            marginTop: getComputedStyle(evidence).marginTop, marginBottom: getComputedStyle(evidence).marginBottom}; })()
        """)
      print("RENDERED_UI_OPCODE_HEADER \(size.name) \(spacing)")
      XCTAssertEqual(spacing["gap"] as? Double ?? .infinity, 0, accuracy: 1,
        "\(size.name): evidence notice follows Opcode workspace without an empty band")
      try await ui.screenshot("vm-opcode-header-\(size.name)")
    }
  }

  @MainActor
  func test4VmNativeGuestRows() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol tree")
      try await assertHandlerColumns(ui, size.name)
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.screenshot("vm-navigator-\(size.name)")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='native-wasm']")
      let panel = "[data-vm-panel-content='native-wasm']"
      try await ui.waitUntil("!document.querySelector(\"\(panel)\")?.hidden", "native observations panel did not open")
      let text = try await ui.value("document.querySelector(\"\(panel)\").innerText") as? String ?? ""
      XCTAssertTrue(text.contains("Native guest state"), "\(size.name): guest section renders")
      XCTAssertTrue(text.contains("18446744073709551615"), "\(size.name): wide guest instance identity renders exactly: \(text)")
      XCTAssertFalse(text.contains("No native guest samples retained"), "\(size.name): real C++ guest sample is retained")
      try await ui.click("\(panel) details.vm-effect-row summary")
      let expanded = try await ui.value("document.querySelector(\"\(panel) details.vm-effect-row\").open") as? Bool
      XCTAssertEqual(expanded, true, "\(size.name): native input expands retained guest evidence")
      try await ui.click("\(panel) details.vm-effect-row summary")
      // Each target must be reachable in the actual viewport. The heading and
      // row need not fit together when AppKit clamps the window to the display.
      _ = try await ui.value("document.querySelector('.vm-workbench-panels').scrollTop = 0")
      try await revealAndAssertFullyVisible(ui, "\(panel) h4:nth-of-type(2)", "\(size.name) guest heading")
      try await ui.screenshot("vm-native-guest-heading-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(panel) details.vm-effect-row summary", "\(size.name) guest row")
      try await assertInert(ui, "\(size.name) vm")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm native guest")
      try await assertVmDock(ui, size.name)
      let guestInset = try await ui.vmCardInsetOffenders(panel)
      XCTAssertEqual(guestInset, [], "\(size.name) vm native guest: card content shares the 12px inset")
      try await ui.screenshot("vm-native-guest-\(size.name)")

      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 18446744073709551615")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='native-wasm']")
      let physical = try await ui.value("document.querySelector(\"\(panel)\").innerText") as? String ?? ""
      XCTAssertTrue(physical.contains("guest PC unknown"), "\(size.name): physical rows never claim a guest PC: \(physical)")
      _ = try await ui.value("document.querySelector('.vm-workbench-panels').scrollTop = 0")
      try await revealAndAssertFullyVisible(ui, "\(panel) h4:first-of-type", "\(size.name) native heading")
      try await ui.screenshot("vm-native-physical-heading-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(panel) details.vm-effect-row summary", "\(size.name) native row")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm native physical")
      try await assertVmDock(ui, size.name)
      let physicalInset = try await ui.vmCardInsetOffenders(panel)
      XCTAssertEqual(physicalInset, [], "\(size.name) vm native physical: card content shares the 12px inset")
      try await ui.screenshot("vm-native-physical-\(size.name)")

      // The structural classification renders as inert text on the dispatch
      // rows; this golden module's constant selector is not an interpreter.
      try await ui.click("[data-vm-panel='dispatch']")
      let dispatch = "[data-vm-panel-content='dispatch']"
      try await ui.waitUntil("!document.querySelector(\"\(dispatch)\")?.hidden", "dispatch sites panel did not open")
      let structure = try await ui.value("document.querySelector(\"\(dispatch)\").innerText") as? String ?? ""
      XCTAssertTrue(structure.contains("Dispatch structure"), "\(size.name): classification section renders: \(structure)")
      XCTAssertTrue(structure.contains("switch_on_value / constant / unknown · not an interpreter loop"),
        "\(size.name): classification axes render on the dispatch rows: \(structure)")
      XCTAssertFalse(structure.contains("· cursor-loop interpreter candidate"), "\(size.name): no interpreter claim: \(structure)")
      try await assertInert(ui, "\(size.name) vm dispatch")
      try await ui.revealVmHeading(dispatch, "Dispatch structure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm dispatch structure")
      let dispatchInset = try await ui.vmCardInsetOffenders(dispatch)
      XCTAssertEqual(dispatchInset, [], "\(size.name) vm dispatch structure: card content shares the 12px inset")
      try await ui.screenshot("vm-dispatch-structure-\(size.name)")

      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 311")
      let emptyInspector = try await ui.json("""
        (() => { const panel = document.querySelector('.vm-selection-inspector');
          const text = document.createRange(); text.selectNodeContents(panel.querySelector('.vm-selection-empty'));
          return {inset: text.getBoundingClientRect().left - panel.getBoundingClientRect().left - parseFloat(getComputedStyle(panel).borderLeftWidth)}; })()
        """)
      XCTAssertEqual(emptyInspector["inset"] as? Double ?? -1, 10, accuracy: 1,
        "\(size.name): empty selected-handler text keeps the inspector's content inset")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='dispatch']")
      try await ui.waitUntil("document.querySelector(\"\(dispatch)\").innerText.includes('parse-failed')", "parse failure omission did not render")
      let omitted = try await ui.value("document.querySelector(\"\(dispatch)\").innerText") as? String ?? ""
      XCTAssertTrue(omitted.contains("1 record omitted."), "\(size.name): parse failure remains counted: \(omitted)")
      try await assertInert(ui, "\(size.name) vm parse failure")
      try await ui.revealVmHeading(dispatch, "Dispatch structure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm parse failure")
      try await ui.screenshot("vm-parse-failed-\(size.name)")

      // Observed claims sit beside the static handlers. The owned two-level
      // interpreter keeps one contradiction and one inner interpreter.
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 401")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='runtime']")
      let runtime = "[data-vm-panel-content='runtime']"
      try await ui.waitUntil("!document.querySelector(\"\(runtime)\")?.hidden", "runtime claims panel did not open")
      let claims = try await ui.value("document.querySelector(\"\(runtime)\").innerText") as? String ?? ""
      XCTAssertTrue(claims.contains("of 5 observed claims"), "\(size.name): every observed claim is listed: \(claims)")
      XCTAssertTrue(claims.contains("Driven by outer f1"), "\(size.name): the nested guest names its outer site: \(claims)")
      let contradiction = "\(runtime) details[data-static-claim='disagrees']"
      try await ui.click("\(contradiction) summary")
      let opened = try await ui.value("document.querySelector(\"\(contradiction)\").open") as? Bool
      XCTAssertEqual(opened, true, "\(size.name): native input expands the contradicting claim")
      let comparison = try await ui.value("document.querySelector(\"\(contradiction) .vm-observed-static\").textContent") as? String ?? ""
      XCTAssertTrue(comparison.contains("labeled opcode 2, but guest opcode 6 ran here"), "\(size.name): disagreement is explicit: \(comparison)")
      try await assertInert(ui, "\(size.name) vm runtime claims")
      try await ui.revealVmHeading(runtime, "Observed dispatch claims")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm runtime claims")
      try await assertVmDock(ui, size.name)
      let runtimeInset = try await ui.vmCardInsetOffenders(runtime)
      XCTAssertEqual(runtimeInset, [], "\(size.name) vm runtime claims: card content shares the 12px inset")
      try await ui.screenshot("vm-runtime-claims-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(contradiction) .vm-observed-static", "\(size.name) contradiction")
      try await ui.screenshot("vm-runtime-contradiction-\(size.name)")
      try await ui.revealVmHeading(runtime, "Nested guests")
      try await revealAndAssertFullyVisible(ui, "\(runtime) [data-vm-paged-rows='nested guests'] summary", "\(size.name) nested guest")
      try await ui.screenshot("vm-nested-guest-\(size.name)")
    }
  }

  @MainActor
  func test8VmHostLinksSpacing() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='host-links']")
      let spacing = try await ui.json("""
        (() => { const panel = document.querySelector('[data-vm-panel-content="host-links"]');
          const empty = getComputedStyle(panel.querySelector('.vm-workspace-empty'));
          const paragraph = getComputedStyle(panel.querySelector('p'));
          const text = document.createRange(); text.selectNodeContents(panel.querySelector('.vm-workspace-empty'));
          return {emptyTop: parseFloat(empty.paddingTop), emptyBottom: parseFloat(empty.paddingBottom),
            textInset: text.getBoundingClientRect().left - panel.getBoundingClientRect().left,
            paragraphTop: parseFloat(paragraph.paddingTop), paragraphBottom: parseFloat(paragraph.paddingBottom)}; })()
        """)
      XCTAssertEqual(spacing["emptyTop"] as? Double, spacing["paragraphTop"] as? Double,
        "\(size.name): empty paragraphs use the panel's paragraph spacing")
      XCTAssertEqual(spacing["emptyBottom"] as? Double, spacing["paragraphBottom"] as? Double,
        "\(size.name): empty paragraphs do not add a second vertical inset")
      XCTAssertEqual(spacing["textInset"] as? Double ?? -1, 12, accuracy: 1,
        "\(size.name): empty paragraph text shares the card's 12px content edge")
      try await revealAndAssertFullyVisible(ui, "[data-vm-panel-content='host-links'] details.vm-effect-row summary", "\(size.name) host link")
      try await assertVmDock(ui, size.name)
      try await assertLayout(ui, "#screen-vm", "\(size.name) host links")
      try await ui.screenshot("vm-host-links-\(size.name)")
    }
  }

  @MainActor
  func test9VmCompactTreesAndExample() async throws {
    // Exercise both sides of the responsive rule independently of the
    // minimum window, where width and height breakpoints apply together.
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol tree")
      let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
      XCTAssertLessThanOrEqual(tree["height"] as? Double ?? .infinity, 141,
        "\(size.name): trees stay in a compact band above the evidence")
      try await assertHandlerColumns(ui, size.name)
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.screenshot("vm-navigator-\(size.name)")
      try await ui.click("#vm-symbol-list .vm-symbol-row")
      try await ui.tab()
      let focus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(focus["inViewport"] as? Bool, true, "\(size.name): keyboard navigation reveals the next control")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): navigation has visible focus")

      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='host-links']")
      try await assertVmDock(ui, size.name)
      try await ui.click(".vm-program-example > summary")
      try await ui.waitUntil("document.querySelector('.vm-program-example').open", "example did not open")
      try await assertFullyVisible(ui, ".vm-program-example > summary", "\(size.name) expanded example")
      try await assertLayout(ui, ".vm-program-example", "\(size.name) expanded example")
      try await ui.screenshot("vm-example-expanded-\(size.name)")
      try await ui.key(49, " ")
      try await ui.waitUntil("!document.querySelector('.vm-program-example').open", "Space did not close the example")
      try await assertFullyVisible(ui, ".vm-program-example > summary", "\(size.name) collapsed example")
    }
  }

  @MainActor
  func test13WorkerFailureDetailsAndRetry() async throws {
    let environment = ProcessInfo.processInfo.environment
    let endpoint = try Harness.required(environment, "REB_RENDERED_UI_FAILURE_URL")
    let binary = try Harness.required(environment, "REB_RENDERED_UI_FAILURE_BINARY")
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let originalURL = ui.webView.url!
    try await ui.activate()
    defer {
      try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary)
      ui.webView.load(URLRequest(url: originalURL))
    }
    for size in windowSizes {
      try await ui.resize(width: size.width, height: size.height)
      ui.webView.load(URLRequest(url: URL(string: endpoint)!))
      try await ui.waitForInitialLoad()
      try await show(ui, "vm")
      try await ui.waitUntil("document.querySelector('#vm-notice').textContent.includes('analysis-worker-failed: spawn')", "Worker failure detail did not render")
      let notice = try await ui.value("document.querySelector('#vm-notice').textContent") as? String ?? ""
      XCTAssertTrue(notice.contains("1 omitted artifact)"), notice)
      XCTAssertTrue(notice.contains("retry the request"), notice)
      try await assertInert(ui, "\(size.name) worker failure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) worker failure")
      try await ui.screenshot("vm-worker-failure-\(size.name)")
    }
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary)
    try await ui.reload(requireRequests: false)
    try await show(ui, "vm")
    try await ui.waitUntil("document.querySelectorAll('#vm-list .vm-row').length > 0", "Unchanged-input retry did not recover")
    let notice = try await ui.value("document.querySelector('#vm-notice').hidden") as? Bool ?? false
    XCTAssertTrue(notice, "Recovered analysis clears the failure banner")
    try await ui.screenshot("vm-worker-recovered")
  }

  // A live Wasm page exhausted two 16-observation budgets. Those named vm gaps
  // are sampling limits: the status bar's gap chip names them beside its total
  // and lists them as skipped steps, not dropped records, Traffic and
  // Fingerprinting keep their coverage, and VM Lab's chip opens both reasons
  // with their raw tokens.
  @MainActor
  func test14NamedBudgetGapsStayInVmScope() async throws {
    let expected = try Expectations.load()
    let budgets = "VM steps skipped \(expected.namedGapReasons.count) times"
    // The fixture also holds one network gap (service_worker_end_lost), so
    // the status bar counts that one, names the limits, and has a row per class.
    let total = "1 gap · some steps skipped"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      let footer = try await ui.value("document.querySelector('#gap-status .ev-chip')?.textContent ?? ''") as? String ?? ""
      XCTAssertEqual(footer, total, "\(size.name): the status bar counts the network loss and names the vm budgets as limits")
      // Every chip label shows whole, and the count keeps its space before "requests".
      let bar = try await ui.json("""
        ({summary: document.querySelector('#request-summary').innerText,
          clipped: [...document.querySelectorAll('.statusbar .ev-chip-text')].filter(text => text.scrollWidth > text.clientWidth).map(text => text.textContent)})
        """)
      XCTAssertEqual(bar["clipped"] as? [String], [], "\(size.name): status bar chip labels are not cut off: \(bar)")
      XCTAssertNotNil((bar["summary"] as? String)?.range(of: #"^[0-9,]+ requests?\b"#, options: .regularExpression),
        "\(size.name): the request count reads as words: \(bar)")
      try await assertLayout(ui, ".statusbar", "\(size.name) status bar")
      try await ui.screenshot("status-bar-\(size.name)")
      // The gap chip opens from the keyboard, Tab enters its panel, and
      // Escape closes it and returns to the chip.
      let chip = "#gap-status .ev-chip"
      _ = try await ui.value("(document.querySelector('\(chip)').focus(), true)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('\(chip)').getAttribute('aria-expanded') === 'true'", "\(size.name): Enter did not open the gap chip")
      let breakdown = try await ui.value("document.querySelector('#gap-status .ev-panel').textContent") as? String ?? ""
      for reason in expected.namedGapReasons {
        XCTAssertTrue(breakdown.contains(reason), "\(size.name): the gap breakdown names \(reason): \(breakdown)")
      }
      XCTAssertFalse(breakdown.contains("Records dropped"), "\(size.name): \(breakdown)")
      let rows = try await ui.value("""
        [...document.querySelectorAll('#gap-status .ev-panel-line')].map(line => line.textContent).join(' | ')
        """) as? String ?? ""
      XCTAssertEqual(rows, "Network records lost1 | VM steps skipped\(expected.namedGapReasons.count) times",
        "\(size.name): one row per class, loss before limits")
      try await assertFullyVisible(ui, "#gap-status .ev-panel", "\(size.name) status gap breakdown")
      try await assertInert(ui, "\(size.name) status gap breakdown")
      try await ui.park()
      try await ui.waitUntil("document.querySelector('.ev-tip')?.hidden ?? true", "\(size.name): a hover tooltip stayed over the gap breakdown")
      try await ui.screenshot("status-gap-breakdown-\(size.name)")
      try await lightScreenshot(ui, "status-gap-breakdown", size.name, scope: "#gap-status .ev-panel")
      try await ui.tab()
      let inside = try await ui.value("document.querySelector('#gap-status .ev-panel').contains(document.activeElement)") as? Bool
      XCTAssertEqual(inside, true, "\(size.name): Tab moves from the chip into its panel")
      // Tab lands on a reason chip, whose focus tooltip takes the first
      // Escape; the second closes the panel and returns to the chip.
      try await ui.key(53, "\u{1b}")
      let layered = try await ui.json("({tip: document.querySelector('.ev-tip')?.hidden ?? true, expanded: document.querySelector('\(chip)').getAttribute('aria-expanded')})")
      XCTAssertEqual(layered["tip"] as? Bool, true, "\(size.name): the first Escape hides the reason tooltip: \(layered)")
      XCTAssertEqual(layered["expanded"] as? String, "true", "\(size.name): the first Escape leaves the panel open: \(layered)")
      try await ui.key(53, "\u{1b}")
      let closed = try await ui.json("({expanded: document.querySelector('\(chip)').getAttribute('aria-expanded'), focused: document.activeElement === document.querySelector('\(chip)')})")
      XCTAssertEqual(closed["expanded"] as? String, "false", "\(size.name): Escape closes the gap breakdown: \(closed)")
      XCTAssertEqual(closed["focused"] as? Bool, true, "\(size.name): Escape returns focus to the chip: \(closed)")
      let traffic = try await ui.value("(notice => notice.hidden ? '' : notice.textContent)(document.querySelector('#network-notice'))") as? String ?? ""
      XCTAssertFalse(traffic.contains("dropped"), "\(size.name): Traffic reports no queue loss: \(traffic)")
      XCTAssertFalse(traffic.contains("native_"), "\(size.name): vm reasons stay out of Traffic: \(traffic)")
      // The network loss makes Traffic's line a loss line; its dot and wash say so.
      let trafficLine = try await ui.json("(notice => ({lead: notice.querySelector('.ev-notice-lead')?.textContent, tone: notice.dataset.tone}))(document.querySelector('#network-notice'))")
      XCTAssertEqual(trafficLine["lead"] as? String, "Incomplete capture", "\(size.name): \(trafficLine)")
      XCTAssertEqual(trafficLine["tone"] as? String, "loss", "\(size.name): \(trafficLine)")

      try await show(ui, "signals")
      let signal = try await ui.json("({kind: document.querySelector('#signal-notice').dataset.kind, text: document.querySelector('#signal-notice').textContent})")
      XCTAssertNotEqual(signal["kind"] as? String, "partial", "\(size.name): a vm budget leaves fingerprint coverage complete: \(signal)")
      XCTAssertFalse((signal["text"] as? String ?? "").contains("dropped"), "\(size.name): \(signal)")

      try await show(ui, "vm")
      // The notice says "Analyzing" until the first analysis answered.
      try await ui.waitUntil("(notice => !notice.hidden && notice.dataset.kind !== 'loading')(document.querySelector('#vm-notice'))", "VM capture limits did not render")
      let vm = try await ui.json("""
        ({kind: document.querySelector('#vm-notice').dataset.kind, tone: document.querySelector('#vm-notice').dataset.tone,
          lead: document.querySelector('#vm-notice .ev-notice-lead')?.textContent,
          chips: [...document.querySelectorAll('#vm-notice .ev-notice-chips .ev-chip')].map(chip => chip.textContent)})
        """)
      XCTAssertEqual(vm["kind"] as? String, "gap", "\(size.name): budgets mark VM coverage incomplete: \(vm)")
      XCTAssertEqual(vm["lead"] as? String, "Capture limits", "\(size.name): budgets are limits, not loss: \(vm)")
      XCTAssertEqual(vm["tone"] as? String, "limit", "\(size.name): \(vm)")
      XCTAssertEqual(vm["chips"] as? [String], [budgets], "\(size.name): one chip per class: \(vm)")
      try await assertFullyVisible(ui, "#vm-notice", "\(size.name) VM capture limits")
      // Never a fixed-height scroll box: the notice grows with its chips, so no line is cut off.
      let box = try await ui.json("""
        (notice => { const style = getComputedStyle(notice), rect = notice.getBoundingClientRect();
          const chips = notice.querySelector('.ev-notice-chips').getBoundingClientRect();
          return {maxHeight: style.maxHeight, overflow: style.overflowY, scrolls: notice.scrollHeight > notice.clientHeight + 1,
            inside: chips.top >= rect.top - 0.5 && chips.bottom <= rect.bottom + 0.5}; })(document.querySelector('#vm-notice'))
        """)
      XCTAssertEqual(box["maxHeight"] as? String, "none", "\(size.name): the VM notice has no height cap: \(box)")
      XCTAssertEqual(box["overflow"] as? String, "visible", "\(size.name): the VM notice is not a scroll box: \(box)")
      XCTAssertEqual(box["scrolls"] as? Bool, false, "\(size.name): nothing in the VM notice scrolls out of view: \(box)")
      XCTAssertEqual(box["inside"] as? Bool, true, "\(size.name): the chip row sits inside the VM notice: \(box)")
      try await assertInert(ui, "\(size.name) VM capture limits")
      try await assertLayout(ui, "#screen-vm", "\(size.name) VM capture limits")
      try await ui.screenshot("vm-capture-limits-\(size.name)")
      try await ui.click("#vm-notice .ev-notice-chips .ev-chip")
      try await ui.waitUntil("document.querySelector('#vm-notice .ev-chip').getAttribute('aria-expanded') === 'true'", "\(size.name): the VM budget chip did not open")
      let reasons = try await ui.value("[...document.querySelectorAll('#vm-notice .ev-panel .ev-reason')].map(reason => reason.dataset.reason).join(' ')") as? String ?? ""
      for reason in expected.namedGapReasons {
        XCTAssertTrue(reasons.contains(reason), "\(size.name): VM Lab names \(reason) as a reason chip: \(reasons)")
      }
      try await assertFullyVisible(ui, "#vm-notice .ev-panel", "\(size.name) VM budget breakdown")
      try await ui.screenshot("vm-capture-limits-open-\(size.name)")
      try await ui.key(53, "\u{1b}")
      // Dismissed, the line stays hidden across polls; the status bar keeps the count.
      try await ui.click("#vm-notice .ev-notice-dismiss")
      try await ui.waitUntil("document.querySelector('#vm-notice').hidden", "\(size.name): the VM notice was not dismissed")
      try await Task.sleep(nanoseconds: 2_500_000_000)
      let dismissed = try await ui.json("({hidden: document.querySelector('#vm-notice').hidden, footer: document.querySelector('#gap-status .ev-chip')?.textContent})")
      XCTAssertEqual(dismissed["hidden"] as? Bool, true, "\(size.name): a dismissed notice stays dismissed: \(dismissed)")
      XCTAssertEqual(dismissed["footer"] as? String, total, "\(size.name): \(dismissed)")
    }
  }

  // VM Lab names the Wasm sample policy the session context reports, and its
  // Reset posts reset_wasm_sample_budgets from the keyboard. This backend is
  // not live, so the page reads a stand-in context and action answer.
  @MainActor
  func test14bWasmSamplingStrip() async throws {
    let policy = "Wasm sampling: br_table and call_indirect · up to 1,024 full records per stream each second · "
      + "64 per function (browser default) · no per-call-site limit"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "vm")
      try await ui.waitUntil("!document.querySelector('#vm-notice').hidden", "\(size.name): VM Lab did not render")
      let unnamed = try await ui.value("document.querySelector('#vm-wasm-sampling').hidden") as? Bool
      XCTAssertEqual(unnamed, true, "\(size.name): a context without wasm_sampling hides the strip")
      // `reset` is the context's reset field; `answer` the action's status and body.
      let stand = { (reset: String, answer: String) in """
        (() => { window.__rebSamplingFetch ??= window.fetch;
          window.fetch = (input, init) => {
            const path = String(input);
            const json = (status, body) => Promise.resolve(new Response(JSON.stringify(body),
              {status, headers: {'Content-Type': 'application/json'}}));
            if (path.startsWith('/api/session/context')) return json(200, {capture_options: {wasm_sampling: {version: 1,
              streams: ['br_table', 'call_indirect'], window_ms: 1000, records_per_window: 1024, samples_per_function: null,
              samples_per_indirect_site: null, function_allow_count: 0, function_deny_count: 0, module_allowlist: false,
              reset: '\(reset)'}}});
            if (path.startsWith('/api/session/actions')) { const [status, body] = \(answer); return json(status, body); }
            return window.__rebSamplingFetch(input, init);
          };
          state.vmWasmSamplingReset = null; state.vmWasmSamplingRead = null; refreshSessionWasmSampling(); return true; })()
        """ }
      _ = try await ui.value(stand("available", "[200, {ok: true, action: 'reset_wasm_sample_budgets', generation: 3}]"))
      try await ui.waitUntil("!document.querySelector('#vm-wasm-sampling').hidden", "\(size.name): the strip did not show the context")
      let named = try await ui.value("document.querySelector('#vm-wasm-sampling-policy').textContent") as? String
      XCTAssertEqual(named, policy, "\(size.name): the strip names the policy")
      // Each part is one unbroken line; the strip wraps only between parts.
      let broken = try await ui.value("""
        [...document.querySelectorAll('#vm-wasm-sampling-policy .vm-wasm-sampling-part')]
          .filter(part => part.getBoundingClientRect().height > parseFloat(getComputedStyle(part).lineHeight) + 1)
          .map(part => part.textContent)
        """) as? [String]
      XCTAssertEqual(broken, [], "\(size.name): policy parts broken across lines")
      // Reset keeps its place whatever the strip says.
      let place = "(box => [Math.round(box.top), Math.round(box.right)])(document.querySelector('#vm-wasm-sampling-reset').getBoundingClientRect())"
      let idle = try await ui.value(place) as? [Int]
      try await assertFullyVisible(ui, "#vm-wasm-sampling", "\(size.name) Wasm sampling")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-reset", "\(size.name) Wasm sampling reset")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling")
      try await ui.screenshot("vm-wasm-sampling-\(size.name)")

      // Tab from the control before Reset, then Space, as a keyboard user would.
      _ = try await ui.value("""
        (() => { const all = [...document.querySelectorAll('button, a[href], input, select, textarea, [tabindex]')]
            .filter(element => !element.disabled && element.tabIndex >= 0 && element.getClientRects().length);
          const at = all.indexOf(document.querySelector('#vm-wasm-sampling-reset'));
          all[at - 1].focus(); return at; })()
        """)
      try await ui.tab()
      let focus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(focus["id"] as? String, "vm-wasm-sampling-reset", "\(size.name): Tab reaches Reset: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): Reset shows keyboard focus: \(focus)")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): Reset has a focus indicator: \(focus)")
      try await ui.screenshot("vm-wasm-sampling-focus-\(size.name)")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'done'", "\(size.name): Space did not reset")
      let done = try await ui.json("""
        ({text: document.querySelector('#vm-wasm-sampling-status').textContent, active: document.activeElement.id})
        """)
      XCTAssertEqual(done["text"] as? String,
        "New sample window requested (reset 3). Renderers open it within about 250 ms; sample indexes keep counting.",
        "\(size.name): the reset names its generation")
      XCTAssertEqual(done["active"] as? String, "vm-wasm-sampling-reset", "\(size.name): focus stays on Reset")
      let answered = try await ui.value(place) as? [Int]
      XCTAssertEqual(answered, idle, "\(size.name): Reset moved when the answer showed")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-status", "\(size.name) Wasm sampling reset answer")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling reset")
      try await ui.screenshot("vm-wasm-sampling-reset-\(size.name)")
      try await lightScreenshot(ui, "vm-wasm-sampling-reset", size.name, scope: "#screen-vm")

      // A refused reset says why in the strip.
      _ = try await ui.value(stand("available", "[409, {ok: false, error: 'No live session is running.'}]"))
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'idle'", "\(size.name): the strip did not reread")
      try await ui.click("#vm-wasm-sampling-reset")
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'failed'", "\(size.name): a refused reset did not show")
      let refusal = try await ui.value("document.querySelector('#vm-wasm-sampling-status').textContent") as? String
      XCTAssertEqual(refusal, "No live session is running.", "\(size.name): the refusal is the backend's")
      let refused = try await ui.value(place) as? [Int]
      XCTAssertEqual(refused, idle, "\(size.name): Reset moved when the refusal showed")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-status", "\(size.name) Wasm sampling refusal")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling refusal")
      try await ui.screenshot("vm-wasm-sampling-failed-\(size.name)")

      // A session without a reset file disables Reset and says so.
      _ = try await ui.value(stand("unavailable", "[500, {}]"))
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'unavailable'", "\(size.name): no reset did not show")
      let disabled = try await ui.value("document.querySelector('#vm-wasm-sampling-reset').disabled") as? Bool
      XCTAssertEqual(disabled, true, "\(size.name): Reset is disabled without a reset file")
      try await assertFullyVisible(ui, "#vm-wasm-sampling", "\(size.name) Wasm sampling without reset")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling without reset")
      try await assertInert(ui, "\(size.name) Wasm sampling")
      try await ui.screenshot("vm-wasm-sampling-unavailable-\(size.name)")
      _ = try await ui.value("(() => { window.fetch = window.__rebSamplingFetch; delete window.__rebSamplingFetch; return true; })()")
    }
  }
}
