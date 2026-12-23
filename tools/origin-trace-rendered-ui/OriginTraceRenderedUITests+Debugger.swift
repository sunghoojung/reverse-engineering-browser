import XCTest

extension OriginTraceRenderedUITests {
  // The debugger's Observations kind menu. Its popup is an AppKit menu outside
  // the page, which the harness does not drive, so the choice is made the way
  // the menu makes it: the select's value, then its change event.
  @MainActor
  private func chooseObservationKind(_ ui: Harness, _ kind: String) async throws {
    let chosen = try await ui.value("""
      (() => { const menu = document.querySelector('#debugger-sidebar .debugger-kind-select');
        if (!menu || ![...menu.options].some(option => option.value === '\(kind)')) return false;
        menu.focus({preventScroll: true}); menu.value = '\(kind)'; menu.dispatchEvent(new Event('change', {bubbles: true})); return true; })()
      """) as? Bool
    XCTAssertEqual(chosen, true, "the Observations kind menu offers \(kind)")
  }

  // The Sources debugger sidebar (#434 phase 1) on the fixture's observation
  // records: sections from get_native_debugger, rows mounted by view, inert
  // captured names, an observed frame scoping the Sources tree, a listener
  // opening its site in Sources, keyboard focus, and both themes.
  @MainActor
  func test31DebuggerSidebar() async throws {
    let expected = try Expectations.load()
    let frameKey = ":\(expected.debuggerProcess):\(expected.debuggerFrame)"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-debugger-toggle")
      try await ui.waitUntil("document.querySelectorAll('#debugger-observations .debugger-list-row').length > 0 && document.querySelectorAll('#debugger-threads .debugger-list-row').length > 0",
        "\(size.name): the debugger sidebar did not list threads and observations")
      let opened = try await ui.json("""
        ({sections: [...document.querySelectorAll('#debugger-sidebar .debugger-section')].map(node => node.dataset.debuggerSection),
          focus: document.activeElement?.closest('summary') ? document.activeElement.closest('.debugger-section').dataset.debuggerSection : document.activeElement?.id,
          rows: document.querySelectorAll('#debugger-observations .debugger-list-row').length,
          size: Number(document.querySelector('#debugger-observations .debugger-list-row').getAttribute('aria-setsize')),
          view: Math.ceil(document.querySelector('#debugger-observations').clientHeight / 44),
          threads: [...document.querySelectorAll('#debugger-threads .debugger-list-group')].map(node => node.textContent),
          pausing: document.querySelector('#debugger-sidebar [data-debugger-native="availability"]')?.dataset.availability ?? null,
          buttons: [...document.querySelectorAll('#debugger-sidebar button')].filter(button => !button.closest('#debugger-sidebar [data-debugger-native="pausing"]'))
            .map(button => button.innerText).filter(text => /pause|resume|step|breakpoint/i.test(text)),
          details: document.querySelector('#source-sidebar').hidden})
        """)
      print("RENDERED_UI_DEBUGGER \(size.name) \(opened)")
      XCTAssertEqual(Array((opened["sections"] as? [String] ?? []).prefix(4)), ["threads", "watch-rules", "observations", "pausing"],
        "\(size.name): the phase 1 sections come first: \(opened)")
      XCTAssertEqual(opened["focus"] as? String, "threads", "\(size.name): opening focuses the first section")
      XCTAssertGreaterThanOrEqual(opened["size"] as? Int ?? 0, 100, "\(size.name): the newest page is listed: \(opened)")
      XCTAssertLessThanOrEqual(opened["rows"] as? Int ?? .max, (opened["view"] as? Int ?? 0) + 13, "\(size.name): only rows near the view mount: \(opened)")
      XCTAssertEqual(opened["pausing"] as? String, "unsupported", "\(size.name): pausing states the reported availability")
      XCTAssertEqual(opened["buttons"] as? [String], [], "\(size.name): no pausing control outside a native pausing section")
      XCTAssertEqual(opened["details"] as? Bool, true, "\(size.name): Details and the debugger share one column")
      XCTAssertTrue((opened["threads"] as? [String] ?? []).contains { $0.hasPrefix("Workers") }, "\(size.name): recorded workers are threads: \(opened)")
      try await assertInert(ui, "\(size.name) debugger sidebar")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) debugger sidebar")
      try await ui.screenshot("debugger-sidebar-\(size.name)")

