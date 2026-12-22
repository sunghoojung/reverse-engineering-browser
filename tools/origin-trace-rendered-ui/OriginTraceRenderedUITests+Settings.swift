import AppKit
import XCTest

extension OriginTraceRenderedUITests {
  // Runs only in the driver's launch pass, where the app starts as a
  // researcher opens it: no --ui-url, automatic live sessions on, stores that
  // do not exist yet and a REB_BRAVE_BINARY that does not exist. Launch must
  // start a Content session at once, without the start panel. The missing
  // Brave makes that start fail, so the panel shows only the failure, which
  // proves the start ran. A reopen while the failure is open starts nothing,
  // Return on Retry starts again, and after Continue Offline a reopen starts
  // nothing for the rest of the run.
  @MainActor
  func testLaunchStartsWithoutStartPanel() async throws {
    guard ProcessInfo.processInfo.environment["REB_RENDERED_UI_LAUNCH"] == "1" else {
      throw XCTSkip("Runs in the driver's launch pass, where the app starts without --ui-url")
    }
    let ui = try Harness()
    let failed = "location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object' "
      + "&& document.querySelector('#session-panel')?.dataset.state === 'failed'"
    try await ui.waitUntil(failed, timeout: 30, "launch did not start a session (its failure never showed)")
    let workspaceURL = ui.webView.url
    try await ui.activate()
    for size in windowSizes {
      try await ui.resize(width: size.width, height: size.height)
      let text = try await panelText(ui)
      XCTAssertFalse(text.contains("Start a live research session"), "\(size.name): launch does not ask first: \(text)")
      let noStart = try await ui.value("document.querySelector('#session-panel-start') === null") as? Bool
      XCTAssertEqual(noStart, true, "\(size.name): launch shows no Start Session")
      XCTAssertTrue(text.contains("Live session unavailable"), "\(size.name): \(text)")
      XCTAssertTrue(text.contains("REB_BRAVE_BINARY names"), "\(size.name): the failure names the cause: \(text)")
      XCTAssertTrue(text.contains("Content (default)"), "\(size.name): launch started the default Content mode: \(text)")
      let shown = try await ui.json("({traffic: !document.querySelector('#screen-traffic').hidden, focus: document.activeElement?.id})")
      XCTAssertEqual(shown["traffic"] as? Bool, true, "\(size.name): the workspace is open beside the failure: \(shown)")
      XCTAssertEqual(shown["focus"] as? String, "session-panel-retry", "\(size.name): Retry is focused: \(shown)")
      try await assertStartPanelFits(ui, "\(size.name) launch failure")
      try await ui.screenshot("launch-failure-\(size.name)")
    }
    // A start would fail at once on the missing Brave and redraw the failure.
    _ = try await ui.value("(document.querySelector('#session-panel-failure').dataset.earlier = 'true', true)")
    try await ui.reopen()
    try await Task.sleep(nanoseconds: 2_000_000_000)
    let reopened = try await ui.json(
      "({state: document.querySelector('#session-panel')?.dataset.state, earlier: document.querySelector('#session-panel-failure')?.dataset.earlier})")
    XCTAssertEqual(reopened["state"] as? String, "failed", "a reopen keeps the open failure: \(reopened)")
    XCTAssertEqual(reopened["earlier"] as? String, "true", "a reopen while the failure is open starts nothing: \(reopened)")
    XCTAssertEqual(ui.webView.url, workspaceURL, "a reopen keeps the document")

    try await ui.key(36, "\r")
    try await ui.waitUntil(
      "document.querySelector('#session-panel')?.dataset.state === 'failed' && document.querySelector('#session-panel-failure')?.dataset.earlier === undefined",
      "Return on Retry did not start again")
    try await ui.click("#session-panel-offline")
    try await ui.waitUntil("document.querySelector('#session-panel').hidden", "Continue Offline did not close the panel")
    try await ui.reopen()
    try await Task.sleep(nanoseconds: 2_000_000_000)
    let offline = try await ui.value("document.querySelector('#session-panel').hidden") as? Bool
    XCTAssertEqual(offline, true, "after Continue Offline a reopen starts nothing for the run")
    try await ui.screenshot("launch-offline-after-reopen")
  }

