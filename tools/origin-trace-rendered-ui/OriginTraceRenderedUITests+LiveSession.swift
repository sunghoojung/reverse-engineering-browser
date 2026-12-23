import AppKit
import XCTest

extension OriginTraceRenderedUITests {
  // An app-started capture retains content and carries document-start Console
  // permission by default; the titlebar and the Console header say so. The
  // harness backend serves a stored session with no broker or capture browser,
  // so this test's own page fetch marks the event reads live and answers the
  // two Console reads as a permitted capture browser does. Nothing is
  // connected, armed or executed.
  @MainActor
  func test17LiveCaptureDefaultsAreLabeled() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      _ = try await ui.script(
        """
        const original = window.fetch.bind(window);
        const reply = value => new Response(JSON.stringify(value), {status: 200, headers: {'Content-Type': 'application/json'}});
        state.eventEtag = null;
        window.fetch = async (input, init) => {
          const path = typeof input === 'string' ? input : input.url;
          if (path === '/api/events?limit=5000') {
            const body = await (await original(path, {cache: 'no-store'})).json();
            return reply({...body, capture_mode: 'live', broker_connected: true});
          }
          if (path === '/api/native-console') return Promise.resolve(reply({contract_version: 2, state: 'idle', session_id: null,
            available: true, live_available: true, document_source: 'live_capture', binding_id: '5', truncated: false,
            selected_target_id: null, document_start_supported: true, message: 'live capture',
            targets: [{id: '21', origin: 'https://authorized.test', label: 'top #21', url: 'https://authorized.test/', main_frame: true}]}));
          if (path.startsWith('/api/native-console/document-start')) return Promise.resolve(reply({contract_version: 4, available: true,
            state: 'idle', session_id: null, document_start: {status: 'idle', permitted: false, scripts: [],
              message: 'Connect the Console with document-start scripts enabled, then arm a rule.'}}));
          return original(input, init);
        };
        return true;
        """)
      // Content capture is labeled for the session in the titlebar, beside and
      // never over the session state, and readable at the narrowest window.
      try await ui.waitUntil("state.sessionMode === 'live' && __rebUiProbe.count('#session-content') === 1",
        "\(size.name): the live session did not label content capture")
      let titlebar = try await ui.json(
        """
        (() => {
          const label = document.querySelector('#session-content'), mode = document.querySelector('#session-mode');
          const a = label.getBoundingClientRect(), b = mode.getBoundingClientRect(), bar = document.querySelector('.titlebar').getBoundingClientRect();
          return {text: label.innerText, title: label.title, mode: mode.innerText,
            separate: a.left >= b.right || b.left >= a.right, inside: a.left >= bar.left && a.right <= bar.right && a.top >= bar.top && a.bottom <= bar.bottom,
            clipped: __rebUiProbe.clippedText('.titlebar')};
        })()
        """)
      XCTAssertEqual(titlebar["text"] as? String, "Content capture", "\(size.name): content label text: \(titlebar)")
      XCTAssertTrue((titlebar["title"] as? String ?? "").contains("request paths, queries and bodies"), "\(size.name): the label names what is retained")
      XCTAssertEqual(titlebar["separate"] as? Bool, true, "\(size.name): the content label overlaps the session state: \(titlebar)")
      XCTAssertEqual(titlebar["inside"] as? Bool, true, "\(size.name): the content label leaves the titlebar: \(titlebar)")
      XCTAssertEqual(titlebar["clipped"] as? [String], [], "\(size.name): clipped titlebar text")

