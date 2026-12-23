import XCTest

extension OriginTraceRenderedUITests {
  // Run offline: the dialog names the local sandbox above every field, sends
  // nothing before the confirmation, and shows a stubbed import's trap, then a
  // return, with captured export names kept as text.
  @MainActor
  func test42RunOfflineInSources() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "offline-runner.wasm")
      try await ui.waitUntil("document.querySelector('#source-run-offline')?.hidden === false", "Run offline is offered for a captured WASM artifact")
      try await ui.click("#source-more > summary")
      try await ui.click("#source-run-offline")
      try await ui.waitUntil("document.querySelector('.wasm-run-dialog')?.open === true && document.querySelectorAll('.wasm-run-dialog option').length === 2", "the dialog lists the module's two functions")
      let opened = try await ui.json("""
        (() => { const d = document.querySelector('.wasm-run-dialog'), run = [...d.querySelectorAll('button')].find(b => b.textContent === 'Run');
          return {banner: d.querySelector('.wasm-run-banner').textContent, first: d.querySelector('.wasm-run-banner') === d.querySelector('form').children[1],
            options: [...d.querySelectorAll('option')].map(o => o.textContent), runDisabled: run.disabled}; })()
        """)
      XCTAssertTrue((opened["banner"] as? String ?? "").contains("local sandbox"), "\(size.name): the sandbox is named: \(opened)")
      XCTAssertEqual(opened["first"] as? Bool, true, "\(size.name): the banner sits above every field")
      XCTAssertEqual(opened["options"] as? [String], ["add (func 1)", "stamp<b> (func 2)"], "\(size.name): export names stay text")
      XCTAssertEqual(opened["runDisabled"] as? Bool, true, "\(size.name): Run waits for the confirmation")
      try await assertLayout(ui, ".wasm-run-dialog", "\(size.name) run offline dialog")
      try await ui.screenshot("run-offline-dialog-\(size.name)")
      try await runOfflineLightScreenshot(ui, "run-offline-dialog-light-\(size.name)")
      _ = try await ui.value("""
        (() => { const d = document.querySelector('.wasm-run-dialog'); d.querySelector('select').value = '2';
          const args = [...d.querySelectorAll('.wasm-run-field')].find(f => f.querySelector('.wasm-run-label').textContent === 'Arguments').querySelector('input');
          args.value = 'i32 1, i32 2'; return true; })()
        """)
      try await ui.click(".wasm-run-confirm input")
      try await ui.click(".wasm-run-actions button", containing: "Run")
      try await ui.waitUntil("(document.querySelector('.wasm-run-outcome')?.textContent ?? '').includes('Import trapped')", timeout: 30, "an unstubbed import traps")
      let trapped = try await ui.value("document.querySelector('.wasm-run-output').textContent") as? String ?? ""
      XCTAssertTrue(trapped.contains("env.now (func 0)") && trapped.contains("trapped (no stub value)"), "\(size.name): the import call is recorded: \(trapped)")
      try await assertRunResultVisible(ui, "\(size.name) import trap")
      _ = try await ui.value("""
        (() => { const d = document.querySelector('.wasm-run-dialog');
          const field = label => [...d.querySelectorAll('.wasm-run-field')].find(node => node.querySelector('.wasm-run-label')?.textContent === label).querySelector('input');
          d.querySelector('textarea').value = '[{"module":"env","field":"now","results":[{"type":"f64","value":"1000"}]}]';
          field('Memory writes before the call').value = '16:6869';
          field('Memory reads after the call').value = '16:2'; return true; })()
        """)
      try await ui.click(".wasm-run-actions button", containing: "Run")
      try await ui.waitUntil("(document.querySelector('.wasm-run-outcome')?.textContent ?? '').startsWith('Returned')", timeout: 30, "the stubbed run returns")
      // The read's bytes come from the run's stored memory, after the record.
      try await ui.waitUntil("(document.querySelector('.wasm-run-reads')?.textContent ?? '').includes('16:2 · read · 6869')", timeout: 30, "the read shows its stored bytes")
      let returned = try await ui.value("document.querySelector('.wasm-run-output').textContent") as? String ?? ""
      XCTAssertTrue(returned.contains("i32 1001"), "\(size.name): the result is shown: \(returned)")
      try await assertLayout(ui, ".wasm-run-dialog", "\(size.name) run offline result")
      try await assertInert(ui, "\(size.name) run offline result")
      try await assertRunResultVisible(ui, "\(size.name) stubbed return")
      try await ui.screenshot("run-offline-result-\(size.name)")
      try await runOfflineLightScreenshot(ui, "run-offline-result-light-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('.wasm-run-dialog')?.open === false", "Escape closes the dialog")
    }
  }

  // The outcome line after Run is inside the dialog's visible frame and is the
  // topmost element at its own position: the result follows the fields, so it
  // starts below the visible area until the dialog scrolls it into view.
  @MainActor
  private func assertRunResultVisible(_ ui: Harness, _ context: String,
                                      file: StaticString = #filePath, line: UInt = #line) async throws {
    let seen = try await ui.json("""
      (() => { const d = document.querySelector('.wasm-run-dialog'), o = d.querySelector('.wasm-run-outcome');
        const box = o.getBoundingClientRect(), frame = d.getBoundingClientRect();
        const hit = document.elementFromPoint(box.left + Math.min(box.width / 2, 40), box.top + box.height / 2);
        return {inside: box.height > 0 && box.top >= frame.top && box.bottom <= frame.bottom
            && box.left >= frame.left && box.right <= frame.right,
          hit: Boolean(hit && o.contains(hit)), top: box.top, bottom: box.bottom, frameTop: frame.top, frameBottom: frame.bottom}; })()
      """)
    XCTAssertEqual(seen["inside"] as? Bool, true, "\(context): the outcome is inside the dialog's visible frame: \(seen)", file: file, line: line)
    XCTAssertEqual(seen["hit"] as? Bool, true, "\(context): the outcome is not covered: \(seen)", file: file, line: line)
  }

  // The same dialog in the light theme, set the way the theme toggle sets it.
  @MainActor
  private func runOfflineLightScreenshot(_ ui: Harness, _ name: String) async throws {
    _ = try await ui.value("""
      (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null;
        document.documentElement.dataset.theme = 'light';
        await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
      """)
    try await ui.screenshot(name)
    _ = try await ui.value("""
      (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
        else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
      """)
  }

  // Library identification in Inspect: the toolchain line, constant matches
  // and the labeled count of the synthetic Rust and wasm-bindgen module (410),
  // Details by keyboard, a constant chip revealing its data segment row, and
  // the badges in the Graph's Functions menu.
  @MainActor
  func test38WasmLibraryIdentification() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "identified-module")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the identified module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(document.querySelector('#wasm-identification')?.innerText ?? '').includes('wasm-bindgen')", timeout: 30, "the identification summary did not load")
      let summary = try await ui.value("document.querySelector('#wasm-identification').innerText") as? String ?? ""
      for expected in ["Rust · high", "SHA-256 round constants 64/64", "Base64 alphabet 64/64", "8 of 9 functions labeled"] {
        XCTAssertTrue(summary.contains(expected), "\(size.name): the summary names \(expected): \(summary)")
      }
      let placement = try await ui.json("(() => { const panel = document.querySelector('#wasm-identification').getBoundingClientRect(), code = document.querySelector('#source-code-wrap').getBoundingClientRect(); return {above: panel.bottom <= code.top + 1, height: panel.height, codeHeight: code.height}; })()")
      XCTAssertEqual(placement["above"] as? Bool, true, "\(size.name): the summary sits above the listing: \(placement)")
      XCTAssertLessThanOrEqual(placement["height"] as? Double ?? 999, 140, "\(size.name): the summary stays compact: \(placement)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification")
      try await assertInert(ui, "\(size.name) wasm identification")
      try await ui.screenshot("wasm-identification-\(size.name)")
      _ = try await ui.value("(document.querySelector('#wasm-identification .wasm-id-toggle').focus(), 1)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#wasm-identification .wasm-id-details') !== null", "Enter did not open the identification details")
      let details = try await ui.value("document.querySelector('#wasm-identification .wasm-id-details').innerText") as? String ?? ""
      XCTAssertTrue(details.contains("JS glue: fetch"), "\(size.name): the fetch glue import is labeled: \(details)")
      XCTAssertTrue(details.contains("named by func 2"), "\(size.name): the table names the function that reads it: \(details)")
      let focused = try await ui.value("document.activeElement?.classList.contains('wasm-id-toggle')") as? Bool
      XCTAssertEqual(focused, true, "\(size.name): focus stays on the Details toggle")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification details")
      try await ui.screenshot("wasm-identification-details-\(size.name)")
      try await ui.click("#wasm-identification .wasm-id-chip[data-byte-offset=\"332\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('hex 982f8a42')", "the constant chip did not reveal its data segment")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("wasm-identification-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      try await ui.click("#source-graph")
      // The largest function in this module is one block: "1 block".
      try await ui.waitUntil("/\\d+ blocks?\\b/.test(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '')", timeout: 30, "the block graph did not finish laying out")
      // The stage's resize observer fits the canvas to the stage in the next
      // frame, so a layout read in between finds the canvas cut off.
      try await ui.settle()
      let hidden = try await ui.value("getComputedStyle(document.querySelector('#wasm-identification')).display") as? String
      XCTAssertEqual(hidden, "none", "\(size.name): the graph keeps the height")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification graph")
      try await ui.click("#source-graph-host .block-graph-tool", containing: "Functions")
      try await ui.waitUntil("document.querySelector('.block-graph-fn-badge') !== null", "the Functions menu shows no identification badge")
      let badges = try await ui.value("[...document.querySelectorAll('.block-graph-fn-row')].map(row => row.innerText).join(' | ')") as? String ?? ""
      XCTAssertTrue(badges.contains("alloc"), "\(size.name): the allocator export carries a badge: \(badges)")
      // The menu is a popup over the graph by design, so its own layout is
      // checked: rows, badges and sizes whole and inside the window.
      try await assertLayout(ui, ".block-graph-fn-menu", "\(size.name) wasm identification badges")
      try await assertFullyVisible(ui, ".block-graph-fn-menu", "\(size.name) functions menu")
      try await ui.screenshot("wasm-identification-badges-\(size.name)")
      try await ui.key(53, "\u{1B}")
      // A short window opens the graph without Linear; show it as a researcher
      // would, so the graph and linear split exists at both sizes.
      if try await ui.value("document.querySelector('.sources-editor').hasAttribute('data-graph-linear-hidden')") as? Bool == true {
        try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear")
      }
      try await ui.waitUntil("!document.querySelector('#pane-divider-source-graph').hidden", "\(size.name): the graph and linear split has no divider")
      try await assertGraphDividerClear(ui, "\(size.name) wasm identification divider")
      try await ui.screenshot("wasm-identification-divider-\(size.name)")
      // The key names the edge kinds a drawing has. This module's functions
      // are single blocks, so with no edge drawn the footer offers no Key
      // (test25b opens it on the interpreter loop's table edges).
      let footer = try await ui.json("(() => { const host = document.querySelector('#source-graph-host'); return {key: host.querySelector('.block-graph-key-toggle').hidden, kinds: host.querySelectorAll('.block-graph-legend .block-graph-key').length}; })()")
      XCTAssertEqual(footer["key"] as? Bool, true, "\(size.name): a drawing without edges offers no Key: \(footer)")
      XCTAssertEqual(footer["kinds"] as? Int, 0, "\(size.name): a drawing without edges names no edge kind: \(footer)")
      // Drag the divider with the pointer to the graph's minimum, where the
      // Functions menu must still open whole, and then to the linear view's
      // minimum. Home on the divider restores the default split and forgets
      // the drag, so the saved layout does not reach later tests.
      let limits = "(() => { const d = document.querySelector('#pane-divider-source-graph'); return {now: Number(d.getAttribute('aria-valuenow')), min: Number(d.getAttribute('aria-valuemin')), max: Number(d.getAttribute('aria-valuemax'))}; })()"
      for (edge, target) in [("graph", "split.top - 40"), ("linear", "Math.min(innerHeight - 2, split.bottom + 40)")] {
        let points = try await ui.json("""
          (() => { const d = document.querySelector('#pane-divider-source-graph').getBoundingClientRect(), split = document.querySelector('#source-view-split').getBoundingClientRect();
            return {x: d.left + d.width / 2, y: d.top + d.height / 2, to: \(target)}; })()
          """)
        let x = points["x"] as? Double ?? 0
        try await ui.drag(from: NSPoint(x: x, y: points["y"] as? Double ?? 0), to: NSPoint(x: x, y: points["to"] as? Double ?? 0))
        let state = try await ui.json(limits)
        // aria-valuenow is rounded and aria-valuemax floored.
        XCTAssertEqual(state["now"] as? Double ?? -10, state[edge == "graph" ? "min" : "max"] as? Double ?? 10, accuracy: 1,
          "\(size.name): the drag reached the \(edge) minimum: \(state)")
        try await assertGraphDividerClear(ui, "\(size.name) divider at the \(edge) minimum")
        try await ui.screenshot("wasm-identification-divider-\(edge)-minimum-\(size.name)")
        if edge == "graph" {
          try await ui.click("#source-graph-host .block-graph-tool", containing: "Functions")
          try await ui.waitUntil("document.querySelector('.block-graph-fn-row') !== null", "\(size.name): the Functions menu did not open at the graph minimum")
          try await assertLayout(ui, ".block-graph-fn-menu", "\(size.name) Functions menu at the graph minimum")
          try await assertFullyVisible(ui, ".block-graph-fn-menu", "\(size.name) Functions menu at the graph minimum")
          try await ui.key(53, "\u{1B}")
        }
      }
      _ = try await ui.value("(document.querySelector('#pane-divider-source-graph').focus(), 1)")
      try await ui.key(115, "\u{F729}")
      try await ui.waitUntil("!('source-graph' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}'))", "\(size.name): Home did not forget the dragged split")
      try await ui.click("#source-graph")
    }
  }

  // The Readable view of a captured Wasm function: folded lines with their
  // byte offsets, a counted raw line, a markup-shaped module name inserted as
  // text, and line selection by pointer and keyboard revealing the bytes.
  @MainActor
  func test37WasmReadableView() async throws {
    // Markup the inertness probe counts (img[src="x"]) if it became DOM.
    let researcherName = "decode_frame<img src=x>"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"400\"]")
      // A researcher name for readable_run (func 1), saved as test39 saves
      // one: the pencil on its Inspect header row, then Enter. Inspect then
      // closes so Readable opens beside the view it opened beside before.
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "\(size.name): Inspect is offered for the module")
      try await clickSourceTool(ui, "#source-wasm")
      let header = ".source-line[data-wasm-function='1']:not([data-wasm-target]):not([data-wasm-body])"
      try await ui.waitUntil("document.querySelector(\"\(header) .wasm-function-rename\") !== null", timeout: 30, "\(size.name): readable_run's header row has a rename control")
      try await ui.click("\(header) .wasm-function-rename")
      try await ui.waitUntil("document.activeElement === document.querySelector('#source-name-host input')", "\(size.name): the editor took focus")
      // Select-all then type: the name may already exist from the other size.
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type(researcherName)
      try await ui.key(36, "\r")
      try await ui.waitUntil("""
        (document.querySelector("\(header) .wasm-function-name")?.textContent === \(String(reflecting: researcherName))) &&
          document.querySelector('#source-name-host form') === null
        """, timeout: 15, "\(size.name): the header did not show the saved name")
      // An agent's comments on the function and on its branch, long enough to
      // scroll and with markup that must stay text.
      let commented = try await ui.json("""
        fetch('/api/wasm/annotations/actions', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({
          action: 'set_wasm_annotations', sha256: document.querySelector("\(header)").dataset.wasmSha, entries: [{function: 1,
            comment: 'Sums a table <img src=x>.\\n' + 'One more line about it.\\n'.repeat(8) + 'The last line.'}]})}).then(response => response.json())
        """)
      XCTAssertEqual(commented["conflicts"] as? Int, 0, "\(size.name): the comment was not saved: \(commented)")
      try await clickSourceTool(ui, "#source-wasm")
      try await ui.waitUntil("document.querySelector('#source-wasm').getAttribute('aria-pressed') === 'false'", "\(size.name): Inspect did not close")
      try await ui.waitUntil("!document.querySelector('#source-readable').hidden", "Readable is offered for a captured WASM artifact")
      try await clickSourceTool(ui, "#source-readable")
      try await ui.waitUntil("(document.querySelector('#source-readable-host .wasm-readable-lines')?.textContent ?? '').includes('loop L1 {')", timeout: 30, "the readable lines did not load")
      let view = try await ui.json("""
        (() => { const host = document.querySelector('#source-readable-host'), rows = [...host.querySelectorAll('.wasm-readable-line')];
          const text = rows.map(row => row.querySelector('.wasm-readable-text').textContent.trim());
          const title = host.querySelector('.wasm-readable-title'), analyst = host.querySelector('.wasm-readable-analyst');
          return {title: title.textContent, stats: host.querySelector('.wasm-readable-stats').textContent,
            text, raw: host.querySelectorAll('.wasm-readable-raw').length, offsets: rows.map(row => row.querySelector('.wasm-readable-offset').textContent),
            analyst: analyst && !analyst.hidden && analyst.getClientRects().length > 0 ? analyst.textContent : null,
            analystElements: analyst?.childElementCount ?? -1, besideTitle: title.nextElementSibling === analyst,
            height: host.getBoundingClientRect().height, pressed: document.querySelector('#source-readable').getAttribute('aria-pressed')}; })()
        """)
      let text = view["text"] as? [String] ?? []
      let title = view["title"] as? String ?? ""
      XCTAssertTrue(title.contains("readable_run"), "\(size.name): the export names the function: \(view)")
      XCTAssertFalse(title.contains("decode_frame"), "\(size.name): the researcher name never replaces the module's: \(view)")
      XCTAssertEqual(view["analyst"] as? String, researcherName, "\(size.name): the researcher name shows, as text: \(view)")
      XCTAssertEqual(view["analystElements"] as? Int, 0, "\(size.name): the researcher name's markup stays text: \(view)")
      XCTAssertEqual(view["besideTitle"] as? Bool, true, "\(size.name): the researcher name sits beside the module's: \(view)")
      XCTAssertFalse(text.contains { $0.contains("decode_frame") }, "\(size.name): the listing keeps the module's names: \(text)")
      XCTAssertTrue(text.contains("l1 = i32.load(p0, offset 8) + 1"), "\(size.name): the load folds into one line: \(text)")
      XCTAssertTrue(text.contains("br_if L1 (l1 < p0)"), "\(size.name): the loop branch reads with its condition: \(text)")
      XCTAssertTrue(text.contains("\"<img src=x onerror=alert(1)>\"(l1)"), "\(size.name): the module's name is quoted text: \(text)")
      XCTAssertEqual(view["raw"] as? Int, 1, "\(size.name): the code after return is one raw line: \(view)")
      XCTAssertTrue((view["stats"] as? String ?? "").contains("1 raw"), "\(size.name): the header counts the raw line: \(view)")
      XCTAssertFalse((view["offsets"] as? [String] ?? []).isEmpty, "\(size.name): lines show their byte offsets")
      XCTAssertEqual(view["pressed"] as? String, "true", "\(size.name): the Readable control shows it is on")
      XCTAssertGreaterThanOrEqual(view["height"] as? Double ?? 0, 160, "\(size.name): the readable view gets most of the height: \(view)")
      let note = try await ui.json("""
        (() => { const note = document.querySelector('#source-readable-host .wasm-readable-note'), box = note.getBoundingClientRect(),
          header = note.parentElement.getBoundingClientRect();
          return {text: note.textContent, elements: note.childElementCount, inside: box.top >= header.top && box.bottom <= header.bottom + 1 && box.right <= header.right + 1,
            height: box.height, scrolls: note.scrollHeight > note.clientHeight}; })()
        """)
      XCTAssertTrue((note["text"] as? String ?? "").hasPrefix("Sums a table <img src=x>."), "\(size.name): the comment shows as text: \(note)")
      XCTAssertEqual(note["elements"] as? Int, 0, "\(size.name): the comment's markup stays text: \(note)")
      XCTAssertEqual(note["inside"] as? Bool, true, "\(size.name): the comment stays in the header: \(note)")
      XCTAssertEqual(note["scrolls"] as? Bool, true, "\(size.name): a long comment scrolls in place: \(note)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) readable view")
      try await assertInert(ui, "\(size.name) readable view")
      try await ui.screenshot("wasm-readable-\(size.name)")
      // Choosing a line reveals its first byte in the linear view.
      try await ui.click("#source-readable-host .wasm-readable-line", containing: "br_if L1")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "choosing a line reveals its bytes")
      let chosen = try await ui.value("document.querySelector('#source-readable-host [aria-selected=true] .wasm-readable-text').textContent.trim()") as? String
      XCTAssertEqual(chosen, "br_if L1 (l1 < p0)", "\(size.name): the chosen line is selected")
      _ = try await ui.value("(document.querySelectorAll('#source-code [data-graph-reveal]').forEach(row => row.removeAttribute('data-graph-reveal')), document.querySelector('#source-readable-host .wasm-readable-lines').focus(), 1)")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("(document.querySelector('#source-readable-host [aria-selected=true]')?.textContent ?? '').includes('}')", "the down arrow moves the selection")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "Enter reveals the selected line's bytes")
      let focus = try await ui.value("getComputedStyle(document.activeElement).outlineStyle") as? String
      XCTAssertNotEqual(focus, "none", "\(size.name): the focused list shows its focus")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("wasm-readable-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      // Graph replaces Readable in the same split.
      try await clickSourceTool(ui, "#source-graph")
      try await ui.waitUntil("document.querySelector('#source-readable-host').hidden", "opening Graph closes Readable")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('shown last in Readable')", timeout: 30, "\(size.name): Graph stays on the function Readable showed")
      try await clickSourceTool(ui, "#source-graph")
      // Over Inspect, the notice, the identification summary and Trace value
      // step aside, so the function keeps the height it has over Hex.
      try await clickSourceTool(ui, "#source-wasm")
      try await ui.waitUntil("!document.querySelector('#value-flow').hidden && !document.querySelector('#wasm-identification').hidden", timeout: 30, "\(size.name): Inspect did not reopen")
      try await clickSourceTool(ui, "#source-readable")
      try await ui.waitUntil("(document.querySelector('#source-readable-host .wasm-readable-lines')?.textContent ?? '').includes('loop L1 {')", timeout: 30, "the readable lines did not load over Inspect")
      let inspected = try await ui.json("""
        (() => { const shown = selector => document.querySelector(selector).getClientRects().length > 0;
          return {height: document.querySelector('#source-readable-host').getBoundingClientRect().height,
            lines: document.querySelector('#source-readable-host .wasm-readable-lines').getBoundingClientRect().height,
            above: ['#source-limit-notice', '#wasm-identification', '#value-flow'].filter(shown)}; })()
        """)
      XCTAssertEqual(inspected["above"] as? [String], [], "\(size.name): Inspect's rows step aside for Readable: \(inspected)")
      XCTAssertGreaterThanOrEqual(inspected["height"] as? Double ?? 0, (view["height"] as? Double ?? 0) - 1, "\(size.name): Readable is as tall over Inspect as over Hex: \(inspected)")
      try await ui.screenshot("wasm-readable-inspect-\(size.name)")
      try await clickSourceTool(ui, "#source-readable")
      try await clickSourceTool(ui, "#source-wasm")
    }
  }

  // Compare with: two synthetic builds (artifacts 430 and 431) match in a
  // table with each status, the tied stubs stay ambiguous, and a function on
  // either side opens Graph on its own module.
  @MainActor
  func test40WasmModuleDiff() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"430\"]")
      try await ui.waitUntil("!document.querySelector('#source-wasm-diff').hidden", "Compare with is offered for a captured WASM artifact")
      try await ui.click("#source-more summary")
      try await ui.click("#source-wasm-diff", containing: "Compare with")
      try await ui.waitUntil("!document.querySelector('#source-diff-view').hidden && document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", timeout: 30, "the module comparison did not load")
      let table = try await ui.json("""
        (() => { const view = document.querySelector('#source-diff-view');
          return {picker: view.querySelector('.wasm-diff-picker').selectedOptions[0]?.textContent ?? '',
            summary: view.querySelector('.wasm-diff-summary').textContent,
            statuses: [...view.querySelectorAll('.wasm-diff-row')].map(row => row.dataset.status),
            ambiguous: [...view.querySelectorAll('.wasm-diff-row[data-status="ambiguous"] .wasm-diff-tie')].map(cell => cell.textContent),
            methods: [...view.querySelectorAll('.wasm-diff-method')].map(cell => cell.textContent),
            split: document.querySelector('#source-view-split').hidden}; })()
        """)
      XCTAssertTrue((table["picker"] as? String ?? "").hasPrefix("#431 "), "\(size.name): B is chosen for its similar URL: \(table)")
      XCTAssertEqual(table["statuses"] as? [String] ?? [],
        ["changed", "changed", "added", "added", "removed", "ambiguous", "ambiguous", "ambiguous", "ambiguous", "renumbered", "renumbered", "identical", "identical"], "\(size.name): \(table)")
      XCTAssertEqual(table["ambiguous"] as? [String] ?? [], ["tie 1 · 2 in B", "tie 1 · 2 in B", "tie 1 · 2 in A", "tie 1 · 2 in A"], "\(size.name): each tied stub is a row of the one tie: \(table)")
      XCTAssertTrue((table["methods"] as? [String] ?? []).contains("structure"), "\(size.name): \(table)")
      XCTAssertTrue((table["summary"] as? String ?? "").contains("2 changed"), "\(size.name): \(table)")
      XCTAssertEqual(table["split"] as? Bool, true, "\(size.name): the table replaces the code view")
      try await assertLayout(ui, "#source-diff-view", "\(size.name) module diff")
      try await assertInert(ui, "\(size.name) module diff")
      try await ui.screenshot("wasm-module-diff-\(size.name)")
      try await diffLightScreenshot(ui, "wasm-module-diff", size.name, layout: "#source-diff-view")

      try await ui.click("#source-diff-view .wasm-diff-filter", containing: "Changed")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 2", "the Changed filter did not narrow the rows")
      try await ui.click("#source-diff-view .wasm-diff-filter", containing: "All")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", "All did not restore the rows")

      // A's run export opens in Graph on A; B's digest opens in Graph on B.
      // Each target must be the element a click at its center reaches: the
      // sticky header once covered a row scrolled to the top edge.
      try await assertHitTestable(ui, "#source-diff-view .wasm-diff-fn", "run · func 4", "\(size.name) A jump")
      try await ui.click("#source-diff-view .wasm-diff-fn", containing: "run · func 4")
      try await ui.waitUntil("document.querySelector('#source-diff-view').hidden && (document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '').includes('run')", timeout: 30, "A's function did not open in Graph")
      let first = try await ui.value("document.querySelector('#source-location').textContent") as? String ?? ""
      XCTAssertTrue(first.contains("diff-build-a"), "\(size.name): A's function opens on A: \(first)")
      try await ui.click("#source-more summary")
      try await ui.click("#source-wasm-diff", containing: "Compare with")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", timeout: 30, "the comparison did not reopen")
      let top = try await ui.value("document.querySelector('#source-diff-view .wasm-diff-body').scrollTop") as? Double
      XCTAssertEqual(top, 0, "\(size.name): the reopened table starts at the top")
      try await assertHitTestable(ui, "#source-diff-view .wasm-diff-fn", "digest · func 8", "\(size.name) B jump")
      try await ui.click("#source-diff-view .wasm-diff-fn", containing: "digest · func 8")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '').includes('digest')", timeout: 30, "B's function did not open in Graph")
      let second = try await ui.value("document.querySelector('#source-location').textContent") as? String ?? ""
      XCTAssertTrue(second.contains("diff-build-b"), "\(size.name): B's function opens on B: \(second)")
      try await ui.screenshot("wasm-module-diff-jump-\(size.name)")
      try await diffLightScreenshot(ui, "wasm-module-diff-jump", size.name, layout: nil)
      try await ui.click("#source-graph")
    }
  }

  /// Reveals the first `selector` element containing `text` the way a click
  /// does, then checks that the point at its center hits it, not something
  /// drawn over it.
  @MainActor
  private func assertHitTestable(_ ui: Harness, _ selector: String, _ text: String, _ context: String,
                                 file: StaticString = #filePath, line: UInt = #line) async throws {
    _ = try await ui.reveal(selector, containing: text)
    let probe = try await ui.json("""
      (() => { const target = [...document.querySelectorAll(\(String(reflecting: selector)))].find(node => node.textContent.includes(\(String(reflecting: text))));
        const box = target.getBoundingClientRect();
        const hit = document.elementFromPoint((box.left + box.right) / 2, (box.top + box.bottom) / 2);
        return {hit: !!hit && (hit === target || target.contains(hit)), at: hit ? (hit.className || hit.tagName) : null}; })()
      """)
    XCTAssertEqual(probe["hit"] as? Bool, true, "\(context): the click target is covered: \(probe)", file: file, line: line)
  }

  /// The same state in the light theme, set the way the theme toggle sets it.
  @MainActor
  private func diffLightScreenshot(_ ui: Harness, _ name: String, _ size: String, layout: String?) async throws {
    _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
    try await Task.sleep(nanoseconds: 600_000_000)
    if let layout { try await assertLayout(ui, layout, "\(size) \(name) light") }
    try await ui.screenshot("\(name)-light-\(size)")
    _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
    try await Task.sleep(nanoseconds: 300_000_000)
  }

  // Trace value on the value-flow fixture (artifact 440): select the import
  // call row in Inspect, trace it, read the tree (seed, then sources and sinks
  // grouped by kind with exact counts), open a source's path to the seed,
  // reveal a load by keyboard, and see the slice marked in the listing.
  // Captured text stays inert.
  @MainActor
  func test41TraceValueInInspect() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"440\"]", containing: "webassembly compile")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the value-flow module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(state.sourceEditorView?.view?.wasm?.rows ?? []).some(row => row.byte_offset === 0xd0)", timeout: 30, "the inspection rows did not load")
      try await ui.waitUntil("!document.querySelector('#value-flow').hidden", "the Trace value panel follows Inspect")
      let idle = try await ui.value("document.querySelector('#value-flow-run').disabled") as? Bool
      XCTAssertEqual(idle, true, "\(size.name): nothing to trace before a row is chosen")
      // Bring the import call row into view, then pick it with the pointer.
      _ = try await ui.value("""
        (() => { const page = state.sourceEditorView.view.wasm, line = page.lineBase + page.rows.findIndex(row => row.kind === 'instruction' && row.byte_offset === 0xd0);
          moveSourceWindow(line, 0, {focus: false});
          const row = document.querySelector(`#source-code [data-local-line="${line}"]`); row.scrollIntoView({block: 'center'}); row.dataset.testTarget = '1'; return line; })()
        """)
      try await ui.click("#source-code [data-test-target] .source-text")
      try await ui.waitUntil("document.querySelector('#value-flow-target').textContent.includes('0xd0')", "the selected row became the trace target")
      try await ui.click("#value-flow-run")
      try await ui.waitUntil("document.querySelectorAll('#value-flow-list .value-flow-row').length > 10", timeout: 30, "the slice did not load")
      let status = try await ui.value("document.querySelector('#value-flow-status').textContent") as? String ?? ""
      XCTAssertTrue(status.range(of: #"\d+ joins?\b"#, options: .regularExpression) != nil && status.contains("not observed"), "\(size.name): the status names joins and static evidence: \(status)")
      let slice = try await ui.json("""
        (() => { const rows = [...document.querySelectorAll('#value-flow-list .value-flow-row')];
          const kind = rows[0]?.querySelector('.value-flow-kind');
          const sections = rows.filter(row => row.classList.contains('is-section')).map(row => row.textContent);
          return {seed: rows[0]?.innerText ?? '', seedKindWhole: Boolean(kind) && kind.getBoundingClientRect().width > 0 && kind.scrollWidth <= kind.clientWidth + 1,
            sections, groups: rows.filter(row => row.classList.contains('is-group')).length,
            sources: rows.filter(row => row.classList.contains('is-source')).length,
            marked: document.querySelectorAll('#source-code .source-line[data-value-flow]').length,
            seedMarked: document.querySelectorAll('#source-code .source-line[data-value-flow="seed"]').length}; })()
        """)
      XCTAssertTrue((slice["seed"] as? String ?? "").contains("env.send"), "\(size.name): the seed is the JavaScript crossing: \(slice)")
      XCTAssertEqual(slice["seedKindWhole"] as? Bool, true, "\(size.name): the import name is visible, not cut, at this window size: \(slice)")
      // The seed is an import call with no result: every value flows into
      // it and none out, which the status says exactly.
      let sections = slice["sections"] as? [String] ?? []
      XCTAssertTrue(sections.contains(where: { $0.contains("Comes from") }), "\(size.name): the sources section leads: \(sections)")
      XCTAssertTrue(status.range(of: #"\d+ sources · 0 sinks"#, options: .regularExpression) != nil, "\(size.name): the status counts both directions: \(status)")
      XCTAssertGreaterThanOrEqual(slice["groups"] as? Int ?? 0, 3, "\(size.name): sources are grouped by kind: \(slice)")
      XCTAssertGreaterThanOrEqual(slice["sources"] as? Int ?? 0, 5, "\(size.name): sources are listed: \(slice)")
      XCTAssertGreaterThan(slice["marked"] as? Int ?? 0, 3, "\(size.name): the slice is marked in the listing: \(slice)")
      XCTAssertEqual(slice["seedMarked"] as? Int, 1, "\(size.name): the seed row is marked: \(slice)")
      // A source's path to the seed opens in place, with its connectors named.
      try await ui.click("#value-flow-list .value-flow-row.is-source .value-flow-path")
      try await ui.waitUntil("document.querySelectorAll('#value-flow-list .value-flow-row.is-step').length > 0", timeout: 30, "the path did not load")
      let path = try await ui.json("""
        (() => { const steps = [...document.querySelectorAll('#value-flow-list .value-flow-row.is-step')];
          return {steps: steps.length, edges: steps.map(step => step.querySelector('.value-flow-edge')?.textContent ?? ''),
            last: steps.at(-1)?.querySelector('.value-flow-role')?.textContent ?? ''}; })()
        """)
      XCTAssertGreaterThan(path["steps"] as? Int ?? 0, 0, "\(size.name): a path has steps: \(path)")
      XCTAssertTrue((path["edges"] as? [String] ?? []).allSatisfy { !$0.isEmpty }, "\(size.name): every step names its edge: \(path)")
      XCTAssertEqual(path["last"] as? String, "seed", "\(size.name): the path ends at the seed: \(path)")
      let panel = try await ui.json("""
        (() => { const panel = document.querySelector('#value-flow').getBoundingClientRect(), wrap = document.querySelector('#source-code-wrap').getBoundingClientRect();
          return {panel: panel.height, listing: wrap.height, below: panel.top >= wrap.bottom - 1, divider: !document.querySelector('#pane-divider-value-flow').hidden}; })()
        """)
      XCTAssertGreaterThanOrEqual(panel["listing"] as? Double ?? 0, 72, "\(size.name): the listing keeps its rows beside the panel: \(panel)")
      XCTAssertEqual(panel["below"] as? Bool, true, "\(size.name): the panel sits under the listing: \(panel)")
      XCTAssertEqual(panel["divider"] as? Bool, true, "\(size.name): the split between listing and panel is resizable: \(panel)")
      try await assertLayout(ui, "#value-flow", "\(size.name) trace value")
      try await assertInert(ui, "\(size.name) trace value")
      try await ui.screenshot("trace-value-\(size.name)")
      // Keyboard: the first link, arrows through the tree, Enter reveals a load row.
      // Every key the tree receives is recorded, so a walk that stalls says
      // whether the keys arrived and where focus and the scroller were.
      _ = try await ui.value("""
        (() => { window.__rebTraceKeys = []; const list = document.querySelector('#value-flow-list'), scroll = document.querySelector('#value-flow-scroll');
          const where = () => `${document.activeElement?.closest('.value-flow-row')?.dataset.index ?? '-'}/${scroll.scrollTop}/${scroll.scrollHeight}`;
          list.addEventListener('keydown', event => window.__rebTraceKeys.push(`${event.key}@${where()}`), true);
          list.addEventListener('focusin', () => window.__rebTraceKeys.push(`in@${where()}`), true);
          list.addEventListener('focusout', () => window.__rebTraceKeys.push(`out@${where()}`), true);
          scroll.addEventListener('scroll', () => window.__rebTraceKeys.push(`scroll@${where()}`));
          list.querySelector('.value-flow-link').focus(); return document.activeElement?.className; })()
        """)
      for _ in 0..<60 {
        let focused = try await ui.value("document.activeElement?.textContent ?? ''") as? String ?? ""
        if focused.hasPrefix("0x7e") { break }
        try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      }
      let reached = try await ui.value("document.activeElement?.textContent ?? ''") as? String ?? ""
      let walk = try await ui.json("""
        (() => { const scroll = document.querySelector('#value-flow-scroll'), split = document.querySelector('#source-view-split');
          return {keys: window.__rebTraceKeys.slice(-40).join(' '), keyCount: window.__rebTraceKeys.length, focus: __rebUiProbe.describe(document.activeElement), documentFocused: document.hasFocus(),
            scrollTop: scroll.scrollTop, scrollClient: scroll.clientHeight, splitScrollTop: split.scrollTop, splitClient: split.clientHeight, splitScrollHeight: split.scrollHeight,
            rows: document.querySelectorAll('#value-flow-list .value-flow-row').length}; })()
        """)
      XCTAssertTrue(reached.hasPrefix("0x7e"), "\(size.name): arrow keys reach the load: \(reached) \(walk)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(() => { const line = document.activeElement?.closest?.('.source-line'); return line && state.sourceEditorView.view.wasm.row(Number(line.dataset.localLine))?.byte_offset === 0x7e; })()", "Enter reveals the load in Inspect")
      try await ui.waitUntil("document.activeElement.closest('.source-line').dataset.valueFlow === 'source'", "the revealed load is marked as a source")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("trace-value-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      // Graph owns the pane while it is open: the panel hides and the graph
      // keeps its height; closing it brings back the same trace.
      try await ui.click("#source-graph")
      try await ui.waitUntil("document.querySelector('#value-flow').hidden && document.querySelector('#source-graph-host').getBoundingClientRect().height > 120", timeout: 30, "Graph hides the panel and keeps its height")
      try await ui.click("#source-graph")
      try await ui.waitUntil("!document.querySelector('#value-flow').hidden && document.querySelectorAll('#value-flow-list .value-flow-row').length > 10", "closing Graph restores the trace")
      try await ui.click("#value-flow-clear")
      try await ui.waitUntil("document.querySelectorAll('#source-code .source-line[data-value-flow]').length === 0", "Clear removes the marks")
      // A store row offers its two operands before any trace.
      _ = try await ui.value("""
        (() => { const page = state.sourceEditorView.view.wasm, line = page.lineBase + page.rows.findIndex(row => row.kind === 'instruction' && row.byte_offset === 0x89);
          moveSourceWindow(line, 0, {focus: false});
          const row = document.querySelector(`#source-code [data-local-line="${line}"]`); row.scrollIntoView({block: 'center'}); row.dataset.testStore = '1'; return line; })()
        """)
      try await ui.click("#source-code [data-test-store] .source-text")
      try await ui.waitUntil("document.querySelector('#value-flow-operand').options.length === 3", "the store row offers operands 0 and 1")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("document.querySelector('#value-flow').hidden", "Hex hides the Trace value panel")
    }
  }

  // A Wasm function renamed once shows everywhere it appears: the Inspect
  // header and the call row that targets it, the Graph function list and
  // title. The captured identity stays visible beside it.
  @MainActor
  func test39WasmFunctionNames() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"420\"]")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "\(size.name): Inspect is offered for the module")
      try await ui.click("#source-wasm")
      let header = ".source-line[data-wasm-function='1']:not([data-wasm-target]):not([data-wasm-body])"
      try await ui.waitUntil("document.querySelector(\"\(header) .wasm-function-rename\") !== null", "\(size.name): the helper's header row has a rename control")
      try await ui.click("\(header) .wasm-function-rename")
      try await ui.waitUntil("document.activeElement === document.querySelector('#source-name-host input')", "\(size.name): the editor took focus")
      // Select-all then type: the name may already exist from the other size.
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type("encode_payload")
      try await ui.key(36, "\r")
      try await ui.waitUntil("""
        (document.querySelector("\(header) .wasm-function-name")?.textContent === 'encode_payload') &&
          document.querySelector('#source-name-host form') === null
        """, timeout: 15, "\(size.name): the header did not show the saved name")
      let listing = try await ui.json("""
        (() => { const call = document.querySelector(".source-line[data-wasm-target][data-wasm-function='1']");
          const row = document.querySelector("\(header)");
          return {captured: row.querySelector('.source-text').textContent, call: call?.querySelector('.wasm-function-target')?.textContent ?? null,
            italic: getComputedStyle(row.querySelector('.wasm-function-name')).fontStyle, focus: document.activeElement?.className ?? ''}; })()
        """)
      XCTAssertTrue((listing["captured"] as? String ?? "").contains("func 1"), "\(size.name): the captured header stays: \(listing)")
      XCTAssertEqual(listing["call"] as? String, "encode_payload", "\(size.name): the call row names its callee: \(listing)")
      XCTAssertEqual(listing["italic"] as? String, "italic", "\(size.name): a name reads as a researcher name: \(listing)")
      // F2 after a click on the call row names its callee: rows take no
      // focus, so the code view resolves the row under the cursor.
      try await ui.click(".source-line[data-wasm-target][data-wasm-function='1'] .source-text")
      try await ui.key(120, "\u{F705}", modifiers: [.function])
      try await ui.waitUntil("document.querySelector('#source-name-host input')?.getAttribute('aria-label') === 'Researcher name for func 1'",
        "\(size.name): F2 on the call row did not open the callee's editor")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-name-host form') === null", "\(size.name): Escape did not close the editor")
      try await assertLayout(ui, "#screen-sources", "\(size.name) Wasm names in Inspect")
      try await assertInert(ui, "\(size.name) Wasm names in Inspect")
      try await ui.screenshot("wasm-names-inspect-\(size.name)")
      // A name an agent saves for the import appears in the open window on the
      // next poll, without a reload.
      let agentName = "agent_log_\(size.name.filter(\.isLetter))"
      let written = try await ui.json("""
        fetch('/api/wasm/annotations/actions', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({
          action: 'set_wasm_annotations', sha256: document.querySelector("\(header)").dataset.wasmSha,
          entries: [{function: 0, name: '\(agentName)'}]})}).then(response => response.json())
        """)
      XCTAssertEqual(written["saved"] as? Int, 1, "\(size.name): the agent's name was not saved: \(written)")
      try await ui.waitUntil("""
        document.querySelector(".source-line[data-wasm-function='0']:not([data-wasm-target]) .wasm-function-name")?.textContent === '\(agentName)'
        """, timeout: 10, "\(size.name): the agent's name did not reach the open listing")
      // The Graph opens the largest body (func 2); the list shows both names.
      try await ui.click("#source-graph")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('block')", timeout: 30, "\(size.name): the graph did not lay out")
      try await ui.click("#source-graph-host .block-graph-fn-wrap button[aria-haspopup]")
      try await ui.waitUntil("document.querySelectorAll('#source-graph-host .block-graph-fn-row').length === 2", "\(size.name): the function list did not open")
      let list = try await ui.json("""
        ({rows: [...document.querySelectorAll('#source-graph-host .block-graph-fn-row')].map(row => ({name: row.querySelector('.block-graph-fn-name').textContent,
          analyst: row.querySelector('.block-graph-fn-analyst')?.textContent ?? null}))})
        """)
      let rows = list["rows"] as? [[String: Any]] ?? []
      XCTAssertEqual(rows.first?["analyst"] as? String, "encode_payload", "\(size.name): the list shows the name beside func 1: \(rows)")
      XCTAssertEqual(rows.first?["name"] as? String, "func 1", "\(size.name): the captured identity stays: \(rows)")
      // The open popover covers the graph by design, so only the popover
      // itself is checked while it is open; the host is checked once it closes.
      try await assertLayout(ui, "#source-graph-host .block-graph-fn-menu", "\(size.name) Wasm names in the function list")
      let menu = try await ui.json("""
        (() => { const box = document.querySelector('#source-graph-host .block-graph-fn-menu').getBoundingClientRect();
          return {inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight}; })()
        """)
      XCTAssertEqual(menu["inside"] as? Bool, true, "\(size.name): the function list stays in the window: \(menu)")
      try await ui.screenshot("wasm-names-function-list-\(size.name)")
      try await ui.click("#source-graph-host .block-graph-fn-row", containing: "func 1")
      try await ui.waitUntil("""
        document.querySelector('#source-graph-host .block-graph-analyst-name')?.textContent === 'encode_payload' &&
          document.querySelector('#source-graph-host .block-graph-fn-menu') === null
        """, "\(size.name): the Graph title did not show the name")
      try await assertLayout(ui, "#source-graph-host", "\(size.name) Wasm names in the Graph")
      // The Graph moves to func 2 while the last clicked Inspect row is the
      // call into func 1: F2 on the graph names the function it draws,
      // wherever the click left focus inside the editor; Escape closes it.
      try await ui.click("#source-graph-host button[aria-label='Next function']")
      try await ui.waitUntil("""
        (document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '') === 'run' &&
          (document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('block')
        """, timeout: 30, "\(size.name): the Graph did not move to func 2")
      try await ui.click("#source-graph-host .block-graph-canvas")
      // Where focus sits when F2 is pressed, so a failure names the element
      // that took the key.
      let focusAtF2 = try await ui.json("""
        (() => { const a = document.activeElement, box = document.querySelector('#source-graph-host .block-graph-canvas').getBoundingClientRect();
          const at = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
          const name = e => e ? `${e.tagName.toLowerCase()}#${e.id}.${String(e.className)}` : null;
          return {active: name(a), label: a?.getAttribute?.('aria-label') ?? null, function: a?.dataset?.wasmFunction ?? null,
            rects: a?.getClientRects?.().length ?? 0, insideHidden: Boolean(a?.closest?.('[hidden]')), atClickPoint: name(at),
            graphFunction: document.querySelector('#source-graph-host').dataset.wasmFunction ?? null}; })()
        """)
      try await ui.key(120, "\u{F705}", modifiers: [.function])
      try await ui.waitUntil("""
        document.querySelector('#source-name-host input')?.getAttribute('aria-label') === 'Researcher name for run (func 2)' &&
          document.querySelector('#source-name-host input')?.value === ''
        """, "\(size.name): F2 did not open the editor for the Graph's function; focus at F2: \(focusAtF2)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-name-host form') === null", "\(size.name): Escape did not close the editor")
      try await assertLayout(ui, "#screen-sources", "\(size.name) Wasm names in the Graph")
      try await ui.screenshot("wasm-names-graph-\(size.name)")
      try await lightScreenshot(ui, "wasm-names-graph", size.name, scope: "#screen-sources")
      try await ui.click("#source-graph")
    }
  }
}