      // Threads reads as whole one-line rows at either size: several show
      // before the list scrolls, none is cut by its top, and each row's name,
      // identifiers and count sit side by side inside it, with a long name cut
      // before its identifiers are. Both lists end on a
      // whole row, never a sliced one. Scrolling the pane keeps the section's
      // title over the list, never a headless list.
      let layout = try await ui.json("""
        (() => { const parts = row => [...row.querySelectorAll(':scope > *, :scope > * > *')].filter(part => part.getBoundingClientRect().width > 0 && !part.children.length);
          const fits = row => { const box = row.getBoundingClientRect(), all = parts(row);
            return row.scrollHeight <= row.clientHeight + 0.5 && all.every(part => { const at = part.getBoundingClientRect();
              return at.left >= box.left - 0.5 && at.right <= box.right + 0.5 && at.top >= box.top - 0.5 && at.bottom <= box.bottom + 0.5; }); };
          const apart = row => [...row.children].filter(part => part.getBoundingClientRect().width > 0)
            .every((part, index, all) => !index || all[index - 1].getBoundingClientRect().right <= part.getBoundingClientRect().left + 0.5);
          const ends = list => Math.abs(list.clientHeight - list.querySelector('.debugger-list-space').offsetHeight) <= 0.5 ? 'whole'
            : [...list.querySelectorAll('.debugger-list-row')].some(row => Math.abs(row.offsetTop + row.offsetHeight - list.scrollTop - list.clientHeight) <= 0.5) ? 'row' : 'cut';
          const list = document.querySelector('#debugger-threads'), box = list.getBoundingClientRect();
          const rows = [...list.querySelectorAll('.debugger-list-row')];
          const whole = rows.filter(row => { const at = row.getBoundingClientRect(); return at.top >= box.top - 0.5 && at.bottom <= box.bottom + 0.5; });
          const records = [...document.querySelectorAll('#debugger-observations .debugger-list-row')];
          const meta = records.map(row => ({time: row.querySelector('.debugger-row-time')?.textContent ?? '', ids: row.querySelector('.debugger-row-ids')?.textContent.trim() ?? ''}));
          const pane = document.querySelector('#debugger-sidebar .debugger-sidebar-sections'), summary = document.querySelector('#debugger-sidebar [data-debugger-section="threads"] > summary');
          pane.scrollTop = 0;
          pane.scrollTop = box.top - pane.getBoundingClientRect().top + 60;
          const stuck = summary.getBoundingClientRect(), sides = pane.getBoundingClientRect();
          const over = document.elementFromPoint(stuck.left + 40, stuck.top + stuck.height / 2)?.closest('summary') === summary;
          const scrolled = pane.scrollTop;
          pane.scrollTop = 0;
          const idsWhole = rows.every(row => { const ids = row.querySelector('.debugger-thread-ids'); return !ids || ids.scrollWidth <= ids.clientWidth + 0.5; });
          return {height: list.clientHeight, whole: whole.length, rows: rows.length, threadsFit: rows.every(fits), threadsApart: rows.every(apart), idsWhole,
            recordsFit: records.every(fits), headsApart: records.every(row => apart(row.querySelector('.debugger-row-head'))),
            metaApart: records.every(row => apart(row.querySelector('.debugger-row-meta'))),
            times: meta.every(item => /^[+-]\\d+:\\d\\d\\.\\d{3}$/.test(item.time)), ids: meta.every(item => /^P\\d+ F\\d+ #\\d+( R\\d+)?$/.test(item.ids)),
            menu: [...document.querySelectorAll('#debugger-sidebar .debugger-kind-select option')].map(option => option.textContent),
            threadsEnd: ends(list), recordsEnd: ends(document.querySelector('#debugger-observations')),
            scrolled, stuck: Math.abs(stuck.top - sides.top) <= 0.5, over}; })()
        """)
      print("RENDERED_UI_DEBUGGER_LAYOUT \(size.name) \(layout)")
      XCTAssertGreaterThanOrEqual(layout["whole"] as? Int ?? 0, 6, "\(size.name): the Threads list shows at least six whole rows: \(layout)")
      for key in ["threadsFit", "threadsApart", "idsWhole", "recordsFit", "headsApart", "metaApart", "times", "ids", "stuck", "over"] {
        XCTAssertEqual(layout[key] as? Bool, true, "\(size.name): \(key): \(layout)")
      }
      for key in ["threadsEnd", "recordsEnd"] {
        XCTAssertNotEqual(layout[key] as? String ?? "cut", "cut", "\(size.name): \(key) is a whole row: \(layout)")
      }
      XCTAssertGreaterThan(layout["scrolled"] as? Double ?? 0, 0, "\(size.name): the pane scrolled for the sticky-title check: \(layout)")
      let menu = layout["menu"] as? [String] ?? []
      XCTAssertEqual(menu.count, 7, "\(size.name): one menu holds every kind: \(layout)")
      XCTAssertTrue(menu.allSatisfy { $0.range(of: #"^.+ · [0-9][0-9,]*\+?$"#, options: .regularExpression) != nil },
        "\(size.name): each kind names its record count: \(menu)")

      // Keyboard: the next stop is the Threads list, with a visible indicator.
      try await ui.tab()
      let stop = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(stop["id"] as? String, "debugger-threads", "\(size.name): Tab reaches the Threads list: \(stop)")
      XCTAssertEqual(stop["focusVisible"] as? Bool, true, "\(size.name): \(stop)")
      XCTAssertNotEqual(stop["indicator"] as? String, "none", "\(size.name): the list shows its focus")

      // An observed frame scopes Observations and the Sources tree exactly.
      try await ui.click("#debugger-threads .debugger-list-row[data-key$='\(frameKey)']")
      try await ui.waitUntil("""
        (document.querySelector('#source-tree')?.innerText ?? '').includes('selected in Debugger Threads') &&
          [...document.querySelectorAll('#debugger-observations .debugger-list-row')].every(row => row.innerText.includes(' F\(expected.debuggerFrame) '))
        """, "\(size.name): the observed frame did not scope the tree and the observations")
      let scoped = try await ui.json("""
        ({files: [...document.querySelectorAll('#source-tree [role=treeitem][data-artifact-id]')].map(row => row.dataset.artifactId),
          selected: document.querySelector('#debugger-threads .debugger-list-row[aria-selected="true"]')?.dataset.key ?? ''})
        """)
      XCTAssertTrue((scoped["files"] as? [String] ?? []).contains(expected.debuggerArtifactId), "\(size.name): the frame's script is listed: \(scoped)")
      // The scope notice above listed rows is a disclosure, without the empty state's band above it.
      let notice = try await ui.json("""
        (() => { const node = document.querySelector('#source-tree .source-tree-empty');
          return {padding: node ? parseFloat(getComputedStyle(node).paddingTop) : -1,
            gap: node ? node.getBoundingClientRect().top - document.querySelector('#source-tree').getBoundingClientRect().top : -1}; })()
        """)
      XCTAssertLessThanOrEqual(notice["padding"] as? Double ?? 99, 8, "\(size.name): the scope notice has disclosure padding: \(notice)")
      XCTAssertLessThanOrEqual(notice["gap"] as? Double ?? 99, 8, "\(size.name): no blank band above the scope notice: \(notice)")
      XCTAssertTrue((scoped["selected"] as? String ?? "").hasSuffix(frameKey), "\(size.name): \(scoped)")
      // Below 1,112 px the sidebar overlays the editor by design, so the
      // navigator and the sidebar are checked, not the covered editor.
      try await assertLayout(ui, ".sources-navigator", "\(size.name) debugger scoped tree")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) debugger scoped")
      try await ui.screenshot("debugger-sidebar-scoped-\(size.name)")

      // A listener record opens its own resolved frame in Sources.
      try await chooseObservationKind(ui, "listener_dispatch")
      try await ui.waitUntil("[...document.querySelectorAll('#debugger-observations .debugger-list-row')].every(row => row.dataset.kind === 'listener_dispatch')",
        "\(size.name): the Listeners filter did not apply")
      try await ui.click("#debugger-observations .debugger-list-row", containing: "click listener")
      // The chosen row is marked at once, not at the next read.
      let marked = try await ui.json("""
        ({selected: [...document.querySelectorAll('#debugger-observations .debugger-list-row[aria-selected="true"]')].map(row => row.innerText)})
        """)
      XCTAssertEqual((marked["selected"] as? [String] ?? []).count, 1, "\(size.name): the chosen row is marked at once: \(marked)")
      XCTAssertTrue((marked["selected"] as? [String] ?? []).first?.contains("click listener") == true, "\(size.name): \(marked)")
      try await ui.waitUntil("(document.querySelector('.debugger-open-source')?.innerText ?? '').includes('onTap @ handlers.js:2:71')",
        "\(size.name): the listener's site did not resolve")
      // Once resolved, the action row is brought into view: the button sits wholly inside the pane.
      try await ui.waitUntil("""
        (() => { const button = document.querySelector('.debugger-open-source').getBoundingClientRect();
          const pane = document.querySelector('#debugger-sidebar .debugger-sidebar-sections').getBoundingClientRect();
          return button.top >= pane.top - 0.5 && button.bottom <= pane.bottom + 0.5; })()
        """, timeout: 3, "\(size.name): the Open button is not wholly inside the sidebar pane")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) debugger record")
      try await ui.screenshot("debugger-sidebar-record-\(size.name)")
      try await lightScreenshot(ui, "debugger-sidebar-record", size.name)
      try await ui.click(".debugger-open-source")
      try await ui.waitUntil("(document.querySelector('#source-position')?.textContent ?? '').includes('line 2, Column 71')",
        "\(size.name): Sources did not open at the listener")