      try await ui.click("#native-console-toggle")
      try await ui.waitUntil(
        "__rebUiProbe.count('#native-console-ds-badge') === 1 && document.querySelector('#native-console-ds-badge').dataset.state === 'permitted'",
        "\(size.name): the Console header did not show the live capture's permission")
      let badge = try await ui.json(
        """
        (() => {
          const badge = document.querySelector('#native-console-ds-badge'), rect = badge.getBoundingClientRect();
          const head = document.querySelector('.native-console-head').getBoundingClientRect();
          const neighbors = ['.native-console-title', '.native-console-context', '#native-console-search', '#native-console-clear',
            '#native-console-connection > summary', '#native-console-close'].map(selector => document.querySelector(selector))
            .filter(node => node && node.getBoundingClientRect().width > 0);
          const overlaps = neighbors.filter(node => { const other = node.getBoundingClientRect();
            return rect.left < other.right - 1 && other.left < rect.right - 1 && rect.top < other.bottom - 1 && other.top < rect.bottom - 1; })
            .map(node => __rebUiProbe.describe(node));
          return {text: badge.innerText, title: badge.title, complete: badge.scrollWidth <= badge.clientWidth + 1,
            inside: rect.left >= head.left && rect.right <= head.right && rect.top >= head.top && rect.bottom <= head.bottom, overlaps,
            armDisabled: document.querySelector('#native-console-ds-arm').disabled};
        })()
        """)
      XCTAssertEqual(badge["text"] as? String, "Doc-start: permitted", "\(size.name): badge text: \(badge)")
      XCTAssertTrue((badge["title"] as? String ?? "").contains("permitted for this live capture"), "\(size.name): the hover title names the state")
      XCTAssertEqual(badge["complete"] as? Bool, true, "\(size.name): the badge text is truncated: \(badge)")
      XCTAssertEqual(badge["inside"] as? Bool, true, "\(size.name): the badge leaves the Console header: \(badge)")
      XCTAssertEqual(badge["overlaps"] as? [String], [], "\(size.name): the badge overlaps a header control")
      XCTAssertEqual(badge["armDisabled"] as? Bool, true, "\(size.name): permission alone must not enable arming")
      let clipped = try await ui.value("__rebUiProbe.clippedText('.native-console-head')") as? [String] ?? ["probe failed"]
      XCTAssertEqual(clipped, [], "\(size.name): clipped Console header text")
      try await ui.screenshot("live-capture-defaults-\(size.name)")
    }
  }

  // A backend that stops answering: the bounded poll reports it, keeps the
  // last evidence and withdraws Stop and Clear. A capture action stays in
  // progress across polls, which could otherwise re-enable its button.
  @MainActor
  func test20EventPollTimeoutAndCaptureActions() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      _ = try await ui.script(
        """
        const original = window.fetch.bind(window);
        const reply = value => new Response(JSON.stringify(value), {status: 200, headers: {'Content-Type': 'application/json'}});
        const shim = window.__rebPollShim = {hang: false, stopped: false, eventPolls: 0, actions: [], answer: null};
        state.eventEtag = null;
        window.fetch = async (input, init = {}) => {
          const path = typeof input === 'string' ? input : input.url;
          if (path === '/api/events?limit=5000') {
            shim.eventPolls += 1;
            if (shim.hang) return new Promise((_, reject) => init.signal?.addEventListener('abort', () => reject(init.signal.reason), {once: true}));
            const body = await (await original(path, {cache: 'no-store'})).json();
            return reply({...body, capture_mode: 'live', broker_connected: !shim.stopped, capture_stopped: shim.stopped, capture_controls_available: true});
          }
          if (path === '/api/capture/actions') {
            shim.actions.push(JSON.parse(init.body));
            return new Promise(resolve => { shim.answer = value => resolve(reply(value)); });
          }
          return original(input, init);
        };
        return true;
        """)
      try await show(ui, "signals")
      try await ui.waitUntil("state.connection === 'connected' && !document.querySelector('#signal-stop-capture').disabled",
        "\(size.name): the live capture did not offer Stop")
      let retained = try await ui.value("state.requests.length") as? Int ?? 0
      XCTAssertGreaterThan(retained, 0, "\(size.name): fixture requests are loaded")

      try await ui.click("#signal-stop-capture")
      try await ui.waitUntil("document.querySelector('#signal-notice').textContent === 'Stopping native probes…'",
        "\(size.name): the in-flight stop was not announced")
      let polls = try await ui.value("__rebPollShim.eventPolls") as? Int ?? 0
      try await ui.waitUntil("__rebPollShim.eventPolls >= \(polls + 2)", "\(size.name): polling stopped during the action")
      let inFlight = try await ui.json(
        "({stop: document.querySelector('#signal-stop-capture').disabled, clear: document.querySelector('#signal-clear-events').disabled, actions: __rebPollShim.actions.length, stopped: state.captureStopped})")
      XCTAssertEqual(inFlight["stop"] as? Bool, true, "\(size.name): a poll re-enabled Stop during its action: \(inFlight)")
      XCTAssertEqual(inFlight["clear"] as? Bool, true, "\(size.name): Clear is offered during an action: \(inFlight)")
      XCTAssertEqual(inFlight["actions"] as? Int, 1, "\(size.name): \(inFlight)")
      XCTAssertEqual(inFlight["stopped"] as? Bool, false, "\(size.name): \(inFlight)")
      try await assertLayout(ui, "#screen-signals", "\(size.name) capture action in flight")
      try await ui.screenshot("capture-action-in-flight-\(size.name)")

      _ = try await ui.value("(__rebPollShim.stopped = true, __rebPollShim.answer({ok: true, capture_stopped: true, broker_connected: false}), true)")
      try await ui.waitUntil(
        "document.querySelector('#signal-session-badge').textContent === 'Probes stopped' && !document.querySelector('#signal-clear-events').disabled",
        "\(size.name): the stop did not settle")

      _ = try await ui.value("(__rebPollShim.hang = true, true)")
      try await ui.waitUntil("state.connection === 'unresponsive'", timeout: 20, "\(size.name): a hung backend was never reported")
      let hung = try await ui.json(
        """
        ({footer: document.querySelector('#broker-status .ev-chip-text').textContent,
          badge: document.querySelector('#signal-session-badge').textContent, notice: document.querySelector('#signal-notice').textContent,
          stop: document.querySelector('#signal-stop-capture').disabled, clear: document.querySelector('#signal-clear-events').disabled,
          requests: state.requests.length})
        """)
      XCTAssertEqual(hung["footer"] as? String, "Not responding", "\(size.name): \(hung)")
      // The connection chip's facts name the timeout and the retained evidence.
      try await ui.click("#broker-status .ev-chip")
      let facts = try await ui.value("[...document.querySelectorAll('#broker-status .ev-panel dt, #broker-status .ev-panel dd')].map(item => item.textContent).join('|')") as? String ?? ""
      XCTAssertTrue(facts.contains("Backend|did not answer within 10 seconds"), "\(size.name): \(facts)")
      XCTAssertTrue(facts.contains("Evidence|last valid evidence retained"), "\(size.name): \(facts)")
      try await assertFullyVisible(ui, "#broker-status .ev-panel", "\(size.name) connection facts")
      try await ui.screenshot("status-connection-unresponsive-\(size.name)")
      try await ui.key(53, "\u{1b}")
      XCTAssertNotEqual(hung["badge"] as? String, "Probes stopped", "\(size.name): an unknown capture state outranks the stale stop: \(hung)")
      XCTAssertTrue((hung["notice"] as? String ?? "").contains("did not answer within 10 seconds"), "\(size.name): \(hung)")
      XCTAssertEqual(hung["stop"] as? Bool, true, "\(size.name): \(hung)")
      XCTAssertEqual(hung["clear"] as? Bool, true, "\(size.name): Clear is offered against an unresponsive backend: \(hung)")
      XCTAssertEqual(hung["requests"] as? Int, retained, "\(size.name): the last valid evidence was not kept: \(hung)")
      try await assertLayout(ui, "#screen-signals", "\(size.name) unresponsive Fingerprinting")
      try await ui.screenshot("event-poll-unresponsive-signals-\(size.name)")
      try await show(ui, "traffic")
      let notice = try await ui.value("document.querySelector('#network-notice').hidden ? '' : document.querySelector('#network-notice').textContent") as? String ?? ""
      XCTAssertTrue(notice.contains("did not answer within 10 seconds"), "\(size.name): Traffic names the timeout: \(notice)")
      try await assertInert(ui, "\(size.name) unresponsive Traffic")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) unresponsive Traffic")
      try await ui.screenshot("event-poll-unresponsive-traffic-\(size.name)")

      _ = try await ui.value("(__rebPollShim.hang = false, true)")
      try await ui.waitUntil("state.connection === 'broker-offline' && document.querySelector('#broker-status .ev-chip-text').textContent === 'Offline'",
        timeout: 20, "\(size.name): the poll did not recover")
    }
  }

  // Opens the bundled workspace through New Live Session and Continue Offline.
  @MainActor
  private func openOfflineWorkspace(_ ui: Harness) async throws {
    try await openStartPanel(ui)
    try await ui.click("#session-panel-offline")
    try await ui.waitUntil("document.querySelector('#session-panel').hidden", "Continue Offline did not close the start panel")
  }

  // New Live Session replaces the window's document. An unsaved API Collection
  // edit must be asked about first, Stay must keep the edit, the page and any
  // session, and a clean document must go straight to the start panel.
  @MainActor
  func test22NewLiveSessionAsksAboutUnsavedWork() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)
    let harnessURL = try XCTUnwrap(ui.webView.url)
    try await openOfflineWorkspace(ui)
    let workspaceURL = try XCTUnwrap(ui.webView.url)
    let dirty = try await ui.value(
      """
      (() => {
        showScreen('api-collection');
        const field = elements.collectionFolderVariables;
        field.value = '{"unsaved_rendered_check": "1"}';
        field.dispatchEvent(new Event('input', {bubbles: true}));
        return state.collectionFolderDirty;
      })()
      """)
    XCTAssertEqual(dirty as? Bool, true, "the folder editor marked its edit unsaved")
    let asked = try? await ui.value("hasUnsavedWork()")
    XCTAssertEqual(asked as? Bool, true, "the native shell's question counts an API Collection edit")
    let backstop = try chooseMenuItem("newLiveSession:")
    do {
      try await waitFor("the unsaved-work decision") {
        ui.window.attachedSheet.flatMap { button($0, "Start New Session") }?.isEnabled == true || ui.webView.url != workspaceURL
      }
      guard ui.webView.url == workspaceURL else {
        throw HarnessError("New Live Session replaced the page over unsaved work without asking")
      }
      let sheet = try XCTUnwrap(ui.window.attachedSheet)
      XCTAssertTrue(texts(sheet).contains("Start a new live session with unsaved or unconfirmed changes?"), "\(texts(sheet))")
      let waiting = try await ui.value("document.querySelector('#session-panel').hidden")
      XCTAssertEqual(waiting as? Bool, true, "the start panel waits for the decision")
      let stay = try XCTUnwrap(button(sheet, "Stay"))
      XCTAssertTrue(sheet.defaultButtonCell === (stay.cell as? NSButtonCell), "Stay is the Return default")
      XCTAssertEqual(button(sheet, "Start New Session")?.keyEquivalent, "", "the destructive choice has no key equivalent")
      try await Task.sleep(nanoseconds: 1_500_000_000)
      try ui.screenshot(window: sheet, "new-session-unsaved-prompt")
      stay.performClick(nil)
      try await waitFor("Stay dismissal") { ui.window.attachedSheet == nil }
      try await Task.sleep(nanoseconds: 1_000_000_000)
      let closed = try await ui.value("document.querySelector('#session-panel').hidden")
      XCTAssertEqual(closed as? Bool, true, "Stay does not open the start panel")
      XCTAssertEqual(ui.webView.url, workspaceURL, "Stay keeps the page")
      let kept = try await ui.value("state.collectionFolderDirty === true && elements.collectionFolderVariables.value.includes('unsaved_rendered_check')")
      XCTAssertEqual(kept as? Bool, true, "Stay keeps the unsaved edit")
      try await ui.screenshot("new-session-stay-keeps-edit")
    } catch {
      if let sheet = ui.window.attachedSheet { button(sheet, "Stay")?.performClick(nil) }
      backstop.invalidate()
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    backstop.invalidate()
    let clean = try await ui.value("(() => { elements.collectionDiscardFolder.click(); return hasUnsavedWork(); })()")
    XCTAssertEqual(clean as? Bool, false, "discarding the edit leaves no unsaved work")
    // A clean document the app loaded goes straight to the start panel.
    try await openOfflineWorkspace(ui)
    try await returnToHarness(ui, harnessURL)
  }

  // Open Recent Session lists the ended sessions under the session root and
  // opens one in the bundled workspace, which labels it as ended rather than
  // capturing and shows its evidence. New Live Session leaves it.
  @MainActor
  func test44OpenRecentSession() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let expected = try Expectations.load()
    let applicationMenu = try XCTUnwrap(NSApp.mainMenu?.items.first?.submenu)
    let open = try XCTUnwrap(applicationMenu.items.first { $0.title == "Open Session…" })
    XCTAssertEqual(open.keyEquivalent, "o", "Open Session… is Command-O")
    let recentItem = try XCTUnwrap(applicationMenu.items.first { $0.title == "Open Recent Session" })
    let recent = try XCTUnwrap(recentItem.submenu)
    recent.delegate?.menuNeedsUpdate?(recent)
    let sessions = recent.items.filter { $0.representedObject is URL }
    XCTAssertEqual(sessions.count, 1, "the one ended session is listed: \(recent.items.map(\.title))")
    let session = try XCTUnwrap(sessions.first)
    XCTAssertEqual((session.representedObject as? URL)?.standardizedFileURL.path,
      URL(fileURLWithPath: expected.recordedSession).standardizedFileURL.path)
    XCTAssertTrue(session.title.hasSuffix(")"), "the item names when it started and for how long: \(session.title)")
    XCTAssertTrue(recent.items.contains { $0.title == "Show Session Folders in Finder" }, "\(recent.items.map(\.title))")
    do {
      for size in windowSizes {
        try await ui.resize(width: size.width, height: size.height)
        _ = try? await ui.script("window.__rebOutgoingDocument = true; return true;")
        let index = recent.index(of: session)
        RunLoop.main.add(Timer(timeInterval: 0, repeats: false) { _ in recent.performActionForItem(at: index) }, forMode: .default)
        let ready = "window.__rebOutgoingDocument === undefined && location.protocol === 'reb:' && document.readyState === 'complete' "
          + "&& typeof state === 'object' && state.sessionEnded === true && state.requests.length > 0"
        let deadline = Date().addingTimeInterval(30)
        while (try? await ui.value(ready)) as? Bool != true {
          // The harness page cannot answer the close guard; leave it.
          if let sheet = ui.window.attachedSheet, let leave = button(sheet, "Open Session"), leave.isEnabled { leave.performClick(nil) }
          guard Date() < deadline else { throw HarnessError("\(size.name): the ended session did not open") }
          try await Task.sleep(nanoseconds: 100_000_000)
        }
        try await ui.settle()
        // The narrow sidebar is a rail that shows the status as a dot, so the
        // status is read from its text and its accessible name, not its layout.
        let shell = try await ui.json("({mode: document.querySelector('#session-mode').textContent, kind: document.querySelector('#session-mode').dataset.kind, capture: document.querySelector('.capture-state').textContent, label: document.querySelector('.capture-state').getAttribute('aria-label'), panel: document.querySelector('#session-panel').hidden})")
        XCTAssertEqual(shell["mode"] as? String, "Ended session", "\(size.name): \(shell)")
        XCTAssertEqual(shell["kind"] as? String, "ended", "\(size.name): \(shell)")
        XCTAssertTrue((shell["capture"] as? String ?? "").contains("Ended"), "\(size.name): not Capturing: \(shell)")
        XCTAssertTrue((shell["label"] as? String ?? "").contains("Ended"), "\(size.name): the rail's status is named: \(shell)")
        XCTAssertEqual(shell["panel"] as? Bool, true, "\(size.name): no start panel over the review: \(shell)")
        try await show(ui, "traffic")
        let rows = try await ui.value("document.querySelectorAll('#screen-traffic .request-row').length") as? Int ?? 0
        XCTAssertGreaterThan(rows, 0, "\(size.name): the session's requests are shown")
        try await assertLayout(ui, ".titlebar", "\(size.name) ended session titlebar")
        try await ui.screenshot("ended-session-review-\(size.name)")
        // The footer says in words whether the ended session holds everything
        // its capture produced. This folder holds no broker or receiver stop
        // record, so it can never read complete, and its panel names why.
        let chip = "#completeness-status .ev-chip"
        try await ui.waitUntil("document.querySelector('\(chip)')?.dataset.key === 'completeness'", "\(size.name): the completeness verdict did not show in the footer")
        let completeness = try await ui.json("""
          ({hidden: document.querySelector('#completeness-status').hidden, text: document.querySelector('\(chip)-text').textContent,
            tone: document.querySelector('\(chip)').dataset.tone, name: document.querySelector('\(chip)').getAttribute('aria-label'),
            clipped: [...document.querySelectorAll('.statusbar .ev-chip-text')].filter(text => text.scrollWidth > text.clientWidth).map(text => text.textContent)})
          """)
        let phrases = ["Not proven complete", "Capture incomplete"]
        XCTAssertEqual(completeness["hidden"] as? Bool, false, "\(size.name): \(completeness)")
        XCTAssertTrue(phrases.contains(completeness["text"] as? String ?? ""), "\(size.name): a session without stop records reads unproven or incomplete, never complete: \(completeness)")
        XCTAssertTrue(["limit", "loss"].contains(completeness["tone"] as? String ?? ""), "\(size.name): \(completeness)")
        XCTAssertEqual(completeness["clipped"] as? [String], [], "\(size.name): the footer's labels are not cut off: \(completeness)")
        try await assertLayout(ui, ".statusbar", "\(size.name) ended session status bar")
        // Enter opens the panel, which lists what is missing, worst first, and
        // Escape closes it and returns focus to the chip.
        _ = try await ui.value("(document.querySelector('\(chip)').focus(), true)")
        try await ui.key(36, "\r")
        try await ui.waitUntil("document.querySelector('\(chip)').getAttribute('aria-expanded') === 'true'", "\(size.name): Enter did not open the completeness chip")
        // Plain words under the certainty they have; the cause's own name is the label's tooltip.
        let missing = try await ui.json("""
          ({groups: [...document.querySelectorAll('#completeness-status .ev-panel-group')].map(group => group.textContent),
            labels: [...document.querySelectorAll('#completeness-status .ev-panel-label')].map(label => label.textContent),
            raw: [...document.querySelectorAll('#completeness-status .ev-panel-name')].map(name => document.getElementById(name.getAttribute('aria-describedby'))?.textContent ?? '')})
          """)
        let groups = missing["groups"] as? [String] ?? [], labels = missing["labels"] as? [String] ?? []
        XCTAssertTrue(["Missing", "Not proven"].contains(groups.first ?? ""), "\(size.name): the panel names what is missing first: \(missing)")
        XCTAssertFalse(labels.isEmpty || labels.contains { $0.contains("_") }, "\(size.name): no raw name stands in the words: \(missing)")
        XCTAssertTrue((missing["raw"] as? [String] ?? []).contains { $0.hasPrefix("broker_stop_missing: ") }, "\(size.name): the cause's name is in the tooltip: \(missing)")
        let lede = try await ui.value("document.querySelector('#completeness-status .ev-panel-lede')?.textContent ?? ''") as? String ?? ""
        XCTAssertFalse(lede.isEmpty, "\(size.name): the panel says in a sentence what the word means")
        try await assertFullyVisible(ui, "#completeness-status .ev-panel", "\(size.name) completeness panel")
        try await assertInert(ui, "\(size.name) completeness panel")
        try await ui.park()
        try await ui.waitUntil("document.querySelector('.ev-tip')?.hidden ?? true", "\(size.name): a hover tooltip stayed over the completeness panel")
        try await ui.screenshot("ended-session-completeness-\(size.name)")
        // The panel scrolls past what fits, so its layout is judged with its chip; the panel itself
        // was checked fully visible and inert above.
        try await lightScreenshot(ui, "ended-session-completeness", size.name, scope: "#completeness-status")
        try await ui.key(53, "\u{1b}")
        let closed = try await ui.json("({expanded: document.querySelector('\(chip)').getAttribute('aria-expanded'), focused: document.activeElement === document.querySelector('\(chip)')})")
        XCTAssertEqual(closed["expanded"] as? String, "false", "\(size.name): Escape closes the completeness panel: \(closed)")
        XCTAssertEqual(closed["focused"] as? Bool, true, "\(size.name): Escape returns focus to the chip: \(closed)")
        try await assertStoredReads(ui, size.name)
      }
      // New Live Session leaves the review for the configured workspace.
      try await openStartPanel(ui)
      let left = try await ui.value("state.sessionEnded") as? Bool
      XCTAssertEqual(left, false, "New Live Session leaves the ended session")
      try await ui.click("#session-panel-offline")
      try await ui.waitUntil("document.querySelector('#session-panel').hidden", "Continue Offline did not close the panel")
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    try await returnToHarness(ui, harnessURL)
  }

  // The stored window asks the backend it runs for what a live one reads over
  // HTTP: an ended session has its cross-references and its Flow graph.
  @MainActor
  private func assertStoredReads(_ ui: Harness, _ name: String) async throws {
    try await ui.click("#screen-traffic .request-row")
    try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(name): the request did not open")
    try await ui.key(7, "x")
    try await ui.waitUntil("/^\\d.* in/.test(document.querySelector('#xrefs-counts').textContent)", timeout: 30, "\(name): an ended session's cross-references did not load")
    try await ui.screenshot("ended-session-xrefs-\(name)")
    try await ui.click("#xrefs-close")
    try await show(ui, "backtrace")
    if try await ui.value("document.querySelector('#flow-pane-graph').dataset.shown !== 'true'") as? Bool == true { try await ui.click("#flow-tab-graph") }
    try await ui.waitUntil("['ready', 'empty', 'error', 'unavailable'].includes(document.querySelector('#flow-graph-host').dataset.state)", timeout: 60, "\(name): the Flow graph did not answer")
    let graph = try await ui.json("({state: document.querySelector('#flow-graph-host').dataset.state, text: document.querySelector('#flow-graph-host .flow-graph-state').innerText})")
    XCTAssertTrue(["ready", "empty"].contains(graph["state"] as? String ?? ""), "\(name): an ended session has its Flow graph: \(graph)")
    try await ui.screenshot("ended-session-flow-\(name)")
    try await show(ui, "traffic")
  }
}
