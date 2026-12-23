import XCTest

extension OriginTraceRenderedUITests {
  // A Sources toolbar command that did not fit the row sits in More; open
  // More first, as a researcher would, then choose it.
  @MainActor
  func clickSourceTool(_ ui: Harness, _ selector: String) async throws {
    let moved = try await ui.value("document.querySelector('.source-more-menu').contains(document.querySelector(\(String(reflecting: selector))))") as? Bool
    if moved == true { try await ui.click("#source-more > summary") }
    try await ui.click(selector)
  }

  // No control meets the block graph's divider. The linear view's rows are
  // swept through one row height of scroll offsets, so a row's sliver cannot
  // pass under the divider at whatever offset the window size leaves.
  @MainActor
  func assertGraphDividerClear(_ ui: Harness, _ context: String,
                               file: StaticString = #filePath, line: UInt = #line) async throws {
    let sweep = try await ui.json("""
      (() => { const wrap = document.querySelector('#source-code-wrap'), start = wrap.scrollTop, found = [];
        const from = Math.max(0, Math.min(start, wrap.scrollHeight - wrap.clientHeight - 19));
        for (let offset = 0; offset <= 18; offset += 0.5) {
          wrap.scrollTop = from + offset;
          const result = __rebUiProbe.dividerReach('#pane-divider-source-graph', '#screen-sources', ['#source-code-wrap']);
          if (!result.shown) { wrap.scrollTop = start; return {shown: false}; }
          for (const item of result.offenders) found.push(`scrollTop ${wrap.scrollTop}: ${item}`);
        }
        wrap.scrollTop = start;
        return {shown: true, scrolls: wrap.scrollHeight > wrap.clientHeight + 19, offenders: [...new Set(found)].slice(0, 20)}; })()
      """)
    XCTAssertEqual(sweep["shown"] as? Bool, true, "\(context): the graph and linear split has its divider", file: file, line: line)
    XCTAssertEqual(sweep["scrolls"] as? Bool, true, "\(context): the linear view scrolls through a full row", file: file, line: line)
    XCTAssertEqual(sweep["offenders"] as? [String], [], "\(context): controls under the block graph divider", file: file, line: line)
    try await assertLayout(ui, "#screen-sources", context, file: file, line: line)
  }