  // Runs in the driver's launch pass after testLaunchStartsWithoutStartPanel,
  // in an app started afresh. The capture defaults testSettingsWindow saved
  // in the main pass are what Settings shows (the driver copies that file
  // between the passes); REB_CAPTURE_BROWSER_INTERNAL=1 holds its option above
  // the saved choice and is never saved; and a settings file that cannot be
  // used leaves data sharing off with a notice naming it until a change saves
  // a valid file.
  @MainActor
  func testLaunchThenSettingsShowSavedChoices() async throws {
    guard ProcessInfo.processInfo.environment["REB_RENDERED_UI_LAUNCH"] == "1" else {
      throw XCTSkip("Runs in the driver's launch pass, after a relaunch")
    }
    let ui = try Harness()
    let expected = try Expectations.load()
    try await ui.activate()
    let backstop = try chooseMenuItem("showSettings:")
    defer { backstop.invalidate() }
    let settings = try await settingsWindow()
    let problem: NSTextField = try settingsView(settings, "settings-problem")
    XCTAssertFalse(problem.isHiddenOrHasHiddenAncestor, "Settings names the file it could not use")
    XCTAssertTrue(problem.stringValue.contains("settings-v1.json") && problem.stringValue.contains("its data_sharing is not true or false")
      && problem.stringValue.contains("Data sharing is off"), problem.stringValue)
    let sharing: NSButton = try settingsView(settings, "settings-data-sharing")
    XCTAssertEqual(sharing.state, .off, "an unusable file leaves data sharing off")
    let session: NSTextField = try settingsView(settings, "settings-session-note")
    XCTAssertTrue(session.isHiddenOrHasHiddenAncestor, "no session runs after Continue Offline")
    let status: NSTextField = try settingsView(settings, "settings-sharing-status")
    XCTAssertEqual(status.stringValue, "Off: the in-app agent sends nothing captured to a model provider.")
    // Saved by Settings in the main pass, read here after a real relaunch.
    let extensionTraffic: NSButton = try settingsView(settings, "settings-option-extension_traffic")
    XCTAssertEqual(extensionTraffic.state, .on, "the saved capture default survives a relaunch")
    XCTAssertTrue(extensionTraffic.isEnabled)
    let content: NSButton = try settingsView(settings, "settings-mode-content")
    XCTAssertEqual(content.state, .on)
    // The environment holds browser-internal traffic for this app run.
    let browserInternal: NSButton = try settingsView(settings, "settings-option-browser_internal")
    let browserNote: NSTextField = try settingsView(settings, "settings-option-browser_internal-note")
    XCTAssertEqual(browserInternal.state, .on, "the environment's value is what sessions use")
    XCTAssertFalse(browserInternal.isEnabled, "a held option cannot be changed here")
    XCTAssertEqual(browserInternal.accessibilityHelp(), browserNote.stringValue, "VoiceOver reads why it is held")
    XCTAssertTrue(browserNote.stringValue.contains("REB_CAPTURE_BROWSER_INTERNAL=1") && browserNote.stringValue.contains("saved choice, off"),
      browserNote.stringValue)
    // REB_NATIVE_WASM_CALL_INDIRECT=0 has no option of its own; Settings names it beside Wasm dispatch sampling.
    let dispatchNote: NSTextField = try settingsView(settings, "settings-option-wasm_dispatch-note")
    XCTAssertTrue(dispatchNote.stringValue.contains("call_indirect sites are held off for this app run by REB_NATIVE_WASM_CALL_INDIRECT=0"),
      dispatchNote.stringValue)
    let dispatch: NSButton = try settingsView(settings, "settings-option-wasm_dispatch")
    XCTAssertTrue(dispatch.isEnabled, "Wasm dispatch sampling itself stays a saved choice")
    let keychain: NSTextField = try settingsView(settings, "settings-keychain")
    XCTAssertTrue(keychain.stringValue.contains("mock Keychain"), keychain.stringValue)
    let brave: NSTextField = try settingsView(settings, "settings-brave")
    XCTAssertTrue(brave.stringValue.contains("REB_BRAVE_BINARY") && brave.stringValue.contains("used exactly"), brave.stringValue)
    let destination: NSTextField = try settingsView(settings, "settings-agent-destination")
    XCTAssertEqual(destination.stringValue, "Claude (Anthropic), API key")
    try await settingsScreenshot(ui, settings, "settings-after-relaunch")

    // A change saves a valid file, and the notice goes.
    settings.makeFirstResponder(sharing)
    try nativeKey(settings, 49, " ")
    try await waitFor("Space did not turn data sharing on") { sharing.state == .on }
    XCTAssertTrue(problem.isHiddenOrHasHiddenAncestor, "a saved change replaces the unusable file")
    let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.launchSettingsStore))) as? [String: Any]
    XCTAssertEqual(saved?["version"] as? Int, 1, "\(String(describing: saved))")
    XCTAssertEqual(saved?["data_sharing"] as? Bool, true, "\(String(describing: saved))")
    XCTAssertEqual(saved?.count, 2, "settings hold nothing else: \(String(describing: saved))")
    let fileMode = (try FileManager.default.attributesOfItem(atPath: expected.launchSettingsStore)[.posixPermissions] as? NSNumber)?.intValue
    XCTAssertEqual(fileMode, 0o600, "the settings are the researcher's alone")
    XCTAssertEqual(status.stringValue, "On from the next session, once you turn the in-app agent on in it.")
    let capture = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.launchSessionPreferences))) as? [String: Any]
    XCTAssertEqual((capture?["options"] as? [String: Bool])?["browser_internal"], false,
      "a held value is never saved: \(String(describing: capture))")
    try nativeKey(settings, 53, "\u{1b}")
    try await waitFor("Escape did not close Settings") { !settings.isVisible }
  }

  // Settings (Origin Trace > Settings..., Command-comma): opened by the
  // shortcut and the menu, every control reached with Tab and Shift-Tab and
  // drawing its focus ring, Space changing a capture default the start panel
  // then starts from, and Escape and Command-W closing it. Data sharing is
  // test0cDataSharingThisSession's. This runs last in the main pass because
  // the capture defaults it saves are what testLaunchThenSettingsShowSavedChoices
  // reads after a relaunch.
  @MainActor
  func testSettingsWindow() async throws {
    let ui = try await prepare(windowSizes[0])
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let expected = try Expectations.load()
    let applicationMenu = try XCTUnwrap(NSApp.mainMenu?.items.first?.submenu)
    let item = try XCTUnwrap(applicationMenu.items.first { $0.title == "Settings…" }, "the Settings… menu item")
    XCTAssertEqual(item.keyEquivalent, ",", "Settings… is Command-comma")
    XCTAssertEqual(item.keyEquivalentModifierMask, .command)
    XCTAssertEqual(applicationMenu.index(of: item), 2, "Settings… follows About Origin Trace")

    do {
      // Command-comma, as AppKit routes it once the key window declines it.
      try await ui.activate()
      let shortcut = try XCTUnwrap(NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: .command, timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: ui.window.windowNumber, context: nil, characters: ",", charactersIgnoringModifiers: ",", isARepeat: false, keyCode: 43))
      XCTAssertEqual(NSApp.mainMenu?.performKeyEquivalent(with: shortcut), true, "Command-comma is a menu shortcut")
      let settings = try await settingsWindow()
      XCTAssertEqual(settings.title, "Settings")
      try await waitFor("Settings did not become the key window") { settings.isKeyWindow }
      let first = settings.firstResponder as? NSButton
      XCTAssertEqual(first?.identifier?.rawValue, "settings-mode-content", "the first control is focused")
      XCTAssertEqual(first?.cell?.showsFirstResponder, true, "and draws its focus ring")
      let note: NSTextField = try settingsView(settings, "settings-session-note")
      XCTAssertFalse(note.isHiddenOrHasHiddenAncestor, "a session runs, so changes wait for the next one")
      XCTAssertTrue(note.stringValue.contains("apply when the next session starts"), note.stringValue)
      try await settingsScreenshot(ui, settings, "settings-open")

      // Tab reaches every control in order and wraps; Shift-Tab goes back.
      let order = ["settings-mode-content", "settings-mode-metadata"]
        + ["request_stacks", "promise_stacks", "wasm_dispatch", "wasm_every_record", "ignore_debugger_statements", "canvas_images",
           "invocation_digests", "document_start", "browser_internal", "extension_traffic"].map { "settings-option-\($0)" }
        + ["settings-data-sharing"]
        + ["sort-size", "sort-date", "refresh", "sessions"].map { "settings-storage-\($0)" }
      for id in order.dropFirst() + [order[0]] {
        try nativeKey(settings, 48, "\t")
        let focused = settings.firstResponder as? NSView
        XCTAssertEqual(focused?.identifier?.rawValue, id, "Tab order")
        if let button = focused as? NSButton {
          XCTAssertEqual(button.cell?.showsFirstResponder, true, "\(id) draws its focus ring")
        }
      }
      try nativeKey(settings, 48, "\u{19}", modifiers: .shift)
      XCTAssertEqual((settings.firstResponder as? NSView)?.identifier?.rawValue, "settings-storage-sessions", "Shift-Tab goes back")

      // Storage lists the recorded sessions, measures them, and offers its
      // actions for a selected one.
      let sessions: NSTableView = try settingsView(settings, "settings-storage-sessions")
      let total: NSTextField = try settingsView(settings, "settings-storage-total")
      let reveal: NSButton = try settingsView(settings, "settings-storage-reveal")
      let trash: NSButton = try settingsView(settings, "settings-storage-trash")
      XCTAssertFalse(reveal.isEnabled || trash.isEnabled, "nothing is selected")
      try await waitFor("Storage did not measure the recorded sessions") {
        sessions.numberOfRows > 0 && total.stringValue.contains("session") && !total.stringValue.contains("measuring")
      }
      sessions.selectRowIndexes([0], byExtendingSelection: false)
      XCTAssertTrue(reveal.isEnabled, "a selected session can be revealed")
      try await settingsScreenshot(ui, settings, "settings-storage", showing: trash)
      sessions.deselectAll(nil)

      // Space changes a capture default, saved for later sessions and named
      // beside the start panel option and variable it mirrors.
      let extensionTraffic: NSButton = try settingsView(settings, "settings-option-extension_traffic")
      let extensionNote: NSTextField = try settingsView(settings, "settings-option-extension_traffic-note")
      XCTAssertTrue(extensionNote.stringValue.contains("start panel's Extension traffic")
        && extensionNote.stringValue.contains("REB_CAPTURE_EXTENSION_TRAFFIC"), extensionNote.stringValue)
      XCTAssertEqual(extensionTraffic.state, .off)
      settings.makeFirstResponder(extensionTraffic)
      try nativeKey(settings, 49, " ")
      try await waitFor("Space did not turn extension traffic on") { extensionTraffic.state == .on }
      try await settingsScreenshot(ui, settings, "settings-option-focused", showing: extensionTraffic)
      let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.sessionPreferences))) as? [String: Any]
      XCTAssertEqual((saved?["options"] as? [String: Bool])?["extension_traffic"], true, "\(String(describing: saved))")
      XCTAssertEqual(saved?["mode"] as? String, "content", "\(String(describing: saved))")
      // A dependent option turns on what it needs, as in the start panel.
      let promise: NSButton = try settingsView(settings, "settings-option-promise_stacks")
      let request: NSButton = try settingsView(settings, "settings-option-request_stacks")
      settings.makeFirstResponder(request)
      try nativeKey(settings, 49, " ")
      try await waitFor("Space did not turn request stacks off") { request.state == .off }
      settings.makeFirstResponder(promise)
      try nativeKey(settings, 49, " ")
      try await waitFor("Promise stacks did not turn request stacks on") { promise.state == .on && request.state == .on }
      try nativeKey(settings, 49, " ")
      try await waitFor("Space did not turn Promise stacks off") { promise.state == .off && request.state == .on }

      // The start panel starts from the saved default.
      try await openStartPanel(ui)
      try await ui.click("#session-panel-advanced")
      let panelOption = try await ui.value("document.querySelector('#session-panel-option-extension-traffic')?.checked") as? Bool
      XCTAssertEqual(panelOption, true, "the start panel starts from what Settings saved")
      try await ui.click("#session-panel-offline")
      try await ui.waitUntil("document.querySelector('#session-panel').hidden", "Continue Offline did not close the panel")
      try await returnToHarness(ui, harnessURL)

      // The menu item opens it again.
      let backstop = try chooseMenuItem("showSettings:")
      defer { backstop.invalidate() }
      try await waitFor("the menu item did not bring Settings forward") { settings.isKeyWindow }

      // Escape closes Settings; Command-comma opens it; Command-W closes it.
      try nativeKey(settings, 53, "\u{1b}")
      try await waitFor("Escape did not close Settings") { !settings.isVisible }
      XCTAssertEqual(NSApp.mainMenu?.performKeyEquivalent(with: shortcut), true)
      try await waitFor("Command-comma did not open Settings again") { settings.isVisible }
      let close = try XCTUnwrap(NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: .command, timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: settings.windowNumber, context: nil, characters: "w", charactersIgnoringModifiers: "w", isARepeat: false, keyCode: 13))
      XCTAssertEqual(settings.performKeyEquivalent(with: close), true, "Command-W is Settings' own")
      try await waitFor("Command-W did not close Settings") { !settings.isVisible }
    } catch {
      NSApp.windows.first { $0.identifier?.rawValue == "origin-trace-settings" }?.close()
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
  }

  @MainActor
  func settingsWindow() async throws -> NSWindow {
    let find = { NSApp.windows.first { $0.identifier?.rawValue == "origin-trace-settings" } }
    try await waitFor("Settings did not open") { find()?.isVisible == true }
    return try XCTUnwrap(find())
  }

  @MainActor
  func settingsView<View: NSView>(_ window: NSWindow, _ id: String) throws -> View {
    let found = views(try XCTUnwrap(window.contentView)).first { $0.identifier?.rawValue == id || $0.accessibilityIdentifier() == id }
    return try XCTUnwrap(found as? View, "Settings has no \(id)")
  }

  // Window captures read what the window server last composited: a window
  // still ordering in has nothing to capture yet, and a scrolled position
  // shows only once it is drawn and flushed. So the control a screenshot is
  // about is scrolled into view and drawn, and the capture is retried
  // briefly.
  @MainActor
  func settingsScreenshot(_ ui: Harness, _ window: NSWindow, _ name: String, showing view: NSView? = nil) async throws {
    if let view { view.scrollToVisible(view.bounds.insetBy(dx: 0, dy: -24)) }
    window.displayIfNeeded()
    let deadline = Date().addingTimeInterval(5)
    while true {
      try await Task.sleep(nanoseconds: 300_000_000)
      do { return try ui.screenshot(window: window, name) } catch where Date() < deadline { continue }
    }
  }

  // A key press sent to a native window other than the workspace, which
  // Harness.key would make key first.
  @MainActor
  func nativeKey(_ window: NSWindow, _ code: UInt16, _ characters: String, modifiers: NSEvent.ModifierFlags = []) throws {
    for type in [NSEvent.EventType.keyDown, .keyUp] {
      guard let event = NSEvent.keyEvent(
        with: type, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, characters: characters,
        charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)
      else { throw HarnessError("Could not create a key event") }
      window.sendEvent(event)
    }
  }
}
