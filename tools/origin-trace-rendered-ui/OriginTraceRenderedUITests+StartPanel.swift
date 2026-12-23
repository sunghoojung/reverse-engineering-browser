import XCTest

extension OriginTraceRenderedUITests {
  // The start panel lists what the capture about to start will track, says
  // digests follow the mode, and removes a site. It is opened from the New
  // Live Session menu item, as a researcher opens it, and left offline.
  @MainActor
  func test19StartPanelListsSavedFunctions() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let expected = try Expectations.load()
    try await clearSavedSites(ui)
    // window.hsw by name and the then-callback around awb( by its byte offset.
    _ = try await ui.value(
      "fetch('/api/js-invocation-sites/actions', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({action: 'add', session_id: '1', artifact_id: '\(expected.invocationArtifactId)', name: 'window.hsw'})}).then(response => response.status)")
    _ = try await ui.value(
      """
      fetch('/api/artifacts/\(expected.invocationArtifactId)/content', {cache: 'no-store'}).then(response => response.text()).then(text =>
        fetch('/api/js-invocation-sites/actions', {method: 'POST', headers: {'Content-Type': 'application/json'},
          body: JSON.stringify({action: 'add', session_id: '1', artifact_id: '\(expected.invocationArtifactId)', byte_offset: new TextEncoder().encode(text.slice(0, text.indexOf('awb'))).length})}))
        .then(response => response.status)
      """)
    let seeded = try await savedSiteCount(ui)
    XCTAssertEqual(seeded, 2, "two sites are saved before the panel opens")
    do {
      try await openStartPanel(ui)
      var text = try await panelText(ui)
      XCTAssertTrue(text.contains("Tracking 2 functions"), "the panel counts the saved functions: \(text)")
      XCTAssertTrue(text.contains("window.hsw"), "the panel names each saved function")
      XCTAssertTrue(text.contains("Content mode can also record digests of their results"), "Content mode names its digests")
      let digests = try await ui.value("document.querySelector('#session-panel-option-invocation-digests')?.checked ?? null") as? Bool
      XCTAssertEqual(digests, true, "the digests are a checkbox in the panel, on by default, not an environment variable")
      XCTAssertFalse(text.contains("REB_"), "the panel names no environment variable: \(text)")
      XCTAssertTrue(text.contains("https://hcaptcha.test/glue.js"), "each site names its script")
      try await assertLayout(ui, "#session-panel", "start panel with saved functions")
      try await assertInert(ui, "start panel with saved functions")
      try await ui.reveal("#session-panel .session-panel-site-list", block: "end")
      try await ui.screenshot("start-panel-tracking")
      try await ui.click("#session-panel .session-panel-mode[data-mode='metadata']")
      text = try await panelText(ui)
      XCTAssertTrue(text.contains("Metadata mode records no settled-value digests"), "Metadata mode records no digests: \(text)")
      let metadataDigests = try await ui.value("document.querySelector('#session-panel-option-invocation-digests') === null") as? Bool
      XCTAssertEqual(metadataDigests, true, "Metadata offers no digests")
      try await ui.click("#session-panel button[aria-label=\"Remove window.hsw\"]")
      try await ui.waitUntil("document.querySelector('#session-panel').innerText.includes('Tracking 1 function')", "Remove updates the count")
      text = try await panelText(ui)
      XCTAssertFalse(text.contains("window.hsw"), "the removed site is gone: \(text)")
      XCTAssertTrue(text.contains("Metadata mode records no settled-value digests"), "Remove keeps the chosen mode: \(text)")
      let file = try String(contentsOfFile: expected.invocationSiteStore, encoding: .utf8)
      let sites = (try JSONSerialization.jsonObject(with: Data(file.utf8)) as? [String: Any])?["sites"] as? [Any]
      XCTAssertEqual(sites?.count, 1, "Remove rewrites the saved site file at once")
      try await assertLayout(ui, "#session-panel", "start panel after Remove")
      try await ui.reveal("#session-panel .session-panel-site-list", block: "end")
      try await ui.screenshot("start-panel-tracking-removed")
      try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
      try await ui.click("#session-panel-offline")
      try await ui.waitUntil("document.querySelector('#session-panel').hidden", "Continue Offline closes the panel")
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    // New Live Session loaded the offline workspace; return to the harness.
    ui.webView.load(URLRequest(url: harnessURL))
    try await ui.waitForInitialLoad()
    try await ui.reload()
    let remaining = try await savedSiteCount(ui)
    XCTAssertEqual(remaining, 1, "the backend reads the set the panel wrote")
    try await clearSavedSites(ui)
  }

  @MainActor
  func panelText(_ ui: Harness) async throws -> String {
    try await ui.value("document.querySelector('#session-panel')?.innerText ?? ''") as? String ?? ""
  }

  // Chooses New Live Session, as a researcher does, and waits for the start
  // panel in the bundled workspace. The close guard trusts only a document
  // the app loaded itself; earlier tests return to the harness page directly,
  // which then cannot answer, so that question is answered deliberately.
  @MainActor
  func openStartPanel(_ ui: Harness) async throws {
    var backstop: Timer?
    defer { backstop?.invalidate() }
    try await awaitStartPanel(ui) { backstop = try self.chooseMenuItem("newLiveSession:") }
  }