      try await ui.click("#theme-toggle")
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "light theme did not apply")
      if try await ui.value("document.querySelector('#debugger-sidebar').hidden") as? Bool == true {
        try await ui.click("#source-debugger-toggle")
      }
      try await ui.waitUntil("document.querySelectorAll('#debugger-observations .debugger-list-row').length > 0", "\(size.name): the light sidebar did not list records")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) debugger light")
      try await ui.screenshot("debugger-sidebar-light-\(size.name)")
      try await ui.click("#theme-toggle")

      // Keyboard in Observations: an arrow moves the active row and brings
      // its details into view.
      try await chooseObservationKind(ui, "all")
      try await ui.waitUntil("[...document.querySelectorAll('#debugger-observations .debugger-list-row')].some(row => row.dataset.kind !== 'listener_dispatch')",
        "\(size.name): the All filter did not apply")
      try await ui.click("#debugger-observations .debugger-list-row")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("""
        (() => { const list = document.querySelector('#debugger-observations'), rows = [...list.querySelectorAll('.debugger-list-row')];
          const active = list.querySelector('.debugger-list-row[data-active="true"]'), detail = document.querySelector('.debugger-detail');
          if (document.activeElement !== list || !active || rows.indexOf(active) !== 1 || !detail || detail.hidden) return false;
          const marked = list.querySelectorAll('.debugger-list-row[aria-selected="true"]');
          if (marked.length !== 1 || marked[0] !== active) return false;
          const box = detail.getBoundingClientRect(), view = document.querySelector('.debugger-sidebar-sections').getBoundingClientRect();
          return detail.innerText.includes(`sequence ${active.dataset.key.split(':').at(-1)}`) && box.top < view.bottom - 24 && box.bottom > view.top; })()
        """, "\(size.name): the arrow did not move to the next record with its details in view")

      // A watched request opens its own Traffic row on the Initiator tab, by
      // the detail's link and by Enter, through Traffic's row selection.
      let watched = """
        !document.querySelector('#screen-traffic').hidden && (state.selectedRequestId ?? '').endsWith(':R\(expected.debuggerProcess):5100') &&
          document.querySelector('#screen-traffic .inspector-tab[aria-selected="true"]')?.dataset.inspectorTab === 'initiator'
        """
      for how in ["link", "Enter"] {
        try await chooseObservationKind(ui, "request_watch_match")
        try await ui.waitUntil("(() => { const rows = [...document.querySelectorAll('#debugger-observations .debugger-list-row')]; return rows.length === 1 && rows[0].dataset.kind === 'request_watch_match'; })()",
          "\(size.name): the Requests filter did not apply")
        try await ui.click("#debugger-observations .debugger-list-row")
        if how == "link" {
          try await ui.waitUntil("Boolean(document.querySelector('.debugger-open-request'))", "\(size.name): the watched request offers its Traffic row")
          try await ui.click(".debugger-open-request")
        } else {
          try await ui.key(36, "\r")
        }
        try await ui.waitUntil(watched, "\(size.name): \(how) did not open the watched request in Traffic")
        if how == "link" {
          try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) watched request")
          try await ui.screenshot("debugger-watched-request-\(size.name)")
        }
        try await show(ui, "sources")
        if try await ui.value("document.querySelector('#debugger-sidebar').hidden") as? Bool == true {
          try await ui.click("#source-debugger-toggle")
        }
        try await ui.waitUntil("document.querySelectorAll('#debugger-observations .debugger-list-row').length > 0", "\(size.name): the sidebar did not list records again")
      }
      try await chooseObservationKind(ui, "all")

      // A failed read and a malformed answer keep the last rows, marked stale;
      // the next good read clears it.
      for (body, status) in [("Promise.reject(new TypeError('Load failed'))", "Disconnected: Load failed"),
                             ("Promise.resolve(new Response('{\"contract_version\":2}', {status: 200}))", "Malformed answer: an unknown contract version")] {
        _ = try await ui.value("""
          (() => { window.__rebDebuggerFetch ??= window.fetch;
            window.fetch = (input, init) => String(input).startsWith('/api/native-debugger') ? \(body) : window.__rebDebuggerFetch(input, init); return true; })()
          """)
        try await ui.waitUntil("""
          (document.querySelector('#debugger-sidebar .debugger-status-state')?.textContent ?? '').startsWith('\(status)') &&
            document.querySelector('#debugger-sidebar [data-debugger-section="observations"]').dataset.stale === 'true' &&
            document.querySelectorAll('#debugger-observations .debugger-list-row').length > 0
          """, "\(size.name): the sidebar did not keep stale rows after: \(status)")
        try await assertLayout(ui, "#debugger-sidebar", "\(size.name) debugger stale")
        let stale = "debugger-sidebar-stale-\(status.hasPrefix("Disconnected") ? "disconnected" : "malformed")"
        try await ui.screenshot("\(stale)-\(size.name)")
        try await lightScreenshot(ui, stale, size.name)
      }
      _ = try await ui.value("(() => { window.fetch = window.__rebDebuggerFetch; delete window.__rebDebuggerFetch; return true; })()")
      try await ui.waitUntil("""
        document.querySelector('#debugger-sidebar .debugger-sidebar-status')?.dataset.kind === 'ready' &&
          document.querySelector('#debugger-sidebar [data-debugger-section="observations"]').dataset.stale === 'false'
        """, "\(size.name): a good read did not clear the stale state")

      // Escape returns to the toggle, or to More while the toggle sits in its
      // menu (a docked sidebar narrows the toolbar); closing stops every read.
      // Each debugger read from here records when it starts and settles and
      // its abort signal, and the close time is taken as the sidebar hides.
      // A read is held until it is aborted, as a loaded backend holds it, so
      // the thread click's read is always under way when the sidebar closes;
      // a read nothing aborts goes out after 30 seconds and stays unsettled
      // here.
      _ = try await ui.value("""
        (() => { const sidebar = document.querySelector('#debugger-sidebar'), reads = [];
          window.__rebDebuggerReads = {reads, fetch: window.fetch, closed: null};
          window.__rebDebuggerReads.watch = new MutationObserver(() => {
            if (sidebar.hidden && window.__rebDebuggerReads.closed === null) window.__rebDebuggerReads.closed = performance.now(); });
          window.__rebDebuggerReads.watch.observe(sidebar, {attributes: true, attributeFilter: ['hidden']});
          window.fetch = (input, init) => { const send = () => window.__rebDebuggerReads.fetch.call(window, input, init);
            if (!String(input).startsWith('/api/native-debugger')) return send();
            const signal = init?.signal ?? null, read = {start: performance.now(), settled: null, signal};
            reads.push(read);
            const answer = new Promise((resolve, reject) => {
              const stop = () => { clearTimeout(timer); reject(signal.reason ?? new DOMException('aborted', 'AbortError')); };
              const timer = setTimeout(() => { signal?.removeEventListener('abort', stop); send().then(resolve, reject); }, 30000);
              if (signal?.aborted) stop(); else signal?.addEventListener('abort', stop, {once: true});
            });
            const settle = () => { read.settled = performance.now(); };
            answer.then(settle, settle);
            return answer; };
          return true; })()
        """)
      try await ui.click("#debugger-threads .debugger-list-row[data-key$='\(frameKey)']")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("""
        (() => { const toggle = document.querySelector('#source-debugger-toggle'), menu = toggle.closest('details');
          return document.activeElement === toggle || Boolean(menu) && document.activeElement === menu.querySelector('summary'); })()
        """, "\(size.name): Escape did not return to the toggle")
      if try await ui.value("document.querySelector('#debugger-sidebar').hidden") as? Bool == false {
        try await ui.click("#debugger-sidebar .debugger-sidebar-close")
      }
      // Closing aborts the read in flight and starts none. A resource entry
      // is added when its fetch ends, so a read begun before the close and
      // aborted by it lands after it, and under load that once failed a
      // count of all entries. Only a read that starts after the close breaks
      // the contract; one in flight at the close must end aborted.
      try await ui.waitUntil("document.querySelector('#debugger-sidebar').hidden", "\(size.name): the sidebar did not close")
      try await Task.sleep(nanoseconds: 4_500_000_000)
      let reads = try await ui.json("""
        (() => { const {reads, fetch, watch, closed} = window.__rebDebuggerReads;
          window.fetch = fetch; watch.disconnect(); delete window.__rebDebuggerReads;
          const flight = reads.filter(read => read.start < closed && (read.settled === null || read.settled >= closed));
          const entries = performance.getEntriesByType('resource').filter(entry => entry.name.includes('/api/native-debugger'));
          return {seen: reads.length, started: reads.filter(read => read.start >= closed).length,
            entriesStarted: entries.filter(entry => entry.startTime >= closed).length,
            inFlight: flight.length, aborted: flight.filter(read => read.signal?.aborted === true).length,
            unsettled: flight.filter(read => read.settled === null).length,
            entriesEndedAfter: entries.filter(entry => entry.startTime < closed && entry.responseEnd >= closed).length}; })()
        """)
      print("RENDERED_UI_DEBUGGER_CLOSED \(size.name) \(reads)")
      XCTAssertGreaterThan(reads["inFlight"] as? Int ?? 0, 0, "\(size.name): the thread click's read was under way at the close: \(reads)")
      XCTAssertEqual(reads["started"] as? Int, 0, "\(size.name): a closed sidebar must not read: \(reads)")
      XCTAssertEqual(reads["entriesStarted"] as? Int, 0, "\(size.name): a closed sidebar must not read: \(reads)")
      XCTAssertEqual(reads["aborted"] as? Int, reads["inFlight"] as? Int, "\(size.name): closing aborts the read in flight: \(reads)")
      XCTAssertEqual(reads["unsettled"] as? Int, 0, "\(size.name): an aborted read settles: \(reads)")
      let closed = try await ui.value("(document.querySelector('#source-tree')?.innerText ?? '').includes('selected in Debugger Threads')") as? Bool
      XCTAssertEqual(closed, false, "\(size.name): closing the sidebar lifts the tree scope")
    }
  }

  // The paused-state sections in the sidebar while no browser serves the
  // pausing debugger: the statement names them, and every control they draw
  // is really disabled, so nothing here can be operated against a debugger
  // that is not there.
  func test32PausingSections() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-debugger-toggle")
      try await ui.waitUntil("document.querySelector('#debugger-sidebar [data-debugger-native=\"availability\"]') !== null",
        "\(size.name): the Pausing statement did not render")
      // Every pausing section starts expanded; a closed one is opened the way
      // a researcher would, through its own disclosure.
      for id in ["pause", "breakpoints", "call-stack", "scope", "watch"] {
        let closed = try await ui.value("""
          (() => { const node = document.querySelector('#debugger-sidebar [data-debugger-section="\(id)"]');
            return Boolean(node) && node.tagName === 'DETAILS' && !node.open; })()
          """) as? Bool
        if closed == true { try await ui.click("#debugger-sidebar [data-debugger-section=\"\(id)\"] summary") }
      }
      try await ui.waitUntil("document.querySelectorAll('#debugger-sidebar .debugger-section[data-debugger-native=\"pausing\"] > .debugger-section-body').length === 5",
        "\(size.name): the five pausing sections did not render")
      let state = try await ui.json("""
        (() => {
          const sidebar = document.querySelector('#debugger-sidebar');
          const sections = [...sidebar.querySelectorAll('[data-debugger-section]')].map(node => node.dataset.debuggerSection);
          const pausing = [...sidebar.querySelectorAll('[data-debugger-native="pausing"]')].map(node => node.dataset.debuggerSection);
          // A section's own body, not the sidebar's disclosure chrome around
          // it: the registry's contract is about what the section draws.
          const bodies = [...sidebar.querySelectorAll('.debugger-section[data-debugger-native="pausing"] > .debugger-section-body')];
          const within = selector => bodies.flatMap(body => [...body.querySelectorAll(selector)]);
          const controls = within('button, input, select, textarea');
          const reachable = within('a[href], [tabindex], summary, [role=button], [role=option], [role=checkbox], [role=tab], [contenteditable]');
          return {sections, pausing, controls: controls.length,
            enabled: controls.filter(control => !control.disabled).map(control => control.innerText || control.placeholder || control.type),
            reachable: reachable.length,
            said: bodies.filter(body => body.innerText.includes('experiment is off for this session')).length,
            statement: document.querySelector('[data-debugger-native="availability"]').innerText.replace(/\\s+/g, ' '),
            availability: document.querySelector('[data-debugger-native="availability"]').dataset.availability};
        })()
        """)
      print("RENDERED_UI_PAUSING \(size.name) \(state)")
      XCTAssertEqual(state["availability"] as? String, "unsupported", "\(size.name): \(state)")
      XCTAssertEqual(state["pausing"] as? [String], ["pause", "breakpoints", "call-stack", "scope", "watch"],
        "\(size.name): the five pausing sections are registered and marked: \(state)")
      XCTAssertEqual(Array((state["sections"] as? [String] ?? []).prefix(4)), ["threads", "watch-rules", "observations", "pausing"],
        "\(size.name): they follow the phase 1 sections: \(state)")
      // While the session has not turned the experiment on each section says
      // so and draws no control at all: there is no document to operate on, so
      // there is nothing to disable either.
      XCTAssertEqual(state["said"] as? Int, 5, "\(size.name): every section says why it has nothing: \(state)")
      XCTAssertEqual(state["controls"] as? Int, 0, "\(size.name): no control is drawn: \(state)")
      XCTAssertEqual(state["enabled"] as? [String], [],
        "\(size.name): nothing operable while the debugger is unsupported: \(state)")
      XCTAssertEqual(state["reachable"] as? Int, 0,
        "\(size.name): nothing that cannot be disabled is drawn: \(state)")
      let statement = state["statement"] as? String ?? ""
      XCTAssertTrue(statement.contains("did not turn on the pausing debugger experiment"), "\(size.name): \(statement)")
      XCTAssertTrue(statement.contains("stay disabled"), "\(size.name): the statement says the controls are disabled: \(statement)")
      for title in ["Pause", "Breakpoints", "Call stack", "Scope", "Watch"] {
        XCTAssertTrue(statement.contains(title), "\(size.name): the statement names \(title): \(statement)")
      }
      try await assertInert(ui, "\(size.name) pausing sections")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) pausing sections")
      // The phase 1 sections fill the pane, so the photograph is of what this
      // test is about: the five pausing sections, scrolled to.
      _ = try await ui.value("""
        (() => { document.querySelector('#debugger-sidebar [data-debugger-section="pause"]')
          ?.scrollIntoView({block: 'start'}); return true; })()
        """)
      try await ui.waitUntil("""
        (() => { const pane = document.querySelector('#debugger-sidebar .debugger-sidebar-sections');
          const first = document.querySelector('#debugger-sidebar [data-debugger-section="pause"]');
          if (!pane || !first) return false;
          return first.getBoundingClientRect().top < pane.getBoundingClientRect().bottom; })()
        """, "\(size.name): the pausing sections did not come into view")
      try await ui.screenshot("debugger-pausing-sections-\(size.name)")
      try await lightScreenshot(ui, "debugger-pausing-sections", size.name)
    }
  }

  // #434 phase 1: a request a watch rule matched is marked on its Traffic row
  // and in General with its rule, and Show in debugger opens its observation
  // in the Sources debugger sidebar, chosen and focused. Where rules are armed
  // the sidebar says what they cannot observe.
  @MainActor
  func test33WatchedRequestInTrafficAndDebugger() async throws {
    let expected = try Expectations.load()
    let host = "watch.debugger.test"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      _ = try await ui.value("""
        (() => { const filter = document.querySelector('#request-filter'); filter.value = '\(host)';
          filter.dispatchEvent(new Event('input', {bubbles: true})); return true; })()
        """)
      try await ui.waitUntil("""
        [...document.querySelectorAll('#screen-traffic .request-row')].some(row => row.innerText.includes('\(host)') && row.querySelector('.request-watched'))
        """, "\(size.name): the watched request is not marked on its row")
      let row = try await ui.json("""
        (() => { const row = [...document.querySelectorAll('#screen-traffic .request-row')].find(node => node.innerText.includes('\(host)'));
          const chip = row.querySelector('.request-watched'), name = row.querySelector('.request-name');
          const a = chip.getBoundingClientRect(), b = name.getBoundingClientRect();
          return {chip: chip.innerText, title: chip.title, label: row.getAttribute('aria-label'),
            inside: a.left >= b.left - 0.5 && a.right <= b.right + 0.5 && a.top >= b.top - 0.5 && a.bottom <= b.bottom + 0.5 && a.width > 0,
            // The name the chip leads stays on the row's one line, not wrapped out of it.
            named: (() => { const resource = name.querySelector('.request-resource').getBoundingClientRect();
              return resource.width > 0 && resource.top < b.bottom && resource.bottom > b.top && Math.abs(resource.top - a.top) < 4; })(),
            clipped: chip.scrollWidth > chip.clientWidth + 1,
            others: [...document.querySelectorAll('#screen-traffic .request-row')].filter(node => node !== row && node.querySelector('.request-watched')).length}; })()
        """)
      print("RENDERED_UI_WATCHED_ROW \(size.name) \(row)")
      XCTAssertEqual(row["chip"] as? String, "Watched", "\(size.name): \(row)")
      XCTAssertEqual(row["inside"] as? Bool, true, "\(size.name): the chip sits inside the Name cell: \(row)")
      XCTAssertEqual(row["clipped"] as? Bool, false, "\(size.name): the chip is not clipped: \(row)")
      XCTAssertEqual(row["named"] as? Bool, true, "\(size.name): the request's name stays visible beside the chip: \(row)")
      XCTAssertEqual(row["others"] as? Int, 0, "\(size.name): only the watched row is marked: \(row)")
      XCTAssertTrue((row["label"] as? String ?? "").contains("Request watch rule 1 matched, method too"), "\(size.name): \(row)")
      XCTAssertTrue((row["title"] as? String ?? "").contains("Request watch rule 1 matched"), "\(size.name): \(row)")
      // The color system: the chip is a network record, so the network kind's
      // color in both themes, never foam, the script kind and ready state.
      for theme in ["dark", "light"] {
        let colors = try await ui.json("""
          (async () => {
            const root = document.documentElement, before = root.dataset.theme ?? null;
            root.dataset.theme = '\(theme)';
            await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); });
            const color = token => { const probe = document.createElement('span'); probe.style.color = `var(${token})`;
              document.body.append(probe); const value = getComputedStyle(probe).color; probe.remove(); return value; };
            const chip = [...document.querySelectorAll('#screen-traffic .request-row')].find(node => node.innerText.includes('\(host)'))
              .querySelector('.request-watched');
            const result = {chip: getComputedStyle(chip).color, request: color('--kind-request'), script: color('--kind-script')};
            if (before === null) delete root.dataset.theme; else root.dataset.theme = before;
            return result; })()
          """)
        XCTAssertEqual(colors["chip"] as? String, colors["request"] as? String, "\(size.name) \(theme): the chip takes --kind-request: \(colors)")
        XCTAssertNotEqual(colors["chip"] as? String, colors["script"] as? String, "\(size.name) \(theme): never the script kind: \(colors)")
      }
      _ = try await ui.value("""
        (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null;
          document.documentElement.dataset.theme = 'light';
          await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
        """)
      try await assertLayout(ui, "#screen-traffic", "\(size.name) watched row light")
      try await ui.screenshot("traffic-watched-row-light-\(size.name)")
      _ = try await ui.value("""
        (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
          else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
        """)

      try await ui.click("#screen-traffic .request-row", containing: host)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden && Boolean(document.querySelector('#exchange-inspector .traffic-watch'))",
        "\(size.name): General did not show the debugger watch")
      let general = try await ui.json("""
        (() => { const section = document.querySelector('#exchange-inspector .traffic-watch');
          return {text: section.innerText.replace(/\\s+/g, ' '), record: section.querySelector('.traffic-watch-record').innerText,
            selected: state.selectedRequestId}; })()
        """)
      print("RENDERED_UI_WATCHED_GENERAL \(size.name) \(general)")
      let text = general["text"] as? String ?? ""
      XCTAssertTrue(text.contains("Debugger watch") && text.contains("Request watch rule 1 matched, method too"), "\(size.name): \(general)")
      let record = general["record"] as? String ?? ""
      XCTAssertTrue(record.contains("renderer \(expected.debuggerProcess) · frame \(expected.debuggerFrame)"), "\(size.name): \(general)")
      XCTAssertTrue((general["selected"] as? String ?? "").hasSuffix(":R\(expected.debuggerProcess):5100"), "\(size.name): \(general)")
      let sequence = record.split(separator: "#").last?.split(separator: " ").first.map(String.init) ?? ""
      XCTAssertFalse(sequence.isEmpty, "\(size.name): the record names its sequence: \(record)")
      try await assertInert(ui, "\(size.name) watched request")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) watched request general")
      try await ui.screenshot("traffic-watched-request-\(size.name)")

      // Pressed from the keyboard, so the list it moves focus to must show it.
      _ = try await ui.value("(() => { const open = document.querySelector('.traffic-watch-open'); open.scrollIntoView({block: 'nearest'}); open.focus(); return true; })()")
      try await ui.key(49, " ")
      try await ui.waitUntil("""
        (() => { const chosen = document.querySelector('#debugger-observations .debugger-list-row[aria-selected="true"]');
          return !document.querySelector('#screen-sources').hidden && !document.querySelector('#debugger-sidebar').hidden &&
            chosen?.dataset.key.endsWith(':\(expected.debuggerProcess):\(sequence)') && document.activeElement?.id === 'debugger-observations'; })()
        """, "\(size.name): Show in debugger did not choose the observation with focus on its list")
      // Before any key, as the reveal left it: the chosen row is whole inside
      // its list and the pane in both themes, the narrow window included.
      for theme in ["dark", "light"] {
        let revealed = try await ui.json("""
          (async () => {
            const root = document.documentElement;
            window.__rebRevealTheme = root.dataset.theme ?? null;
            root.dataset.theme = '\(theme)';
            await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); });
            const pane = document.querySelector('#debugger-sidebar .debugger-sidebar-sections').getBoundingClientRect();
            const list = document.querySelector('#debugger-observations').getBoundingClientRect();
            const row = document.querySelector('#debugger-observations .debugger-list-row[aria-selected="true"]')?.getBoundingClientRect();
            return {rowTop: row?.top ?? null, rowBottom: row?.bottom ?? null, paneTop: pane.top, paneBottom: pane.bottom,
              listTop: list.top, listBottom: list.bottom,
              rowInPane: Boolean(row) && row.top >= pane.top - 0.5 && row.bottom <= pane.bottom + 0.5,
              rowInList: Boolean(row) && row.top >= list.top - 0.5 && row.bottom <= list.bottom + 0.5}; })()
          """)
        print("RENDERED_UI_WATCHED_REVEALED \(size.name) \(theme) \(revealed)")
        XCTAssertEqual(revealed["rowInPane"] as? Bool, true, "\(size.name) \(theme): the revealed row's top and bottom are inside the pane: \(revealed)")
        XCTAssertEqual(revealed["rowInList"] as? Bool, true, "\(size.name) \(theme): the revealed row is not clipped by its list: \(revealed)")
        try await ui.screenshot("debugger-revealed-row-\(theme)-\(size.name)")
        _ = try await ui.value("""
          (() => { if (window.__rebRevealTheme === null) delete document.documentElement.dataset.theme;
            else document.documentElement.dataset.theme = window.__rebRevealTheme; delete window.__rebRevealTheme; return true; })()
          """)
      }
      // WebKit draws focus a script moved only after the next key press; the
      // arrow keeps the one Requests row active and must show the list's focus.
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      // Measured once its actions appeared: the arrow leaves the one row
      // active, so nothing scrolls the row out from under the pane's edge.
      try await ui.waitUntil("Boolean(document.querySelector('#debugger-sidebar .debugger-detail .debugger-detail-actions'))",
        "\(size.name): the chosen record's actions did not appear")
      _ = try await ui.value("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")
      let shown = try await ui.json("""
        (() => { const detail = document.querySelector('#debugger-sidebar .debugger-detail'), box = detail.getBoundingClientRect();
          const pane = document.querySelector('#debugger-sidebar .debugger-sidebar-sections').getBoundingClientRect();
          const list = document.querySelector('#debugger-observations').getBoundingClientRect();
          const row = document.querySelector('#debugger-observations .debugger-list-row[aria-selected="true"]')?.getBoundingClientRect();
          return {kind: document.querySelector('#debugger-sidebar .debugger-kind-select')?.value ?? '',
            detail: detail.innerText.replace(/\\s+/g, ' '), inView: !detail.hidden && box.top < pane.bottom - 24 && box.bottom > pane.top,
            // The focused list and its chosen row are on screen, inside the pane.
            listInPane: list.top >= pane.top - 0.5 && list.top < pane.bottom - 20,
            rowInPane: Boolean(row) && row.top >= pane.top - 0.5 && row.bottom <= pane.bottom + 0.5,
            focus: __rebUiProbe.focusState()}; })()
        """)
      print("RENDERED_UI_WATCHED_SHOWN \(size.name) \(shown)")
      XCTAssertEqual(shown["kind"] as? String, "request_watch_match", "\(size.name): the Requests kind is listed: \(shown)")
      XCTAssertEqual(shown["inView"] as? Bool, true, "\(size.name): its details are in view: \(shown)")
      XCTAssertTrue((shown["detail"] as? String ?? "").contains("request 5100"), "\(size.name): \(shown)")
      let focus = shown["focus"] as? [String: Any] ?? [:]
      XCTAssertEqual(focus["id"] as? String, "debugger-observations", "\(size.name): focus stays on the list: \(shown)")
      XCTAssertEqual(focus["inViewport"] as? Bool, true, "\(size.name): the focused list is in the viewport: \(shown)")
      XCTAssertEqual(shown["listInPane"] as? Bool, true, "\(size.name): the focused list is inside the sidebar pane: \(shown)")
      XCTAssertEqual(shown["rowInPane"] as? Bool, true, "\(size.name): the chosen row is inside the sidebar pane: \(shown)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): the list shows its focus once a key is pressed: \(shown)")
      let active = try await ui.value("document.querySelector('#debugger-observations .debugger-list-row[data-active=\"true\"]')?.dataset.key ?? ''") as? String ?? ""
      XCTAssertTrue(active.hasSuffix(":\(expected.debuggerProcess):\(sequence)"), "\(size.name): the chosen record is the active row: \(active)")
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) shown observation")
      try await ui.screenshot("debugger-shown-observation-\(size.name)")
      try await lightScreenshot(ui, "debugger-shown-observation", size.name)

      // Arming: a live Console document draws the form, which states what a rule cannot observe.
      _ = try await ui.value("""
        (() => { window.__rebConsole = window.RebNativeConsole;
          window.RebNativeConsole = {liveDocument: () => ({session_id: '5', target_id: '21', label: 'top #21'}), watch: async () => ({status: 'ok'})};
          return true; })()
        """)
      try await ui.waitUntil("Boolean(document.querySelector('#debugger-sidebar .debugger-watch-limits'))", timeout: 8,
        "\(size.name): the arming form did not render")
      let limits = try await ui.value("""
        (() => { const note = document.querySelector('#debugger-sidebar .debugger-watch-limits');
          note.scrollIntoView({block: 'center'}); return note.innerText; })()
        """) as? String ?? ""
      for said in ["Main thread of armed documents only", "never workers or other documents", "Navigation clears these rules",
                   "not ones already open"] {
        XCTAssertTrue(limits.contains(said), "\(size.name): the form says \(said): \(limits)")
      }
      try await assertLayout(ui, "#debugger-sidebar", "\(size.name) watch limits")
      try await ui.screenshot("debugger-watch-limits-\(size.name)")
      _ = try await ui.value("(() => { window.RebNativeConsole = window.__rebConsole; delete window.__rebConsole; return true; })()")
    }
  }
}