  @MainActor
  func test2SourcesRetainedArtifact() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      // Native guest artifacts are an adapter JSON recipe and a bytecode buffer, not JavaScript.
      for (artifact, icon, kind) in [("108", "AD", "guest adapter JSON"), ("109", "BC", "guest bytecode")] {
        let find = "document.querySelector('#source-tree [role=treeitem][data-artifact-id=\"\(artifact)\"]')"
        let shown = try await ui.value("\(find)?.querySelector('.source-file-icon')?.innerText ?? ''") as? String ?? ""
        XCTAssertEqual(shown, icon, "\(size.name): artifact \(artifact) is labeled \(icon), not JS")
        let label = try await ui.value("\(find)?.getAttribute('aria-label') ?? ''") as? String ?? ""
        XCTAssertTrue(label.contains(kind), "\(size.name): artifact \(artifact) names its kind: \(label)")
      }
      // The retained request body, header blocks and cookie lists (artifacts 320 to 324 and 326) are Traffic evidence, never source files.
      let tree = try await ui.value("document.querySelector('#source-tree')?.textContent ?? ''") as? String ?? ""
      XCTAssertFalse(tree.contains(expected.requestBodyHost), "\(size.name): Sources lists no request body origin: \(tree)")
      let rows = try await ui.json("""
        (() => { const row = document.querySelector('#source-tree [data-artifact-id="303"]');
          return {name: row?.querySelector('.source-tree-raw')?.textContent ?? 'missing', meta: row?.querySelector('.source-tree-meta')?.textContent ?? '',
            groups: [...document.querySelectorAll('#source-tree [data-source-tree-kind="group"] .source-tree-raw')].map(node => node.textContent),
            body: Boolean(document.querySelector('#source-tree [data-artifact-id="320"]'))}; })()
        """)
      XCTAssertEqual(rows["body"] as? Bool, false, "\(size.name): Sources lists no request body file")
      XCTAssertFalse((rows["name"] as? String ?? "artifact").contains("artifact"), "\(size.name): file rows show plain names: \(rows)")
      XCTAssertEqual(rows["meta"] as? String, "#303", "\(size.name): the artifact ID is marked as one, apart from a folder's count: \(rows)")
      let groups = rows["groups"] as? [String] ?? []
      XCTAssertTrue(groups.contains("Dynamic (eval / new Function)") && groups.contains("WebAssembly"), "\(size.name): eval and Wasm sources have their own groups: \(groups)")
      // The keyboard reaches the whole tree: End, Home and type-ahead, with visible focus.
      let rowIndex = "Number(document.activeElement?.style.getPropertyValue('--source-row') ?? -1)"
      _ = try await ui.value("document.querySelector('#source-tree [role=treeitem][tabindex=\"0\"]').focus({focusVisible:true})")
      try await ui.key(119, "\u{F72B}", modifiers: [.function])
      let last = try await ui.value("\(rowIndex) === document.querySelector('#source-tree .source-tree-canvas').offsetHeight / 24 - 1") as? Bool
      XCTAssertEqual(last, true, "\(size.name): End reaches the last tree row")
      let endFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(endFocus["focusVisible"] as? Bool, true, "\(size.name): the focused tree row shows keyboard focus: \(endFocus)")
      XCTAssertEqual(endFocus["inViewport"] as? Bool, true, "\(size.name): End scrolls the last row into view: \(endFocus)")
      try await ui.key(115, "\u{F729}", modifiers: [.function])
      let home = try await ui.value("\(rowIndex)") as? Int
      XCTAssertEqual(home, 0, "\(size.name): Home reaches the first tree row")
      // PageDown moves focus, so the focused row never stays behind out of view.
      try await ui.key(121, "\u{F72D}", modifiers: [.function])
      let paged = try await ui.value("\(rowIndex)") as? Int ?? 0
      XCTAssertGreaterThan(paged, 0, "\(size.name): PageDown moves focus down the tree")
      let pageFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(pageFocus["inViewport"] as? Bool, true, "\(size.name): PageDown keeps the focused row in view: \(pageFocus)")
      try await ui.key(115, "\u{F729}", modifiers: [.function])
      try await ui.type("w")
      let typed = try await ui.value("document.activeElement?.querySelector('.source-tree-raw')?.textContent ?? ''") as? String ?? ""
      XCTAssertTrue(typed.lowercased().hasPrefix("w"), "\(size.name): type-ahead moves to a row starting with w: \(typed)")
      // The filter keeps matching files and their folders; Escape restores the tree.
      try await ui.click("#source-tree-filter")
      try await ui.type("glue")
      let filtered = try await ui.json("""
        ({files: [...document.querySelectorAll('#source-tree [data-artifact-id]')].map(row => row.dataset.artifactId),
          origin: [...document.querySelectorAll('#source-tree [data-source-tree-kind="origin"] .source-tree-raw')].map(node => node.textContent)})
        """)
      XCTAssertEqual(filtered["files"] as? [String], [expected.invocationArtifactId], "\(size.name): the filter keeps only matching files: \(filtered)")
      XCTAssertEqual(filtered["origin"] as? [String], ["hcaptcha.test"], "\(size.name): a match keeps its origin: \(filtered)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources filter")
      try await ui.screenshot("sources-tree-filter-\(size.name)")
      try await ui.key(53, "\u{1B}")
      let cleared = try await ui.value("document.querySelector('#source-tree-filter').value === '' && document.querySelectorAll('#source-tree [data-artifact-id]').length > 1") as? Bool
      XCTAssertEqual(cleared, true, "\(size.name): Escape clears the filter and restores the tree")
      // A 20-digit artifact ID never squeezes the name it labels: the ID takes
      // what the name leaves and keeps its last digits, and the row's title
      // keeps it whole.
      try await ui.click("#source-tree-filter")
      try await ui.type("18446744073709551615")
      let wide = try await ui.json("""
        (() => { const row = document.querySelector('#source-tree [data-artifact-id="18446744073709551615"]');
          const raw = row?.querySelector('.source-tree-raw'), meta = row?.querySelector('.source-tree-meta');
          return {found: Boolean(row), name: raw?.textContent ?? '', nameClipped: raw ? raw.scrollWidth > raw.clientWidth + 1 : true,
            metaWidth: meta?.clientWidth ?? 0, metaDirection: meta ? getComputedStyle(meta).direction : '', title: row?.title ?? ''}; })()
        """)
      XCTAssertEqual(wide["found"] as? Bool, true, "\(size.name): the golden artifact is a Sources file: \(wide)")
      XCTAssertEqual(wide["nameClipped"] as? Bool, false, "\(size.name): a 20-digit ID leaves its name whole: \(wide)")
      XCTAssertEqual(wide["metaDirection"] as? String, "rtl", "\(size.name): a clipped ID loses its leading digits: \(wide)")
      XCTAssertTrue((wide["title"] as? String ?? "").contains("artifact 18446744073709551615"), "\(size.name): the row's title names the whole ID: \(wide)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources wide artifact ID")
      try await ui.screenshot("sources-tree-wide-id-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"303\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('retainedLine')", "retained source did not render")
      let source = try await ui.value("document.querySelector('#source-code').innerText") as? String ?? ""
      XCTAssertTrue(source.contains(expected.hostileSourceMarker), "\(size.name): captured markup shows as source text")
      try await assertInert(ui, "\(size.name) sources")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources")
      try await ui.screenshot("sources-artifact-\(size.name)")
      let scroll = try await ui.json("__rebUiProbe.scrollToEnd('#source-code', '#source-code > *')")
      XCTAssertEqual(scroll["scrollable"] as? Bool, true, "\(size.name): long source must scroll: \(scroll)")
      XCTAssertEqual(scroll["lastVisible"] as? Bool, true, "\(size.name): last retained line reachable: \(scroll)")
      try await ui.screenshot("sources-artifact-scrolled-\(size.name)")
    }
  }

  @MainActor
  func savedSiteCount(_ ui: Harness) async throws -> Int {
    try await ui.value("fetch('/api/js-invocation-sites', {cache: 'no-store'}).then(response => response.json()).then(set => set.count)") as? Int ?? -1
  }

  @MainActor
  func clearSavedSites(_ ui: Harness) async throws {
    let status = try await ui.value(
      "fetch('/api/js-invocation-sites/actions', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({action: 'clear', confirm: true})}).then(response => response.status)")
    XCTAssertEqual(status as? Int, 200, "the saved set could not be cleared")
  }

  // Sources saves functions by position and by name, refuses what it cannot
  // name exactly, the capture follows the saved set, and the titlebar says
  // what it tracks.
  @MainActor
  func test18TrackCallsFromSources() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await clearSavedSites(ui)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(expected.invocationArtifactId)\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('Mk().then')", "\(size.name): glue.js did not render")
      try await ui.waitUntil("!document.querySelector('#source-track-calls').disabled", "\(size.name): Track calls stayed disabled on an original JavaScript artifact")
      // The default position is top-level code, which is refused with its reason.
      // Track calls and Go to line are in the toolbar's More menu.
      try await ui.click("#source-more > summary")
      try await ui.click("#source-track-calls")
      try await ui.waitUntil("!document.querySelector('#source-more').open", "\(size.name): the More menu stayed open after an action")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('top-level script code')",
        "\(size.name): top-level code was not refused")
      // A name typed and submitted with the keyboard; two definitions are refused.
      try await ui.click("#invocation-site-name")
      try await ui.type("o.dup")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('2 function definitions bind o.dup')",
        "\(size.name): an ambiguous name was not refused")
      let candidates = try await ui.json(
        "({count: document.querySelectorAll('.invocation-site-candidate').length, contexts: [...document.querySelectorAll('.invocation-site-context')].map(node => node.innerText)})")
      XCTAssertEqual(candidates["count"] as? Int, 2, "\(size.name): both definitions listed: \(candidates)")
      XCTAssertTrue((candidates["contexts"] as? [String] ?? []).contains { $0.contains("<img src=x onerror") }, "\(size.name): captured markup is a context line")
      try await assertInert(ui, "\(size.name) track calls candidates")
      try await assertLayout(ui, "#source-sidebar", "\(size.name) track calls candidates")
      try await revealAndAssertFullyVisible(ui, ".invocation-sites-candidates", "\(size.name) candidate list")
      try await ui.screenshot("sources-track-calls-candidates-\(size.name)")
      // The real binder is saved; the decoys in a string and a comment are not candidates.
      try await ui.click("#invocation-site-name")
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type("window.hsw")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('Saved window.hsw')",
        "\(size.name): window.hsw was not saved")
      let savedStatus = try await ui.value("document.querySelector('#invocation-site-status').innerText") as? String ?? ""
      XCTAssertTrue(savedStatus.contains("This capture tracks a saved function at once"), "\(size.name): saving says this capture tracks it: \(savedStatus)")
      // Line 2 at the awb( call names the then-callback around it.
      try await ui.click("#source-more > summary")
      try await ui.click("#source-goto")
      try await ui.waitUntil("document.activeElement?.id === 'source-window-line'", "\(size.name): Go to line did not focus its line field")
      _ = try await ui.script(
        """
        const line = document.querySelector('#source-window-line'), column = document.querySelector('#source-window-column');
        line.value = '2'; column.value = String(document.querySelector('.source-line[data-line="2"] .source-text').textContent.indexOf('awb') + 1);
        return true;
        """)
      try await ui.click("#source-window button[type=submit]")
      try await ui.waitUntil("document.querySelector('#source-window').hidden", "\(size.name): Go to line stayed open after Go")
      try await ui.click("#source-more > summary")
      try await ui.click("#source-track-calls")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('Saved the function at line 2')",
        "\(size.name): the function at the position was not saved")
      let savedCount = try await savedSiteCount(ui)
      XCTAssertEqual(savedCount, 2, "\(size.name): two sites saved")
      try await ui.waitUntil("!document.querySelector('#invocation-tracking').hidden", "\(size.name): the titlebar did not show the saved functions")
      let chip = try await ui.json(
        """
        (() => {
          const chip = document.querySelector('#invocation-tracking'), rect = chip.getBoundingClientRect(), bar = document.querySelector('.titlebar').getBoundingClientRect();
          const others = ['#session-mode', '#session-content', '.brand-name'].map(selector => document.querySelector(selector)).filter(node => node && node.getBoundingClientRect().width > 0);
          const overlaps = others.filter(node => { const other = node.getBoundingClientRect();
            return rect.left < other.right - 1 && other.left < rect.right - 1 && rect.top < other.bottom - 1 && other.top < rect.bottom - 1; }).map(node => __rebUiProbe.describe(node));
          return {text: chip.innerText, inside: rect.left >= bar.left && rect.right <= bar.right && rect.top >= bar.top && rect.bottom <= bar.bottom,
            complete: chip.scrollWidth <= chip.clientWidth + 1, overlaps};
        })()
        """)
      XCTAssertEqual(chip["text"] as? String, "Tracking 2 functions", "\(size.name): chip text: \(chip)")
      // The backend published both sites to the running capture's slot table.
      let session = try await ui.json(
        "fetch('/api/js-invocation-sites', {cache: 'no-store'}).then(response => response.json()).then(set => ({live: set.session.live, count: set.session.count, armed: set.sites.map(site => site.armed_in_capture)}))")
      XCTAssertEqual(session["live"] as? Bool, true, "\(size.name): the capture follows the saved set: \(session)")
      XCTAssertEqual(session["count"] as? Int, 2, "\(size.name): both sites armed: \(session)")
      XCTAssertEqual(session["armed"] as? [Bool], [true, true], "\(size.name): each saved site armed in this capture: \(session)")
      XCTAssertEqual(chip["inside"] as? Bool, true, "\(size.name): the chip leaves the titlebar: \(chip)")
      XCTAssertEqual(chip["complete"] as? Bool, true, "\(size.name): the chip text is truncated: \(chip)")
      XCTAssertEqual(chip["overlaps"] as? [String], [], "\(size.name): the chip overlaps the titlebar")
      try await assertInert(ui, "\(size.name) track calls saved")
      try await assertLayout(ui, "#source-sidebar", "\(size.name) track calls saved")
      try await revealAndAssertFullyVisible(ui, ".invocation-sites-list", "\(size.name) saved list")
      try await ui.screenshot("sources-track-calls-saved-\(size.name)")
    }
  }

  // A one-line source map opens pretty-printed: the gutter numbers formatted
  // lines, a later window keeps its colors, Cmd+F and Ctrl+G reach Find and
  // Go to line, and the status-bar toggle shows the captured line (#433).
  @MainActor
  func test18bMinifiedSourceOpensPrettyPrinted() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(expected.minifiedArtifactId)\"]")
      let settled = "!/Formatting|coloring/.test(document.querySelector('#source-pretty').innerText + document.querySelector('#source-language').innerText)"
      // A narrow status bar shows only "{ }", so read the toggle's pressed state.
      try await ui.waitUntil("document.querySelector('#source-pretty').getAttribute('aria-pressed') === 'true' && \(settled)", timeout: 30,
        "\(size.name): the one-line source map did not open pretty-printed")
      let first = try await ui.json(
        """
        ({gutters: [...document.querySelectorAll('.source-gutter')].slice(0, 3).map(node => node.textContent),
          title: document.querySelectorAll('.source-gutter')[1].title, keys: document.querySelectorAll('#source-code .syntax-key').length,
          pressed: document.querySelector('#source-pretty').getAttribute('aria-pressed')})
        """)
      XCTAssertEqual(first["gutters"] as? [String], ["1", "2", "3"], "\(size.name): the gutter numbers formatted lines: \(first)")
      XCTAssertTrue((first["title"] as? String ?? "").hasPrefix("Original 1:"), "\(size.name): the gutter tooltip names the original location: \(first)")
      XCTAssertGreaterThan(first["keys"] as? Int ?? 0, 0, "\(size.name): JSON keys are colored: \(first)")
      XCTAssertEqual(first["pressed"] as? String, "true")
      try await assertInert(ui, "\(size.name) pretty-printed source map")
      try await assertLayout(ui, "#screen-sources", "\(size.name) pretty-printed source map")
      try await ui.screenshot("sources-pretty-printed-\(size.name)")
      // Sources reads every byte of a file, so no preview limit is stated above the code.
      let whole = try await ui.json("""
        (() => { const source = state.artifacts.find(item => item.artifact_id === state.selectedArtifactId);
          return {noticeHidden: document.querySelector('#source-limit-notice').hidden, truncated: Boolean(source?.contentTruncated)}; })()
        """)
      XCTAssertEqual(whole["noticeHidden"] as? Bool, true, "\(size.name): a whole source states no preview limit: \(whole)")
      XCTAssertEqual(whole["truncated"] as? Bool, false, "\(size.name): the source is read whole: \(whole)")
      try await ui.click("#source-window-next")
      try await ui.waitUntil("document.querySelector('.source-line[data-line=\"1001\"]') && \(settled) && document.querySelectorAll('#source-code .syntax-string').length > 0",
        "\(size.name): the window after line 1,000 lost its colors")
      let rowHeight = (try await ui.value("document.querySelector('#source-code .source-line').getBoundingClientRect().height") as? NSNumber)?.doubleValue ?? 0
      XCTAssertEqual(rowHeight, 18, "\(size.name): Sources rows use the editor's 18 px line height")
      try await assertLayout(ui, "#screen-sources", "\(size.name) pretty-printed later window")
      try await ui.screenshot("sources-pretty-printed-later-\(size.name)")
      try await ui.key(3, "f", modifiers: [.command])
      try await ui.waitUntil("document.activeElement?.id === 'source-search'", "\(size.name): Cmd+F did not focus Find")
      try await ui.key(5, "g", modifiers: [.control])
      try await ui.waitUntil("!document.querySelector('#source-window').hidden && document.activeElement?.id === 'source-window-line'",
        "\(size.name): Ctrl+G did not open Go to line")
      try await ui.screenshot("sources-go-to-line-\(size.name)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-window').hidden", "\(size.name): Escape did not close Go to line")
      try await ui.click("#source-pretty")
      try await ui.waitUntil("document.querySelector('#source-pretty').getAttribute('aria-pressed') === 'false' && document.querySelectorAll('.source-line').length === 1 && \(settled)",
        "\(size.name): Show original did not show the captured line")
      try await assertLayout(ui, "#screen-sources", "\(size.name) original one-line source map")
      try await ui.screenshot("sources-original-line-\(size.name)")
    }
  }

  // A captured dispatcher draws as a block graph with its limits on screen, and
  // the keyboard moves through blocks and reveals the linear view.
  @MainActor
  func test25BlockGraphInSources() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"340\"]")
      try await ui.waitUntil("!document.querySelector('#source-graph').hidden", "Graph is offered for a captured WASM artifact")
      try await ui.click("#source-graph")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('blocks')", timeout: 30, "the block graph did not finish laying out")
      let opening = try await ui.value("document.querySelector('#source-graph-host .block-graph-stats').textContent") as? String ?? ""
      XCTAssertTrue(opening.contains("largest function"), "\(size.name): Graph says why it opened on this function: \(opening)")
      // The stage's ResizeObserver sizes the canvas in the next rendering
      // update, before it paints, so layout is measured as it is first shown.
      try await ui.settle()
      let evidence = try await ui.value("document.querySelector('#source-graph-host .block-graph-evidence').textContent") as? String ?? ""
      XCTAssertEqual(evidence, "declared", "\(size.name): the header says declared")
      let limits = try await ui.value("(() => { const box = document.querySelector('#source-graph-host .block-graph-limits'); const rect = box.getBoundingClientRect(); return {text: box.textContent, w: rect.width, right: rect.right, windowWidth: innerWidth}; })()") as? [String: Any] ?? [:]
      XCTAssertTrue((limits["text"] as? String ?? "").contains("not a proof"), "\(size.name): the limit stays on screen: \(limits)")
      XCTAssertGreaterThan(limits["w"] as? Double ?? 0, 40, "\(size.name): limits are not clipped away: \(limits)")
      XCTAssertLessThanOrEqual(limits["right"] as? Double ?? 0, limits["windowWidth"] as? Double ?? 0, "\(size.name): limits stay on screen: \(limits)")
      let view = try await ui.value("(() => { const q = s => document.querySelector(s), box = e => e.getBoundingClientRect(); const stage = box(q('#source-graph-host .block-graph-stage')), mini = box(q('#source-graph-host .block-graph-minimap')), foot = box(q('#source-graph-host .block-graph-foot')); return {zoom: parseInt(q('#source-graph-host .block-graph-zoom').textContent, 10), stageHeight: stage.height, miniInside: mini.width > 0 && mini.left >= stage.left && mini.right <= stage.right + 1 && mini.bottom <= stage.bottom + 1, footHeight: foot.height, textWindow: getComputedStyle(q('#source-window')).display}; })()") as? [String: Any] ?? [:]
      XCTAssertGreaterThanOrEqual(view["zoom"] as? Int ?? 0, 90, "\(size.name): the graph opens at a readable zoom: \(view)")
      XCTAssertEqual(view["miniInside"] as? Bool, true, "\(size.name): the minimap is visible inside the stage: \(view)")
      XCTAssertLessThanOrEqual(view["footHeight"] as? Double ?? 99, 30, "\(size.name): the limits footer is one line: \(view)")
      XCTAssertEqual(view["textWindow"] as? String, "none", "\(size.name): text-window rows are hidden in Graph mode: \(view)")
      XCTAssertGreaterThanOrEqual(view["stageHeight"] as? Double ?? 0, 200, "\(size.name): the graph gets most of the height: \(view)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) block graph")
      try await assertInert(ui, "\(size.name) block graph")
      try await ui.screenshot("block-graph-\(size.name)")
      try await ui.click("#source-graph-host .block-graph-canvas")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-selection')?.textContent ?? '').includes('loc_')", "arrow keys select a block")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "Enter reveals the block offset in the linear view")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("block-graph-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      try await ui.click("#source-graph")
      // A click on the hex rows selects a byte, and Graph then opens on the
      // function that holds it.
      try await ui.waitUntil("document.querySelector('#source-graph-host').hidden", "\(size.name): Graph did not close")
      let row = try await ui.value("""
        fetch('/api/wasm/functions?artifact_id=340').then(response => response.json()).then(index => {
          const [, start, end] = index.functions.reduce((best, next) => (next[2] - next[1] > best[2] - best[1] ? next : best));
          return Math.min(Math.ceil(start / 16), Math.floor((end - 1) / 16)); })
        """) as? Int ?? -1
      try await ui.click("#source-code [data-local-line=\"\(row)\"] .source-text")
      try await ui.click("#source-graph")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('holds byte 0x')", timeout: 30, "\(size.name): Graph did not open on the selected byte's function")
      let held = try await ui.json("""
        fetch('/api/wasm/functions?artifact_id=340').then(response => response.json()).then(index => {
          const stats = document.querySelector('#source-graph-host .block-graph-stats').textContent, byte = Number(/holds byte (0x[0-9a-f]+)/.exec(stats)?.[1]);
          const holding = index.functions.find(([, start, end]) => byte >= start && byte < end)?.[0] ?? -1;
          return {stats, byte, row: Math.floor(byte / 16), named: `${document.querySelector('#source-graph-host .block-graph-title').textContent} ${stats}`.includes(`func ${holding}`)}; })
        """)
      XCTAssertEqual(held["row"] as? Int, row, "\(size.name): the byte is in the row that was clicked: \(held)")
      XCTAssertEqual(held["named"] as? Bool, true, "\(size.name): the drawn function holds the byte: \(held)")
      try await ui.screenshot("block-graph-selected-byte-\(size.name)")
      try await ui.click("#source-graph")
    }
  }

  // The block graph shapes of artifacts 341 to 345, cold at each size: the
  // time from the native click on Graph to the frame after the first drawing
  // (decode, transfer, layout and draw), and frames while Shift+Arrow pans at
  // the opening zoom and fitted whole. Each pan frame counts the edges the
  // graph strokes: segments, length and dash periods, and the length beyond
  // the view grown by its own size on each side. A canvas dashes a whole path
  // before it clips, so the graph adds only an edge's runs near the view, and
  // a frame that strokes more than a pixel beyond the grown view fails. The
  // counts follow the drawing, not the machine. The interval between frames
  // and the time a frame spent before this test's callback, which is the
  // graph's draw, are printed with the counts as RENDERED_UI_GRAPH lines and
  // never fail: on a display without a GPU, as on a CI host, raster stalls set
  // them and change from one second to the next. Then Shift+Arrow pushes the
  // fitted view far past the bottom right, where it must stop on the drawing.
  @MainActor
  func test25bBlockGraphShapes() async throws {
    let shapes = [("341", "ladder"), ("342", "dispatch256"), ("343", "loops"), ("344", "exceptions"), ("345", "large")]
    for size in windowSizes + [("wide", 1440, 900)] {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      for (id, name) in shapes {
        let context = "\(size.name) \(name)"
        try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(id)\"]")
        try await ui.waitUntil("!document.querySelector('#source-graph').hidden && document.querySelector('#source-graph').getAttribute('aria-pressed') !== 'true'", "\(context): Graph is offered and closed")
        _ = try await ui.value("""
          (() => { const host = document.querySelector('#source-graph-host'); window.__rebGraphPaint = null;
            document.querySelector('#source-graph').addEventListener('click', () => {
              const started = performance.now();
              const ready = () => host.querySelector('.block-graph-state').hidden && (host.querySelector('.block-graph-stats')?.textContent ?? '').includes('blocks');
              const poll = () => requestAnimationFrame(() => {
                if (!ready()) { if (performance.now() - started < 60000) poll(); return; }
                requestAnimationFrame(() => { window.__rebGraphPaint = performance.now() - started; });
              });
              poll();
            }, {capture: true, once: true});
            return true; })()
          """)
        try await ui.click("#source-graph")
        try await ui.waitUntil("typeof window.__rebGraphPaint === 'number'", timeout: 60, "\(context): the graph did not draw")
        let paint = try await ui.value("window.__rebGraphPaint") as? Double ?? -1
        let stats = try await ui.value("document.querySelector('#source-graph-host .block-graph-stats').textContent") as? String ?? ""
        let error = try await ui.value("document.querySelector('#source-graph-host .block-graph-state').dataset.kind") as? String ?? ""
        XCTAssertNotEqual(error, "error", "\(context): the graph drew without an error")
        if name == "exceptions" {
          let key = try await ui.value("document.querySelector('#source-graph-host .block-graph-legend').textContent") as? String ?? ""
          XCTAssertTrue(key.contains("exception") && key.contains("unresolved"), "\(context): the key names exception and unresolved edges: \(key)")
        }
        try await assertLayout(ui, "#screen-sources", context)
        try await assertInert(ui, context)
        try await ui.screenshot("block-graph-\(name)-\(size.name)")
        var frames: [String: Any] = [:]
        for view in ["open", "fit"] {
          if view == "fit" {
            _ = try await ui.value("document.querySelector('#source-graph-host .block-graph-canvas').dispatchEvent(new KeyboardEvent('keydown', {key: '0', bubbles: true, cancelable: true}))")
            try await ui.settle()
            // Fit leaves the overlays clear: under the overview cue and the
            // minimap the graph's canvas holds only its background. The CSS
            // pixel at each side is skipped, where a card that ends on the
            // clear area's edge may antialias.
            let covered = try await ui.json("""
              (() => { const host = document.querySelector('#source-graph-host'), canvas = host.querySelector('.block-graph-canvas'), box = canvas.getBoundingClientRect();
                const sx = canvas.width / box.width, sy = canvas.height / box.height, context = canvas.getContext('2d');
                const drawn = selector => { const element = host.querySelector(selector); if (!element || element.hidden) return -1;
                  const r = element.getBoundingClientRect(), x = Math.max(0, Math.ceil((r.left - box.left + 1) * sx)), y = Math.max(0, Math.ceil((r.top - box.top + 1) * sy));
                  const w = Math.min(canvas.width, Math.floor((r.right - box.left - 1) * sx)) - x, h = Math.min(canvas.height, Math.floor((r.bottom - box.top - 1) * sy)) - y;
                  if (w <= 0 || h <= 0) return -1;
                  const data = context.getImageData(x, y, w, h).data; let other = 0;
                  for (let i = 4; i < data.length; i += 4) if (data[i] !== data[0] || data[i + 1] !== data[1] || data[i + 2] !== data[2]) other += 1;
                  return other; };
                return {cue: drawn('.block-graph-lod'), minimap: drawn('.block-graph-minimap')}; })()
              """)
            XCTAssertLessThanOrEqual(covered["cue"] as? Int ?? 1, 0, "\(context): Fit draws nothing under the overview cue: \(covered)")
            XCTAssertLessThanOrEqual(covered["minimap"] as? Int ?? 1, 0, "\(context): Fit draws nothing under the minimap: \(covered)")
            try await assertLayout(ui, "#screen-sources", "\(context) fitted")
            try await ui.screenshot("block-graph-\(name)-fit-\(size.name)")
          }
          // Shift+Arrow is dispatched once a frame, after this callback asks
          // for the next one, so the graph draws each pan first in the next
          // frame. It steps right, down, left and up in turn, so every frame
          // draws a new view and none reaches the edge a pan stops at. Each
          // Path2D keeps the points it is given, and a stroke of one on the
          // graph's canvas is measured in device pixels under the transform
          // and dash it is laid with, then reported in CSS pixels. An arcTo
          // is counted as a line to its corner. A frame's work is what was
          // stroked since the callback before it.
          let result = try await ui.json("""
            (async () => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas'), context = canvas.getContext('2d');
              const press = key => canvas.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey: true, bubbles: true, cancelable: true}));
              const zoom = document.querySelector('#source-graph-host .block-graph-zoom').textContent, intervals = [], draws = [], works = [];
              const path = Path2D.prototype, own = {moveTo: path.moveTo, lineTo: path.lineTo, arcTo: path.arcTo}, points = new WeakMap();
              const keep = (name, line) => function (...args) { let list = points.get(this); if (!list) points.set(this, list = []); list.push(line, args[0], args[1]); return own[name].apply(this, args); };
              let work = null;
              const w = canvas.width, h = canvas.height, ratio = w / canvas.getBoundingClientRect().width;
              const measure = (list, {a, d, e, f}, dash) => {
                const period = dash.reduce((sum, part) => sum + part, 0) * (dash.length % 2 ? 2 : 1) * Math.abs(a);
                let x = 0, y = 0;
                for (let i = 0; i < list.length; i += 3) {
                  const nx = a * list[i + 1] + e, ny = d * list[i + 2] + f;
                  if (list[i]) {
                    // The part inside the grown view, from -w to 2w and -h to 2h.
                    const dx = nx - x, dy = ny - y, length = Math.hypot(dx, dy);
                    let t0 = 0, t1 = 1;
                    for (const [p, q] of [[-dx, x + w], [dx, 2 * w - x], [-dy, y + h], [dy, 2 * h - y]]) {
                      if (p === 0) { if (q < 0) t1 = -1; } else if (p < 0) t0 = Math.max(t0, q / p); else t1 = Math.min(t1, q / p);
                    }
                    work.segments += 1; work.length += length / ratio; work.beyond += length * (1 - Math.max(0, t1 - t0)) / ratio;
                    if (period) work.periods += length / period;
                  }
                  x = nx; y = ny;
                }
              };
              path.moveTo = keep('moveTo', 0); path.lineTo = keep('lineTo', 1); path.arcTo = keep('arcTo', 1);
              context.stroke = function (shape) {
                if (work && shape instanceof Path2D) measure(points.get(shape) ?? [], this.getTransform(), this.getLineDash());
                return CanvasRenderingContext2D.prototype.stroke.apply(this, arguments);
              };
              try {
                await new Promise(done => { let last = 0, count = 0;
                  const tick = now => { if (last) { intervals.push(now - last); draws.push(performance.now() - now); works.push(work); } last = now;
                    work = {segments: 0, length: 0, periods: 0, beyond: 0};
                    if (count++ === 90) { done(); return; } press(['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp'][count % 4]); requestAnimationFrame(tick); };
                  requestAnimationFrame(tick); });
              } finally { work = null; Object.assign(path, own); delete context.stroke; }
              const stats = list => { list.sort((a, b) => a - b); return {p50: Math.round(list[list.length >> 1]), p95: Math.round(list[Math.floor(list.length * 0.95)]), max: Math.round(list[list.length - 1])}; };
              const median = key => stats(works.map(item => item[key])).p50;
              return {zoom, interval: stats(intervals), draw: stats(draws),
                strokes: {segments: median('segments'), lengthPx: median('length'), dashPeriods: median('periods'), beyondPx: Math.ceil(Math.max(...works.map(item => item.beyond)))}}; })()
            """)
          frames[view] = result
          let strokes = result["strokes"] as? [String: Any] ?? [:]
          XCTAssertGreaterThan(strokes["segments"] as? Double ?? 0, 0, "\(context) \(view): the pan frames stroked edges, so their work was counted: \(result)")
          XCTAssertLessThanOrEqual(strokes["beyondPx"] as? Double ?? .infinity, 1, "\(context) \(view): a pan frame stroked edges beyond the view grown by its own size, work a canvas dashes before it clips: \(result)")
        }
        print("RENDERED_UI_GRAPH \(size.name) \(name) firstPaintMs=\(Int(paint)) stats=\(String(reflecting: stats)) frames=\(frames)")
        // Fitted whole, Shift+Arrow far past the bottom right stops on the
        // drawing: the canvas holds more than its background.
        _ = try await ui.value("""
          (() => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas');
            for (const key of ['ArrowRight', 'ArrowDown']) for (let i = 0; i < 400; i += 1) canvas.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey: true, bubbles: true, cancelable: true}));
            return true; })()
          """)
        try await ui.settle()
        let colors = try await ui.value("""
          (() => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas'), data = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data, seen = new Set();
            for (let i = 0; i < data.length && seen.size < 2; i += 4) seen.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
            return seen.size; })()
          """) as? Int ?? 0
        XCTAssertGreaterThan(colors, 1, "\(context): a pan far past the drawing left the canvas blank")
        if name == "dispatch256" { try await assertEdgeKey(ui, context) }
        try await ui.click("#source-graph")
      }
    }
  }

  // The footer's key names the edge kinds drawn, here the loop's table edges,
  // beside the graph and linear divider. Where the footer is too narrow to
  // show it inline, Space on Key opens it whole and Escape returns a visible
  // focus ring to Key, clear of the divider. A short window opens the graph
  // without Linear; it is shown for the check and hidden again, so the
  // shapes after this one draw as before.
  @MainActor
  private func assertEdgeKey(_ ui: Harness, _ context: String) async throws {
    let linearHidden = try await ui.value("document.querySelector('.sources-editor').hasAttribute('data-graph-linear-hidden')") as? Bool == true
    if linearHidden { try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear") }
    try await ui.waitUntil("!document.querySelector('#pane-divider-source-graph').hidden", "\(context): the graph and linear split has no divider")
    let kinds = try await ui.value("document.querySelector('#source-graph-host .block-graph-legend').textContent") as? String ?? ""
    XCTAssertTrue(kinds.contains("table"), "\(context): the key names table edges: \(kinds)")
    let key = "#source-graph-host .block-graph-key-toggle"
    if try await ui.value("getComputedStyle(document.querySelector('\(key)')).display === 'none'") as? Bool == true {
      try await assertFullyVisible(ui, "#source-graph-host .block-graph-legend", "\(context) inline edge key")
    } else {
      _ = try await ui.value("(document.querySelector('\(key)').focus(), 1)")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('\(key)').getAttribute('aria-expanded') === 'true'", "\(context): Space did not open the edge key")
      try await assertFullyVisible(ui, "#source-graph-host .block-graph-foot[data-key-open] > .block-graph-legend", "\(context) edge key")
      try await ui.screenshot("block-graph-edge-key-\(context.replacingOccurrences(of: " ", with: "-"))")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('\(key)').getAttribute('aria-expanded') === 'false' && document.activeElement === document.querySelector('\(key)')",
        "\(context): Escape did not close the edge key onto Key")
      let keyFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(keyFocus["focusVisible"] as? Bool, true, "\(context): Key shows keyboard focus: \(keyFocus)")
      XCTAssertNotEqual(keyFocus["indicator"] as? String, "none", "\(context): Key draws a focus ring: \(keyFocus)")
    }
    try await assertGraphDividerClear(ui, "\(context) Key beside the divider")
    if linearHidden { try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear") }
  }

  // Real-size sources in the packaged app: a 24 MB bundle and a 57 MB module
  // (artifacts 950 and 951, present only when REB_RENDERED_UI_LARGE_SOURCES
  // names their directory). Prints how long each view takes to show its first
  // answer, and resident memory after it.
  @MainActor
  func test43LargeSourcesOpenWhole() async throws {
    let ui = try await prepare(windowSizes[0])
    try await show(ui, "sources")
    // The catalog loads after the screen opens; decide only once it has.
    try await ui.waitUntil("state.artifacts.length > 0", "the artifact catalog did not load")
    guard try await ui.value("state.artifacts.some(artifact => artifact.artifact_id === '951')") as? Bool == true else {
      throw XCTSkip("Set REB_RENDERED_UI_LARGE_SOURCES to a directory with bundle.js and module.wasm")
    }
    var timings: [String] = []
    func timed(_ label: String, _ step: () async throws -> Void) async throws {
      let start = Date()
      try await step()
      let seconds = Date().timeIntervalSince(start)
      let rss = try memorySample(ui, label)
      timings.append(String(format: "%@ %.2f s web=%d MiB backend=%d MiB", label, seconds, (rss["web"] ?? 0) / 1024, (rss["backend"] ?? 0) / 1024))
    }
    let artifact = { (id: String) in "state.artifacts.find(artifact => artifact.artifact_id === '\(id)')" }
    try await timed("open 24 MB bundle") {
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"950\"]", containing: "bundle")
      try await ui.waitUntil("\(artifact("950"))?.contentVerified === true && document.querySelectorAll('#source-code .source-line').length > 0",
        timeout: 300, "the bundle did not open whole")
    }
    let bytes = try await ui.value("\(artifact("950")).byte_size") as? Int ?? 0
    XCTAssertGreaterThan(bytes, 20 << 20, "the bundle is real-size: \(bytes) bytes")
    try await ui.screenshot("large-sources-bundle")
    try await timed("find every function in the bundle") {
      _ = try await ui.value("(() => { const input = document.querySelector('#source-search'); input.value = 'function'; input.dispatchEvent(new Event('input', {bubbles: true})); return true; })()")
      try await ui.waitUntil("/^[0-9,]+ of [0-9,]+ matches/.test(document.querySelector('#source-position').textContent) && !/[+]|finding/.test(document.querySelector('#source-position').textContent)",
        timeout: 300, "Find did not count the whole bundle")
    }
    let found = try await ui.value("document.querySelector('#source-position').textContent") as? String ?? ""
    try await ui.screenshot("large-sources-bundle-find")
    try await timed("open 57 MB module as hex") {
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"951\"]", containing: "module")
      try await ui.waitUntil("\(artifact("951"))?.contentVerified === true && document.querySelectorAll('#source-code .source-line').length > 0",
        timeout: 300, "the module did not open whole")
    }
    try await ui.screenshot("large-sources-module-hex")
    try await timed("first Inspect window of the module") {
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(state.sourceEditorView?.view?.wasm?.rows ?? []).length > 0", timeout: 300, "the first Inspect window did not load")
    }
    try await ui.screenshot("large-sources-module-inspect")
    print("RENDERED_UI_LARGE_SOURCES find=\(found)\n" + timings.map { "RENDERED_UI_LARGE_SOURCES \($0)" }.joined(separator: "\n"))
  }

  // Resident size of this view's WebContent process, from ps. It is a noisy
  // whole-process figure, reported beside the bounded allocations it contains.
  @MainActor
  private func webContentResidentKilobytes(_ ui: Harness) -> Int {
    guard let pid = ui.webView.value(forKey: "_webProcessIdentifier") as? Int32, pid > 0 else { return -1 }
    let process = Process()
    let pipe = Pipe()
    process.executableURL = URL(fileURLWithPath: "/bin/ps")
    process.arguments = ["-o", "rss=", "-p", String(pid)]
    process.standardOutput = pipe
    guard (try? process.run()) != nil else { return -1 }
    process.waitUntilExit()
    let text = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    return Int(text.trimmingCharacters(in: .whitespacesAndNewlines)) ?? -1
  }

  // The Sources Map paints one canvas for a whole artifact: a segmented mode
  // control, hover and keyboard cells, a thin summary, and the hex row it opens.
  @MainActor
  func test24SourcesMap() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "map-module")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('00000000')", "the fixture module did not open as hex")
      let idleRSS = webContentResidentKilobytes(ui)
      try await clickSourceTool(ui, "#source-map")
      try await ui.waitUntil("!document.querySelector('.map-body').hidden && document.querySelector('.map-canvas').width > 0", timeout: 90, "the map did not load")
      let side = try await ui.value("document.querySelector('.map-canvas').width") as? Int ?? 0
      let openRSS = webContentResidentKilobytes(ui)
      let pressed = try await ui.value("document.querySelector('#source-map').getAttribute('aria-pressed')") as? String
      XCTAssertEqual(pressed, "true")
      let codeHidden = try await ui.value("document.querySelector('#source-code-wrap').hidden") as? Bool
      XCTAssertEqual(codeHidden, true, "\(size.name): the map replaces the code view")
      let stats = try await ui.value("document.querySelector('.map-stats').innerText") as? String ?? ""
      XCTAssertTrue(stats.contains("Hilbert \(side)×\(side)"), "\(size.name): the header states the grid: \(stats)")
      XCTAssertTrue(stats.contains("per cell"), "\(size.name): the header states the cell size: \(stats)")
      let summary = try await ui.value("document.querySelector('.map-summary').textContent") as? String ?? ""
      XCTAssertTrue(summary.contains("≥ 7.0"), "\(size.name): the threshold is stated: \(summary)")
      XCTAssertTrue(summary.contains("Segments"), "\(size.name): data segments are counted: \(summary)")
      let body = try await ui.value("document.querySelector('#source-map-view').innerText") as? String ?? ""
      for word in ["packed", "Packed", "encrypted", "Encrypted"] {
        XCTAssertFalse(body.contains(word), "\(size.name): the map draws no conclusion about \(word)")
      }
      let square = try await ui.json("(() => { const box = document.querySelector('.map-canvas').getBoundingClientRect(); return {width: box.width, height: box.height}; })()")
      XCTAssertEqual(square["width"] as? Double ?? 0, square["height"] as? Double ?? -1, accuracy: 1, "\(size.name): the map is square: \(square)")
      XCTAssertGreaterThan(square["width"] as? Double ?? 0, 150, "\(size.name): the map stays readable: \(square)")
      // The square and its legend sit inside the view, not clipped by it.
      try await assertFullyVisible(ui, ".map-frame", "\(size.name) map square")
      try await assertFullyVisible(ui, ".map-ramp", "\(size.name) map legend")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map")
      try await assertInert(ui, "\(size.name) sources map")
      try await ui.screenshot("sources-map-entropy-\(size.name)")

      try await ui.click(".map-modes [data-map-mode='kind']")
      try await ui.waitUntil("document.querySelector(\".map-modes [data-map-mode='kind']\").getAttribute('aria-pressed') === 'true' && !document.querySelector('.map-kind-legend').hidden", "kind mode did not apply")
      let legend = try await ui.value("document.querySelector('.map-kind-legend').textContent") as? String ?? ""
      XCTAssertTrue(legend.contains("data"), "\(size.name): the legend names present kinds: \(legend)")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map kind")
      try await ui.screenshot("sources-map-kind-\(size.name)")
      try await ui.click(".map-modes [data-map-mode='entropy']")

      _ = try await ui.value("document.documentElement.dataset.theme = 'light'")
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "light theme did not apply")
      try await ui.screenshot("sources-map-light-\(size.name)")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map light")
      _ = try await ui.value("document.documentElement.dataset.theme = 'dark'")

      _ = try await ui.value("document.querySelector('.map-canvas').focus()")
      let before = try await ui.value("document.querySelector('.map-cell-focus').hidden") as? Bool
      try await ui.key(124, "\u{F703}") // Right arrow moves the visible focused cell.
      try await ui.waitUntil("!document.querySelector('.map-cell-focus').hidden", "the keyboard cell did not appear (was hidden: \(String(describing: before)))")
      let announced = try await ui.value("document.querySelector('#source-map-view .map-announce').textContent") as? String ?? ""
      XCTAssertTrue(announced.contains("entropy"), "\(size.name): the focused cell is announced: \(announced)")
      try await ui.screenshot("sources-map-focus-\(size.name)")
      try await ui.key(36, "\r") // Enter opens the bytes.
      try await ui.waitUntil("document.querySelector('#source-map-view').hidden && !document.querySelector('#source-code-wrap').hidden", "Enter did not open the bytes")
      let position = try await ui.value("document.querySelector('#source-position').innerText") as? String ?? ""
      XCTAssertTrue(position.contains("hex row"), "\(size.name): Sources lands at the byte: \(position)")
      let releasedWidth = try await ui.value("document.querySelector('.map-canvas').width") as? Int
      XCTAssertEqual(releasedWidth, 0, "\(size.name): the bitmap is released")
      print("RENDERED_UI_MAP_RSS \(size.name) idle_kb=\(idleRSS) open_kb=\(openRSS) released_kb=\(webContentResidentKilobytes(ui)) side=\(side)")
    }
  }

  // Narrowing the window with a Wasm module open keeps Inspect, Graph, Map and
  // More on one toolbar row that the code view never covers; widening it back
  // leaves no blank band. The toolbar's grid row once kept its old height after
  // a width change, so a wrapped second row slid under the code.
  @MainActor
  func test24bSourcesToolbarAfterResize() async throws {
    let ui = try await prepare(windowSizes[0])
    try await show(ui, "sources")
    try await ui.click("#source-tree [role=treeitem]", containing: "map-module")
    try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('00000000')", "the fixture module did not open as hex")
    let measure = """
      (() => {
        const bar = document.querySelector('.source-editor-toolbar'), menu = document.querySelector('.source-more-menu');
        const top = bar.getBoundingClientRect().top;
        const rows = [...bar.querySelectorAll(':scope > *')].filter(c => c.getClientRects().length && getComputedStyle(c).position !== 'absolute');
        const tools = ['#source-wasm', '#source-graph', '#source-map', '#source-more'].map(s => document.querySelector(s)).filter(t => !menu.contains(t));
        return {height: bar.getBoundingClientRect().height, content: Math.max(...rows.map(c => c.getBoundingClientRect().bottom)) - top,
          rowTops: new Set(tools.map(t => Math.round(t.getBoundingClientRect().top))).size};
      })()
      """
    for (step, size) in [("narrowed", windowSizes[1]), ("widened", windowSizes[0])] {
      try await ui.resize(width: size.width, height: size.height)
      let toolbar = try await ui.json(measure)
      XCTAssertEqual(toolbar["rowTops"] as? Int, 1, "\(step): the toolbar commands share one row: \(toolbar)")
      // The row holds its content and 4 px of padding plus the 1 px border, nothing more.
      let spare = (toolbar["height"] as? Double ?? 0) - (toolbar["content"] as? Double ?? 0)
      XCTAssertEqual(spare, 5, accuracy: 2, "\(step): the toolbar row matches its content: \(toolbar)")
      try await assertLayout(ui, "#screen-sources", "\(step) sources toolbar with a Wasm module")
      try await ui.screenshot("sources-toolbar-wasm-\(step)")
    }
  }
}