  @MainActor
  private func awaitStartPanel(_ ui: Harness, _ open: () async throws -> Void) async throws {
    // New Live Session always loads the bundled workspace again, so wait for
    // a document other than this one.
    _ = try? await ui.script("window.__rebOutgoingDocument = true; return true;")
    try await open()
    let ready = "window.__rebOutgoingDocument === undefined && location.protocol === 'reb:' && document.readyState === 'complete' "
      + "&& typeof state === 'object' && state.apiCollectionLoaded && document.querySelector('#session-panel')?.dataset.state === 'choose'"
    let deadline = Date().addingTimeInterval(30)
    var answered = false
    while (try? await ui.value(ready)) as? Bool != true {
      if !answered, let sheet = ui.window.attachedSheet, let start = button(sheet, "Start New Session"), start.isEnabled {
        XCTAssertTrue(texts(sheet).contains("Couldn’t check for unsaved work"), "\(texts(sheet))")
        start.performClick(nil)
        answered = true
      }
      guard Date() < deadline else {
        if let sheet = ui.window.attachedSheet { button(sheet, "Stay")?.performClick(nil) }
        throw HarnessError("the start panel did not open in the bundled workspace")
      }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
    try await ui.settle()
  }

  // The panel sits inside the workspace beside the sidebar and under the
  // titlebar, with nothing clipped, its actions in view and its focus shown.
  @MainActor
  func assertStartPanelFits(_ ui: Harness, _ context: String) async throws {
    try await assertLayout(ui, "#session-panel", context)
    let geometry = try await ui.json("""
      (() => { const box = selector => document.querySelector(selector).getBoundingClientRect().toJSON();
        return {panel: box('#session-panel'), workspace: box('#workspace'), titlebar: box('.titlebar'), sidebar: box('#sidebar')}; })()
      """)
    print("RENDERED_UI_START_PANEL \(context) \(geometry)")
    let panel = geometry["panel"] as? [String: Double] ?? [:]
    let workspace = geometry["workspace"] as? [String: Double] ?? [:]
    XCTAssertGreaterThanOrEqual(panel["left"] ?? -1, (workspace["left"] ?? 0) - 1, "\(context): the panel stays in the workspace: \(geometry)")
    XCTAssertLessThanOrEqual(panel["right"] ?? .infinity, (workspace["right"] ?? 0) + 1, "\(context): \(geometry)")
    XCTAssertGreaterThanOrEqual(panel["top"] ?? -1, (geometry["titlebar"] as? [String: Double])?["bottom"] ?? 0, "\(context): under the titlebar: \(geometry)")
    XCTAssertLessThanOrEqual(panel["bottom"] ?? .infinity, (workspace["bottom"] ?? 0) + 1, "\(context): \(geometry)")
    XCTAssertGreaterThanOrEqual(panel["left"] ?? -1, (geometry["sidebar"] as? [String: Double])?["right"] ?? 0, "\(context): clear of the sidebar: \(geometry)")
    for selector in ["#session-panel .session-panel-title", "#session-panel .session-panel-action-row"] {
      let exists = try await ui.value("Boolean(document.querySelector(\(String(reflecting: selector))))") as? Bool
      if exists == true { try await assertFullyVisible(ui, selector, "\(context) \(selector)") }
    }
  }

  // The start panel's session options at both window sizes and in both
  // themes: the browser profile with the research profile's folder, Advanced
  // options by keyboard with a visible ring on each, a dependent option, the
  // count of changed options, and the choices Start saves for the next app run
  // and holds for this one. The named Brave does not exist, so nothing
  // launches. The defaults are chosen again at the end, so later tests see
  // the panel as a first run does.
  @MainActor
  func test43StartPanelSessionOptions() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let expected = try Expectations.load()
    try await clearSavedSites(ui)
    let focus = { try await ui.json("__rebUiProbe.focusState()") }
    let checked = "Object.fromEntries([...document.querySelectorAll('#session-panel input[id^=\"session-panel-option-\"]')].map(box => [box.id.replace('session-panel-option-', ''), box.checked]))"
    let advancedKeys = ["shields-lists", "request-stacks", "promise-stacks", "wasm-dispatch", "wasm-every-record", "ignore-debugger-statements", "native-debugger",
                        "light-recording", "complete-recording", "document-start", "canvas-images", "browser-internal", "extension-traffic"]
    let startFails = { (name: String) in
      try await ui.click("#session-panel-start")
      try await ui.waitUntil("document.querySelector('#session-panel')?.dataset.state === 'failed'", "\(name): Start did not report its failure")
      try await ui.click("#session-panel-offline")
      try await ui.waitUntil("document.querySelector('#session-panel').hidden", "\(name): Continue Offline did not close the panel")
    }
    do {
      for size in windowSizes {
        let name = size.name
        try await ui.resize(width: size.width, height: size.height)
        try await openStartPanel(ui)
        try await ui.activate()
        if try await ui.value("document.querySelector('#session-panel-mode-content').checked") as? Bool != true {
          try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
        }
        // The profile: shared by default, with its folder, never the Keychain.
        let profile = try await ui.value("document.querySelector('#session-panel .session-panel-profile').innerText") as? String ?? ""
        XCTAssertTrue(profile.contains("Fresh profile") && profile.contains("Sessions share the research profile")
          && profile.contains("Library/Application Support/Origin Trace/research-profiles/default"), "\(name): \(profile)")
        let collapsed = try await ui.json("({expanded: document.querySelector('#session-panel-advanced').getAttribute('aria-expanded'), options: \(checked)})")
        XCTAssertEqual(collapsed["expanded"] as? String, "false", "\(name): Advanced options starts collapsed: \(collapsed)")
        XCTAssertEqual((collapsed["options"] as? [String: Bool])?.keys.sorted(), ["fresh-profile"], "\(name): \(collapsed)")
        try await assertStartPanelFits(ui, "\(name) start panel profile")

        // Keyboard: the toggle opens the list, and every option is a stop
        // with a visible ring, in the order shown.
        _ = try await ui.value("(document.querySelector('#session-panel-advanced').focus(), true)")
        try await ui.key(49, " ")
        try await ui.waitUntil("document.querySelector('#session-panel-advanced').getAttribute('aria-expanded') === 'true'", "\(name): Space did not open Advanced options")
        let opened = try await focus()
        XCTAssertEqual(opened["id"] as? String, "session-panel-advanced", "\(name): focus stays on the toggle: \(opened)")
        for key in advancedKeys {
          try await ui.tab()
          let stop = try await focus()
          XCTAssertEqual(stop["id"] as? String, "session-panel-option-\(key)", "\(name): \(stop)")
          XCTAssertEqual(stop["focusVisible"] as? Bool, true, "\(name): \(stop)")
          XCTAssertEqual(stop["inViewport"] as? Bool, true, "\(name): the panel scrolls each option into view: \(stop)")
          let ring = try await ui.value("""
            (() => { const shown = getComputedStyle(document.activeElement);
              return shown.outlineStyle !== 'none' && parseFloat(shown.outlineWidth) > 0; })()
            """) as? Bool
          XCTAssertEqual(ring, true, "\(name): a focus ring shows around \(key)")
        }
        try await ui.tab()
        let after = try await focus()
        XCTAssertEqual(after["id"] as? String, "session-panel-offline", "\(name): the actions follow the options: \(after)")
        let defaults = try await ui.json(checked)
        XCTAssertEqual(defaults as? [String: Bool], ["fresh-profile": false, "shields-lists": false,
          "request-stacks": true, "promise-stacks": false, "wasm-dispatch": true,
          "wasm-every-record": false,
          "ignore-debugger-statements": true, "native-debugger": false, "light-recording": false, "complete-recording": false, "document-start": true, "canvas-images": true,
          "browser-internal": false, "extension-traffic": false],
          "\(name): app sessions start with the defaults: \(defaults)")
        let text = try await panelText(ui)
        XCTAssertFalse(text.contains("REB_"), "\(name): the panel names no environment variable: \(text)")
        _ = try await ui.reveal("#session-panel .session-panel-advanced", block: "start")
        try await assertStartPanelFits(ui, "\(name) start panel advanced")
        try await ui.screenshot("start-panel-advanced-\(name)")
        try await lightScreenshot(ui, "start-panel-advanced", name, scope: "#session-panel")

        // Metadata keeps no Canvas images, so it does not offer them.
        try await ui.click("#session-panel .session-panel-mode[data-mode='metadata']")
        let metadata = try await ui.json(checked)
        XCTAssertNil(metadata["canvas-images"], "\(name): Metadata offers no Canvas images: \(metadata)")
        try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
        try await ui.click("#session-panel-advanced")
        try await startFails(name)
      }

      // Complete recording shows what it brings as on and held, and turning it
      // off leaves every other choice as it was.
      try await openStartPanel(ui)
      try await ui.click("#session-panel-advanced")
      try await ui.click("#session-panel-option-request-stacks")
      let before = try await ui.json(checked)
      try await ui.click("#session-panel-option-complete-recording")
      try await ui.click("#session-panel-option-request-stacks")
      let complete = try await ui.json(checked)
      for key in ["complete-recording", "request-stacks"] {
        XCTAssertEqual(complete[key] as? Bool, true, "complete recording keeps \(key) on: \(complete)")
      }
      for key in ["wasm-dispatch", "wasm-every-record"] {
        XCTAssertEqual(complete[key] as? Bool, false, "complete recording leaves \(key) off: \(complete)")
      }
      let part = try await panelText(ui)
      XCTAssertTrue(part.contains("Part of complete recording; turn that off to change it."), "a held option says why: \(part)")
      XCTAssertTrue(part.contains("A complete recording holds every branch and takes no samples"), "sampling says why it is off: \(part)")
      _ = try await ui.reveal("#session-panel-option-complete-recording", block: "center")
      try await assertStartPanelFits(ui, "start panel complete recording")
      try await ui.screenshot("start-panel-complete-recording")
      // A light recording takes the place of the complete one, without samples.
      try await ui.click("#session-panel-option-light-recording")
      let light = try await ui.json(checked)
      XCTAssertEqual(light["light-recording"] as? Bool, true, "light recording is chosen: \(light)")
      for key in ["complete-recording", "wasm-dispatch", "wasm-every-record"] {
        XCTAssertEqual(light[key] as? Bool, false, "light recording leaves \(key) off: \(light)")
      }
      let unsampled = try await panelText(ui)
      XCTAssertTrue(unsampled.contains("A light recording takes no samples"), "sampling says why it is off: \(unsampled)")
      _ = try await ui.reveal("#session-panel-option-light-recording", block: "center")
      try await assertStartPanelFits(ui, "start panel light recording")
      try await ui.screenshot("start-panel-light-recording")
      try await ui.click("#session-panel-option-light-recording")
      let after = try await ui.json(checked)
      XCTAssertEqual(after as? [String: Bool], before as? [String: Bool], "turning the recordings off brings the earlier choices back: \(after)")
      try await ui.click("#session-panel-option-request-stacks")

      // Choose: Promise stacks brings request stacks with it, and loses them
      // with them; Wasm off, browser-internal traffic on, Fresh profile, the
      // filter lists of Shields, and the pausing debugger experiment, which says
      // what pausing does.
      try await ui.click("#session-panel-option-request-stacks")
      try await ui.click("#session-panel-option-promise-stacks")
      var chosen = try await ui.json(checked)
      XCTAssertEqual(chosen["request-stacks"] as? Bool, true, "Promise stacks turns request stacks on: \(chosen)")
      try await ui.click("#session-panel-option-request-stacks")
      chosen = try await ui.json(checked)
      XCTAssertEqual(chosen["promise-stacks"] as? Bool, false, "request stacks off takes Promise stacks with them: \(chosen)")
      for key in ["request-stacks", "promise-stacks", "wasm-dispatch", "browser-internal", "native-debugger", "fresh-profile", "shields-lists"] {
        try await ui.click("#session-panel-option-\(key)")
      }
      let count = try await ui.value("document.querySelector('#session-panel-advanced').innerText") as? String ?? ""
      XCTAssertTrue(count.contains("5 changed"), "the toggle counts the changed options: \(count)")
      let fresh = try await panelText(ui)
      XCTAssertTrue(fresh.contains("The research profile is left as it is"), "Fresh profile says what it leaves: \(fresh)")
      XCTAssertTrue(fresh.contains("Shields filter lists") && fresh.contains("Blocked scripts do not run"), "the filter lists say what they change: \(fresh)")
      XCTAssertTrue(fresh.contains("Pausing debugger (experiment)") && fresh.contains("the page can detect it")
        && fresh.contains("never for passive observation"), "the experiment says what pausing does: \(fresh)")
      XCTAssertTrue(fresh.contains("Complete recording (experiment)") && fresh.contains("a script can notice that")
        && fresh.contains("many gigabytes of disk") && fresh.contains("never for passive observation of public pages"),
        "complete recording says what it costs and where it may be used: \(fresh)")
      try await assertStartPanelFits(ui, "start panel chosen options")
      try await ui.screenshot("start-panel-options-chosen")
      try await ui.click("#session-panel .session-panel-mode[data-mode='metadata']")
      try await startFails("chosen")

      // Saved for the next app run as chosen, except Fresh profile and the
      // filter lists, which are for this run only: a later run's automatic
      // session keeps the sign-ins and loads what the page asks for.
      // The pausing debugger experiment is never saved.
      let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.sessionPreferences))) as? [String: Any]
      XCTAssertEqual(saved?["version"] as? Int, 1, "\(String(describing: saved))")
      XCTAssertEqual(saved?["mode"] as? String, "metadata", "\(String(describing: saved))")
      XCTAssertEqual(saved?["options"] as? [String: Bool], ["request_stacks": true, "promise_stacks": true,
        "wasm_dispatch": false, "wasm_every_record": false, "ignore_debugger_statements": true, "canvas_images": true, "invocation_digests": true,
        "document_start": true, "browser_internal": true, "extension_traffic": false], "the saved options: \(String(describing: saved))")
      let mode = (try FileManager.default.attributesOfItem(atPath: expected.sessionPreferences)[.posixPermissions] as? NSNumber)?.intValue
      XCTAssertEqual(mode, 0o600, "the saved choices are the researcher's alone")

      // Held for this run: the panel opens with them.
      try await openStartPanel(ui)
      let held = try await ui.json("({mode: document.querySelector('#session-panel input[name=\"session-panel-mode\"]:checked')?.value, options: \(checked), toggle: document.querySelector('#session-panel-advanced').innerText})")
      XCTAssertEqual(held["mode"] as? String, "metadata", "\(held)")
      XCTAssertEqual((held["options"] as? [String: Bool])?["fresh-profile"], true, "\(held)")
      XCTAssertTrue((held["toggle"] as? String ?? "").contains("changed"), "\(held)")
      // The pausing debugger experiment held only for the session it was
      // chosen for, so the next panel opens with it off. Advanced options
      // stays open for the defaults below.
      try await ui.click("#session-panel-advanced")
      let heldAdvanced = try await ui.json(checked)
      XCTAssertEqual(heldAdvanced["native-debugger"] as? Bool, false,
        "the pausing debugger experiment held only for the session it was chosen for: \(heldAdvanced)")
      XCTAssertEqual(heldAdvanced["shields-lists"] as? Bool, true, "the filter lists stay chosen for this app run: \(heldAdvanced)")

      // The defaults again, saved, for the tests that follow.
      try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
      for key in ["promise-stacks", "wasm-dispatch", "browser-internal", "fresh-profile", "shields-lists"] {
        try await ui.click("#session-panel-option-\(key)")
      }
      try await startFails("defaults")
      let restored = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.sessionPreferences))) as? [String: Any]
      XCTAssertEqual(restored?["mode"] as? String, "content", "\(String(describing: restored))")
      XCTAssertEqual((restored?["options"] as? [String: Bool])?.filter { $0.value }.keys.sorted(),
        ["canvas_images", "document_start", "ignore_debugger_statements", "invocation_digests", "request_stacks", "wasm_dispatch"],
        "\(String(describing: restored))")
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    try await returnToHarness(ui, harnessURL)
  }

  // The start panel through a whole decision at both window sizes. The harness
  // names a REB_BRAVE_BINARY that does not exist, so Start fails at once and
  // nothing launches. The panel must fit, reach every control by keyboard with
  // visible focus, offer no Keychain choice, start with the mode chosen by
  // keyboard, come back as a failure with Retry focused and that same mode,
  // fail afresh on Retry, and leave the offline workspace on Continue Offline.
  @MainActor
  func test27StartPanelStartRetryAndKeyboard() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    // No saved sites, so the panel's controls are the same whatever ran before.
    try await clearSavedSites(ui)
    let focus = { try await ui.json("__rebUiProbe.focusState()") }
    // Normal chooses Metadata; narrow, opened with that mode remembered for
    // the run, chooses Content again.
    let plans: [(size: (name: String, width: CGFloat, height: CGFloat), from: String, to: String, arrow: UInt16)] = [
      (windowSizes[0], "content", "metadata", 125), (windowSizes[1], "metadata", "content", 126),
    ]
    do {
      for plan in plans {
        let name = plan.size.name
        try await ui.resize(width: plan.size.width, height: plan.size.height)
        try await openStartPanel(ui)
        try await ui.activate()
        let opened = try await ui.json(
          "({mode: document.querySelector('#session-panel input[name=\"session-panel-mode\"]:checked')?.value, checkboxes: document.querySelectorAll('#session-panel input[type=checkbox]:not([id^=\"session-panel-option-\"])').length, keychain: /keychain/i.test(document.querySelector('#session-panel').innerText)})")
        XCTAssertEqual(opened["mode"] as? String, plan.from, "\(name): the panel opens with this run's last mode: \(opened)")
        XCTAssertEqual(opened["checkboxes"] as? Int, 0, "\(name): the panel has no Keychain checkbox: \(opened)")
        XCTAssertEqual(opened["keychain"] as? Bool, false, "\(name): the panel says nothing about the Keychain: \(opened)")
        let initial = try await focus()
        XCTAssertEqual(initial["id"] as? String, "session-panel-start", "\(name): Start Session is focused, as the alert's default was: \(initial)")
        try await assertStartPanelFits(ui, "\(name) start panel")
        try await ui.screenshot("start-panel-\(name)")

        // Shift+Tab walks back through every control to the chosen mode.
        var stops: [String] = []
        for _ in 0..<10 {
          try await ui.tab(shift: true)
          let stop = try await focus()
          stops.append(stop["id"] as? String ?? "\(stop["element"] ?? "?")")
          XCTAssertEqual(stop["focusVisible"] as? Bool, true, "\(name): \(stop)")
          // A mode input draws its ring on the whole option card.
          let ring = try await ui.value("""
            (() => { const focused = document.activeElement;
              const shown = getComputedStyle(focused.closest('.session-panel-mode') ?? focused);
              return shown.outlineStyle !== 'none' && parseFloat(shown.outlineWidth) > 0; })()
            """) as? Bool
          XCTAssertEqual(ring, true, "\(name): a focus ring shows around \(stop)")
          XCTAssertEqual(stop["inViewport"] as? Bool, true, "\(name): \(stop)")
          if stops.last?.hasPrefix("session-panel-mode-") == true { break }
        }
        print("RENDERED_UI_START_PANEL_FOCUS \(name) \(stops)")
        // Content keeps every body whole, so neither mode has a field between
        // the mode and the session options. Advanced options stays collapsed.
        let options = ["session-panel-advanced", "session-panel-option-fresh-profile"]
        XCTAssertEqual(stops, ["session-panel-offline"] + options + ["session-panel-mode-\(plan.from)"],
          "\(name): the panel's controls in reverse order")
        try await ui.screenshot("start-panel-focus-\(name)")
        // Arrow keys choose within the mode group.
        try await ui.key(plan.arrow, plan.arrow == 125 ? "\u{F701}" : "\u{F700}")
        let moved = try await ui.json(
          "({focus: document.activeElement?.id, text: document.querySelector('#session-panel').innerText})")
        XCTAssertEqual(moved["focus"] as? String, "session-panel-mode-\(plan.to)", "\(name): the arrow moved the choice: \(moved)")
        for _ in 0..<4 { try await ui.tab() }
        let start = try await focus()
        XCTAssertEqual(start["id"] as? String, "session-panel-start", "\(name): Tab returns to Start Session: \(start)")
        try await ui.screenshot("start-panel-chosen-\(name)")

        // Return starts; the named Brave does not exist, so the start fails.
        try await ui.key(36, "\r")
        try await ui.waitUntil("document.querySelector('#session-panel')?.dataset.state === 'failed'", "\(name): Start did not report its failure")
        let failure = try await panelText(ui)
        let chosen = "\(plan.to == "metadata" ? "Metadata only" : "Content (default)")."
        XCTAssertTrue(failure.contains("Live session unavailable"), "\(name): \(failure)")
        XCTAssertTrue(failure.contains("REB_BRAVE_BINARY names"), "\(name): the failure names the cause: \(failure)")
        XCTAssertTrue(failure.contains("Retry starts a new session with the same capture mode: \(chosen)"),
          "\(name): native started with the mode chosen in the panel: \(failure)")
        let retryFocus = try await focus()
        XCTAssertEqual(retryFocus["id"] as? String, "session-panel-retry", "\(name): Retry is focused: \(retryFocus)")
        try await assertStartPanelFits(ui, "\(name) start failure")
        try await ui.screenshot("start-panel-failure-\(name)")

        // Return on Retry starts again and reports a fresh failure.
        _ = try await ui.value("(document.querySelector('#session-panel-failure').dataset.earlier = 'true', true)")
        try await ui.key(36, "\r")
        try await ui.waitUntil(
          "document.querySelector('#session-panel')?.dataset.state === 'failed' && document.querySelector('#session-panel-failure')?.dataset.earlier === undefined",
          "\(name): Retry did not start again")
        let retried = try await panelText(ui)
        XCTAssertTrue(retried.contains("Retry starts a new session with the same capture mode: \(chosen)"), "\(name): Retry keeps the mode: \(retried)")
        let again = try await focus()
        XCTAssertEqual(again["id"] as? String, "session-panel-retry", "\(name): Retry is focused again: \(again)")

        try await ui.click("#session-panel-offline")
        try await ui.waitUntil("document.querySelector('#session-panel').hidden", "\(name): Continue Offline did not close the panel")
        let after = try await ui.json("({protocol: location.protocol, focus: __rebUiProbe.focusState().element})")
        XCTAssertEqual(after["protocol"] as? String, "reb:", "\(name): the offline workspace stays: \(after)")
        XCTAssertNotEqual(after["focus"] as? String, "body", "\(name): focus returns to the workspace: \(after)")
        try await ui.screenshot("start-panel-offline-\(name)")
        try await assertSessionStart(ui, name)
      }
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    try await returnToHarness(ui, harnessURL)
  }

  // After Continue Offline no session is open: Start a session stands at the
  // top of the sidebar, also in the collapsed rail, and opens the same choices
  // from the keyboard. The state it replaces returns with a session.
  @MainActor
  private func assertSessionStart(_ ui: Harness, _ name: String) async throws {
    try await ui.waitUntil("!document.querySelector('#session-start').hidden && document.querySelector('#capture-state').hidden",
      "\(name): the empty window did not offer a session")
    try await assertFullyVisible(ui, "#session-start", "\(name) Start a session")
    try await assertLayout(ui, ".sidebar", "\(name) sidebar with Start a session")
    let button = try await ui.json("({label: document.querySelector('#session-start').getAttribute('aria-label'), words: document.querySelector('#session-start .nav-label').textContent, status: document.querySelector('#broker-status').innerText})")
    XCTAssertEqual(button["label"] as? String, "Start a session. No session is open.", "\(name): \(button)")
    XCTAssertTrue((button["status"] as? String ?? "").contains("No session"), "\(name): one name for the state: \(button)")
    _ = try await ui.value("(document.querySelector('#session-start').focus({focusVisible: true}), true)")
    try await ui.screenshot("start-a-session-\(name)")
    try await lightScreenshot(ui, "start-a-session", name, scope: ".sidebar")
    // Return loads the workspace again, so the key must not wait for this
    // document to settle: it can be gone before the wait ends.
    try await awaitStartPanel(ui) { try await ui.key(36, "\r", settling: false) }
    let focused = try await ui.value("document.activeElement?.id") as? String ?? ""
    XCTAssertEqual(focused, "session-panel-start", "\(name): the choices have the keyboard")
    try await ui.click("#session-panel-offline")
    try await ui.waitUntil("document.querySelector('#session-panel').hidden && !document.querySelector('#session-start').hidden", "\(name): Continue Offline did not return to Start a session")
  }

  // A Content session keeps every body whole: the start panel offers the mode
  // and the session options but no size or media choice, says the free-disk
  // reserve is the only bound, and native refuses the removed budget and media
  // keys. Both window sizes and both
  // themes. Traffic then names bodies the disk reserve refused and an older
  // browser's budget refusals in its footer, and the General, Payload and
  // Response tabs say why, naming no control to raise.
  @MainActor
  func test36StartPanelContentWithoutLimits() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let expected = try Expectations.load()
    try await clearSavedSites(ui)
    let diskNote = "Content stays on this Mac with the session and has no size limit. Capture keeps 4 GiB of disk free by default "
      + "and names each body it could not store."
    let panelState = """
      ({state: document.querySelector('#session-panel')?.dataset.state,
        inputs: [...document.querySelectorAll('#session-panel input:not([id^="session-panel-option-"])')].map(input => input.type)})
      """
    // Both themes, set the way the theme toggle sets it.
    let theme = { (light: Bool) in
      _ = try await ui.value(light ? """
        (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null; document.documentElement.dataset.theme = 'light';
          await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
        """ : """
        (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
          else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
        """)
    }
    do {
      for (index, size) in windowSizes.enumerated() {
        let name = size.name
        try await ui.resize(width: size.width, height: size.height)
        try await openStartPanel(ui)
        try await ui.activate()
        if try await ui.value("document.querySelector('#session-panel-mode-content').checked") as? Bool != true {
          try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
        }
        let opened = try await ui.json(panelState)
        XCTAssertEqual(opened["inputs"] as? [String], ["radio", "radio"], "\(name): besides the session options, the capture mode is the only choice: \(opened)")
        let text = try await panelText(ui)
        XCTAssertTrue(text.contains(diskNote), "\(name): Content names the disk reserve: \(text)")
        XCTAssertTrue(text.contains("every response body whole with media and fonts"), "\(name): \(text)")
        for removed in ["budget", "Budget", "Capture media and fonts", "Content limits", "16 MiB"] {
          XCTAssertFalse(text.contains(removed), "\(name): the panel no longer says \(removed): \(text)")
        }
        XCTAssertNil(text.range(of: "keychain", options: .caseInsensitive), "\(name): no Keychain choice: \(text)")
        try await assertStartPanelFits(ui, "\(name) start panel content")
        try await ui.screenshot("start-panel-content-\(name)")
        try await theme(true)
        try await assertLayout(ui, "#session-panel", "\(name) start panel content light")
        try await ui.screenshot("start-panel-content-light-\(name)")
        try await theme(false)
        // Native takes the session options and the mode alone; the removed keys
        // are refused as any other key. Each start names every session option,
        // as the page's does, so the removed keys are what native refuses.
        let native = try await ui.json("""
          (async () => { const post = message => webkit.messageHandlers.rebSession.postMessage(message);
            const panel = await post({op: 'state'});
            const options = Object.fromEntries(Object.entries(panel.options).map(([key, option]) => [key, option.value]));
            const ask = body => post({op: 'start', options, ...body}).then(() => 'accepted', error => error.message);
            return {request: await ask({mode: 'content', request_content_budget_mib: 256}),
              response: await ask({mode: 'content', response_body_budget_mib: 512}),
              media: await ask({mode: 'metadata', response_media: true}),
              missing: await ask({}),
              stale: await ask({mode: 'metadata', defaults: panel.defaults + 1}),
              unnamed: await ask({mode: 'metadata'})}; })()
          """)
        for key in ["request", "response", "media"] {
          XCTAssertEqual(native[key] as? String, "The start panel offers only the capture mode.", "\(name): \(key): \(native)")
        }
        XCTAssertEqual(native["missing"] as? String, "Choose Content or Metadata only.", "\(name): \(native)")
        // A start must name the capture defaults the panel showed (Settings
        // may have replaced them since).
        for key in ["stale", "unnamed"] {
          XCTAssertEqual(native[key] as? String,
            "Settings changed the capture defaults, and the panel shows them now. Check them, then start again.", "\(name): \(key): \(native)")
        }
        try await Task.sleep(nanoseconds: 500_000_000)
        let stillOpen = try await ui.json(panelState)
        XCTAssertEqual(stillOpen["state"] as? String, "choose", "\(name): a refused start launches nothing: \(stillOpen)")

        if index == 0 {
          try await ui.click("#session-panel-start")
          try await ui.waitUntil("document.querySelector('#session-panel')?.dataset.state === 'failed'", "\(name): Start did not report its failure")
          let failure = try await panelText(ui)
          XCTAssertTrue(failure.contains("Retry starts a new session with the same capture mode: Content (default)."), "\(name): \(failure)")
          XCTAssertNil(failure.range(of: "limit|budget", options: [.regularExpression, .caseInsensitive]), "\(name): \(failure)")
          try await assertStartPanelFits(ui, "\(name) content start failure")
          try await ui.screenshot("start-panel-content-failure-\(name)")
        } else {
          // Metadata keeps no content, so it names no reserve.
          try await ui.click("#session-panel .session-panel-mode[data-mode='metadata']")
          let metadataText = try await panelText(ui)
          XCTAssertFalse(metadataText.contains(diskNote), "\(name): \(metadataText)")
          try await assertStartPanelFits(ui, "\(name) metadata start panel")
          try await ui.screenshot("start-panel-metadata-\(name)")
          try await ui.click("#session-panel-start")
          try await ui.waitUntil("document.querySelector('#session-panel')?.dataset.state === 'failed'", "\(name): Start did not report its failure")
          let failure = try await panelText(ui)
          XCTAssertTrue(failure.contains("the same capture mode: Metadata only."), "\(name): \(failure)")
        }
        try await ui.click("#session-panel-offline")
        try await ui.waitUntil("document.querySelector('#session-panel').hidden", "\(name): Continue Offline did not close the panel")
      }
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    try await returnToHarness(ui, harnessURL)

    // Traffic: the fixture's disk reserve row, a POST whose body and response
    // the receiver refused, and its older budget row, a POST whose target,
    // body and response an older browser's budgets refused. The counts are the
    // summary's (two disk reserve records, three budget records), not the
    // loaded rows'.
    let footerText = "Disk reserve reached: 2 bodies not stored, to keep the free-disk reserve. Free disk space to keep later bodies · "
      + "Older content budget: 3 bodies or URLs not kept by the browser that recorded this session. Current capture keeps every body whole."
    let olderBudget = "the request content budget was used, a limit of the browser that recorded this session. Current capture keeps every body and target whole"
    let diskRefusal = "storing it would have left less free disk than the artifact receiver's reserve. Free disk space to keep later bodies."
    for size in windowSizes {
      let traffic = try await prepare(size)
      try await show(traffic, "traffic")
      let line = "document.querySelector('#request-not-kept-text')"
      try await traffic.waitUntil("!document.querySelector('#request-not-kept').hidden && \(line).textContent.includes('Older content budget')",
        "\(size.name): the footer did not name the bodies not kept")
      let footer = try await traffic.value("\(line).textContent") as? String ?? ""
      XCTAssertEqual(footer, footerText, "\(size.name): footer")
      try await assertLayout(traffic, "#screen-traffic .request-window", "\(size.name) not-kept footer")
      try await assertFullyVisible(traffic, "#request-not-kept-text", "\(size.name) not-kept footer")
      try await traffic.screenshot("traffic-not-kept-footer-\(size.name)")
      // The disk reserve row: Payload and Response say the reserve refused them.
      try await traffic.click("#screen-traffic .request-row", containing: expected.diskReserveHost)
      try await traffic.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(size.name): request detail did not open")
      try await traffic.click("#inspector-tab-payload")
      try await traffic.waitUntil("(document.querySelector('#payload-inspector')?.innerText ?? '').includes('Not captured')", "\(size.name): Payload did not say why")
      let reservedPayload = try await traffic.value("document.querySelector('#payload-inspector').innerText") as? String ?? ""
      XCTAssertTrue(reservedPayload.contains("Not captured: \(diskRefusal)"), "\(size.name): Payload: \(reservedPayload)")
      try await assertLayout(traffic, "#screen-traffic .detail-pane", "\(size.name) disk reserve payload")
      try await traffic.screenshot("traffic-disk-reserve-payload-\(size.name)")
      try await traffic.click("#inspector-tab-response")
      try await traffic.waitUntil("(document.querySelector('#response-inspector')?.innerText ?? '').includes('Not retained')", "\(size.name): Response did not say why")
      let reservedResponse = try await traffic.value("document.querySelector('#response-inspector').innerText") as? String ?? ""
      XCTAssertTrue(reservedResponse.contains("Not retained: \(diskRefusal)"), "\(size.name): Response: \(reservedResponse)")
      try await assertLayout(traffic, "#screen-traffic .detail-pane", "\(size.name) disk reserve response")
      try await traffic.screenshot("traffic-disk-reserve-response-\(size.name)")
      // The older budget row: each tab names the recording browser's limit.
      try await traffic.click("#screen-traffic .request-row", containing: expected.budgetHost)
      try await traffic.click("#inspector-tab-general")
      try await traffic.waitUntil("(document.querySelector('#exchange-inspector')?.innerText ?? '').includes('the full target was not retained')",
        "\(size.name): the Request URL row did not say why")
      let general = try await traffic.value("document.querySelector('#exchange-inspector').innerText") as? String ?? ""
      XCTAssertTrue(general.contains("the full target was not retained: \(olderBudget))"), "\(size.name): Request URL: \(general)")
      try await traffic.click("#inspector-tab-payload")
      try await traffic.waitUntil("(document.querySelector('#payload-inspector')?.innerText ?? '').includes('Not captured')", "\(size.name): Payload did not say why")
      let payload = try await traffic.value("document.querySelector('#payload-inspector').innerText") as? String ?? ""
      XCTAssertTrue(payload.contains("Not captured: \(olderBudget)."), "\(size.name): Payload: \(payload)")
      XCTAssertFalse(payload.contains("recorded only in content capture sessions"), "\(size.name): a content session's row: \(payload)")
      try await assertLayout(traffic, "#screen-traffic .detail-pane", "\(size.name) older budget payload")
      try await traffic.screenshot("traffic-older-budget-payload-\(size.name)")
      try await traffic.click("#inspector-tab-response")
      try await traffic.waitUntil("(document.querySelector('#response-inspector')?.innerText ?? '').includes('Not retained')", "\(size.name): Response did not say why")
      let response = try await traffic.value("document.querySelector('#response-inspector').innerText") as? String ?? ""
      XCTAssertTrue(response.contains("Not retained: it arrived after the response body budget was used, a limit of the browser that recorded this session. "
        + "Current capture keeps every body whole."), "\(size.name): Response: \(response)")
      let drawn = general + payload + response + reservedPayload + reservedResponse + footer
      for removed in ["REB_", "Raise", "New Live Session"] {
        XCTAssertFalse(drawn.contains(removed), "\(size.name): no control to raise is the remedy: \(removed)")
      }
      try await assertInert(traffic, "\(size.name) older budget row")
      try await assertLayout(traffic, "#screen-traffic .detail-pane", "\(size.name) older budget response")
      try await traffic.screenshot("traffic-older-budget-response-\(size.name)")
      if size.name == "normal" {
        // Side by side, the whole line stays beside the open request.
        try await assertFullyVisible(traffic, "#request-not-kept-text", "\(size.name) not-kept footer with a request open")
      } else {
        // The short stacked inspector: a one-line button that cannot clip, and
        // the whole sentence from the keyboard.
        let stacked = try await traffic.json("""
          ({toggle: getComputedStyle(document.querySelector('#request-not-kept-toggle')).display, text: getComputedStyle(\(line)).display,
            label: document.querySelector('#request-not-kept-toggle').textContent, expanded: document.querySelector('#request-not-kept-toggle').getAttribute('aria-expanded')})
          """)
        XCTAssertNotEqual(stacked["toggle"] as? String, "none", "\(size.name): the not-kept button shows: \(stacked)")
        XCTAssertEqual(stacked["text"] as? String, "none", "\(size.name): the sentence waits behind the button: \(stacked)")
        XCTAssertEqual(stacked["label"] as? String, "Bodies not kept", "\(size.name): \(stacked)")
        XCTAssertEqual(stacked["expanded"] as? String, "false", "\(size.name): \(stacked)")
        try await assertFullyVisible(traffic, "#request-not-kept-toggle", "\(size.name) not-kept button")
        try await assertLayout(traffic, "#screen-traffic .request-window", "\(size.name) not-kept button")
        _ = try await traffic.value("(document.querySelector('#request-not-kept-toggle').focus(), true)")
        try await traffic.key(36, "\r")
        try await traffic.waitUntil("document.querySelector('#request-not-kept-toggle').getAttribute('aria-expanded') === 'true'",
          "\(size.name): Return did not open the sentence")
        let opened = try await traffic.json("({display: getComputedStyle(\(line)).display, focus: document.activeElement?.id})")
        XCTAssertNotEqual(opened["display"] as? String, "none", "\(size.name): \(opened)")
        XCTAssertEqual(opened["focus"] as? String, "request-not-kept-toggle", "\(size.name): \(opened)")
        try await assertFullyVisible(traffic, "#request-not-kept-text", "\(size.name) not-kept sentence")
        try await traffic.screenshot("traffic-not-kept-sentence-\(size.name)")
        try await traffic.key(53, "\u{1B}")
        try await traffic.waitUntil("document.querySelector('#request-not-kept-toggle').getAttribute('aria-expanded') === 'false'",
          "\(size.name): Escape did not close the sentence")
        let closed = try await traffic.value("document.activeElement?.id") as? String
        XCTAssertEqual(closed, "request-not-kept-toggle", "\(size.name): Escape keeps focus on the button")
        let expanded = "document.querySelector('#request-not-kept-toggle').getAttribute('aria-expanded')"
        // Space opens it too; focus leaving the notice closes it.
        try await traffic.key(49, " ")
        try await traffic.waitUntil("\(expanded) === 'true'", "\(size.name): Space did not open the sentence")
        try await assertFullyVisible(traffic, "#request-not-kept-text", "\(size.name) not-kept sentence after Space")
        try await traffic.tab()
        try await traffic.waitUntil("\(expanded) === 'false'", "\(size.name): focus leaving did not close the sentence")
        // A press anywhere else closes it.
        _ = try await traffic.value("(document.querySelector('#request-not-kept-toggle').focus(), true)")
        try await traffic.key(36, "\r")
        try await traffic.waitUntil("\(expanded) === 'true'", "\(size.name): Return did not open the sentence again")
        // A footer count: beside a short stacked inspector the status itself
        // has no box, its counts flowing among the footer's buttons.
        try await traffic.click("#request-window-status > .request-window-count")
        try await traffic.waitUntil("\(expanded) === 'false'", "\(size.name): a press elsewhere did not close the sentence")
        // Closing the request closes it, and a request opened again starts closed.
        _ = try await traffic.value("(document.querySelector('#request-not-kept-toggle').focus(), true)")
        try await traffic.key(36, "\r")
        try await traffic.waitUntil("\(expanded) === 'true'", "\(size.name): Return did not open the sentence a third time")
        try await traffic.click("#request-detail-close")
        try await traffic.waitUntil("document.querySelector('#screen-traffic .detail-pane').hidden", "\(size.name): the request did not close")
        try await traffic.click("#screen-traffic .request-row", containing: expected.budgetHost)
        try await traffic.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(size.name): the request did not reopen")
        let reopened = try await traffic.json("({expanded: \(expanded), text: getComputedStyle(\(line)).display})")
        XCTAssertEqual(reopened["expanded"] as? String, "false", "\(size.name): the sentence does not reappear unasked: \(reopened)")
        XCTAssertEqual(reopened["text"] as? String, "none", "\(size.name): \(reopened)")
        // Beside the footer's missing header sets item: its breakdown opens in the
        // footer and the not-kept sentence above it, never over each other,
        // and each Escape closes only its own.
        let gapsOpen = "document.querySelector('#request-header-gaps').getAttribute('aria-expanded')"
        try await traffic.waitUntil("!document.querySelector('#request-header-gaps').hidden", "\(size.name): the header gaps item did not show")
        try await assertFullyVisible(traffic, "#request-header-gaps", "\(size.name) header gaps beside the not-kept button")
        try await traffic.click("#request-header-gaps")
        try await traffic.waitUntil("\(gapsOpen) === 'true'", "\(size.name): the header gaps breakdown did not open")
        _ = try await traffic.value("(document.querySelector('#request-not-kept-toggle').focus(), true)")
        try await traffic.key(36, "\r")
        try await traffic.waitUntil("\(expanded) === 'true'", "\(size.name): the sentence did not open beside the breakdown")
        let both = try await traffic.json("""
          (() => { const a = document.querySelector('#request-not-kept-text').getBoundingClientRect(),
            b = document.querySelector('#request-header-gaps-detail').getBoundingClientRect();
            return {overlap: a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom, gaps: \(gapsOpen)}; })()
          """)
        XCTAssertEqual(both["overlap"] as? Bool, false, "\(size.name): the sentence and the breakdown overlap: \(both)")
        XCTAssertEqual(both["gaps"] as? String, "true", "\(size.name): \(both)")
        try await assertFullyVisible(traffic, "#request-not-kept-text", "\(size.name) not-kept sentence beside the breakdown")
        try await traffic.screenshot("traffic-not-kept-sentence-gaps-\(size.name)")
        try await traffic.key(53, "\u{1B}")
        try await traffic.waitUntil("\(expanded) === 'false'", "\(size.name): Escape did not close the sentence beside the breakdown")
        let gapsAfterNoticeEscape = try await traffic.value(gapsOpen) as? String
        XCTAssertEqual(gapsAfterNoticeEscape, "true", "\(size.name): the notice's Escape leaves the breakdown open")
        _ = try await traffic.value("(document.querySelector('#request-header-gaps').focus(), true)")
        try await traffic.key(53, "\u{1B}")
        try await traffic.waitUntil("\(gapsOpen) === 'false'", "\(size.name): Escape did not close the breakdown")
        let noticeAfterGapsEscape = try await traffic.value(expanded) as? String
        XCTAssertEqual(noticeAfterGapsEscape, "false", "\(size.name): \(noticeAfterGapsEscape ?? "")")
        let request = try await traffic.value("!document.querySelector('#screen-traffic .detail-pane').hidden") as? Bool
        XCTAssertEqual(request, true, "\(size.name): neither Escape closed the request")
      }
      _ = try await traffic.value("""
        (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null; document.documentElement.dataset.theme = 'light';
          await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
        """)
      try await assertLayout(traffic, "#screen-traffic .request-window", "\(size.name) not-kept footer light")
      try await traffic.screenshot("traffic-not-kept-light-\(size.name)")
      _ = try await traffic.value("""
        (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
          else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
        """)
    }
  }
}
