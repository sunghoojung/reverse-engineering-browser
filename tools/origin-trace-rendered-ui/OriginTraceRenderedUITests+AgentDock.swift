import AppKit
import XCTest

extension OriginTraceRenderedUITests {
  @MainActor
  // The level the app saved for its next run (AgentPreferences).
  private func agentSavedLevel(_ expected: Expectations) throws -> String? {
    let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.agentPreferences))) as? [String: Any]
    return saved?["permission"] as? String
  }

  private func agentTurnOff(_ ui: Harness) async throws {
    try await ui.click("#agent-more")
    try await ui.waitUntil("!document.getElementById('agent-menu').hidden", "the agent menu did not open")
    try await ui.click("#agent-turn-off")
  }

  // The confirm step is the only confirmation, so its box and the button that
  // names the level are in view together, whole, when it is photographed. A
  // short window scrolls them in when the level is chosen.
  @MainActor
  private func agentConsentShowsLevel(_ ui: Harness, _ label: String, _ size: String) async throws {
    let named = try await ui.value("document.getElementById('agent-consent-accept').textContent") as? String
    XCTAssertEqual(named, "Turn on \(label)", "\(size): the button names the level")
    let shown = try await ui.json("""
      (() => {
        const view = document.getElementById('agent-surface').getBoundingClientRect();
        const box = document.getElementById('agent-consent-details').getBoundingClientRect();
        const button = document.getElementById('agent-consent-accept').getBoundingClientRect();
        return {box: box.top >= view.top - 0.5 && box.bottom <= view.bottom + 0.5,
          button: button.top >= view.top - 0.5 && button.bottom <= view.bottom + 0.5};
      })()
      """)
    XCTAssertEqual(shown["box"] as? Bool, true, "\(size): the whole \(label) box is in view: \(shown)")
    XCTAssertEqual(shown["button"] as? Bool, true, "\(size): the named button is in view: \(shown)")
  }

  @MainActor
  private func agentLayoutIsClean(_ ui: Harness, _ state: String) async throws {
    let issues = try await ui.value("__rebUiProbe.clippedText('#agent-dock')") as? [String] ?? ["no probe result"]
    XCTAssertEqual(issues, [], "\(state): clipped text in the agent dock")
    // No control in the dock is cut off, covered or overlapping another.
    let layout = try await ui.json("__rebUiProbe.layoutIssues('#agent-dock')")
    XCTAssertEqual(layout["issues"] as? [String] ?? ["no probe result"], [], "\(state): agent dock layout")
    let box = try await ui.json("__rebUiProbe.box('#agent-dock')")
    let width = (box["width"] as? Double) ?? 0
    XCTAssert(width >= 280, "\(state): the dock is too narrow: \(box)")
  }

  // The dock's whole path through the packaged app: closed by default, explicit
  // consent, a turn through a local stand-in provider and the real tool server,
  // inert model text, collapsed tool results and the model picker by keyboard,
  // a verified citation that opens Sources, and a full stop.
  // It runs first: later tests load pages the app did not load itself, and the
  // agent bridge, like client-project export, answers only the app's document.
  @MainActor
  func test0AgentPanel() async throws {
    let ui = try Harness()
    let expected = try Expectations.load()
    try await ui.waitForInitialLoad()
    let on = "['ready', 'running', 'stopped'].includes(document.getElementById('agent-dock').dataset.state)"
    let levels = "[...document.querySelectorAll('input[name=\"agent-permission\"]')].map(radio => radio.value + (radio.checked ? '*' : '')).join(',')"
    // The runner saved Full access as an earlier app run would
    // (AgentPreferences), so the first consent of this run starts there.
    try await ui.click("#agent-toggle")
    try await ui.waitUntil("__rebUiProbe.count('#agent-turn-on') === 1 && !document.getElementById('agent-turn-on').disabled", "the setup state did not show")
    try await ui.click("#agent-turn-on")
    try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the consent step did not show")
    let savedLevel = try await ui.value(levels) as? String
    XCTAssertEqual(savedLevel, "read-only,ask,auto,full*", "the level saved in an earlier app run is chosen")
    try await agentConsentShowsLevel(ui, "Full access", "saved")
    try await ui.screenshot("agent-consent-saved-full")
    // Read only from here, saved as the level the next consent starts from.
    try await ui.click("#agent-level-read-only")
    try await ui.click("#agent-consent-accept")
    try await ui.waitUntil("\(on) && __rebUiProbe.count('#agent-consent-accept') === 0", timeout: 20, "the agent did not turn on")
    XCTAssertEqual(try agentSavedLevel(expected), "read-only", "the level turned on is saved")
    try await agentTurnOff(ui)
    try await ui.click("#agent-close")
    for size in windowSizes {
      try await ui.resize(width: size.width, height: size.height)
      try await ui.reload()
      _ = try memorySample(ui, "closed-\(size.name)")
      let closedByDefault = try await ui.value("document.getElementById('agent-dock').hidden") as? Bool
      XCTAssertEqual(closedByDefault, true, "closed by default")
      try await ui.click("#agent-toggle")
      try await ui.waitUntil("__rebUiProbe.text('#agent-surface').includes('The agent is off')", "the off state did not show")
      _ = try memorySample(ui, "open-off-\(size.name)")
      try await agentLayoutIsClean(ui, "off")
      try await ui.screenshot("agent-off-\(size.name)")
      // Grok is subscription only; without its CLI the account line says so.
      try await ui.click("[data-provider=\"grok\"]")
      try await ui.waitUntil("__rebUiProbe.text('#agent-account-text').includes('Install the Grok CLI')", "the Grok account line did not show")
      let grokLine = try await ui.value("document.querySelector('[data-auth=\"key\"]') === null") as? Bool
      XCTAssertEqual(grokLine, true, "Grok offers no API key path")
      // The whole instruction is readable: the line wraps instead of cutting.
      let grokTextFits = try await ui.value("(() => { const node = document.querySelector('#agent-account-text'); const box = node.getBoundingClientRect(); return node.scrollWidth <= node.clientWidth && box.right <= document.querySelector('#agent-account').getBoundingClientRect().right + 0.5 && getComputedStyle(node).textOverflow !== 'ellipsis'; })()") as? Bool
      XCTAssertEqual(grokTextFits, true, "the Grok account line is cut off at \(size.name)")
      try await agentLayoutIsClean(ui, "grok subscription")
      try await ui.screenshot("agent-grok-\(size.name)")
      try await ui.click("[data-provider=\"claude\"]")
      try await ui.waitUntil("__rebUiProbe.text('#agent-account-text').length > 0 && document.querySelector('[data-provider=\"claude\"]').getAttribute('aria-pressed') === 'true'", "Claude was not selected again")
      // Consent before anything starts.
      try await ui.click("#agent-turn-on")
      try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the consent step did not show")
      let consent = try await ui.value("__rebUiProbe.text('#agent-surface')") as? String ?? ""
      XCTAssert(consent.contains("tool result"), "the disclosure names tool results: \(consent)")
      XCTAssert(consent.contains("URLs, hosts"), "the disclosure says results can include URLs and hosts: \(consent)")
      // Four levels, lowest first, with Read only chosen and no warning.
      let chosen = try await ui.value(levels) as? String
      XCTAssertEqual(chosen, "read-only*,ask,auto,full", "four levels with the saved Read only chosen")
      let noWarning = try await ui.value("__rebUiProbe.count('#agent-permission-warning')") as? Int
      XCTAssertEqual(noWarning, 0, "Read only needs no warning")
      try await agentLayoutIsClean(ui, "consent")
      try await ui.screenshot("agent-consent-\(size.name)")
      // Auto-approve warns; Full access lists what more leaves the Mac and
      // says its sessions capture what the app's do, with no second choice.
      try await ui.click("#agent-level-auto")
      try await ui.waitUntil("__rebUiProbe.count('#agent-permission-warning') === 1", "the Auto-approve warning did not show")
      try await agentConsentShowsLevel(ui, "Auto-approve actions", size.name)
      try await agentLayoutIsClean(ui, "consent auto")
      try await ui.screenshot("agent-consent-auto-\(size.name)")
      try await ui.click("#agent-level-full")
      try await ui.waitUntil("__rebUiProbe.text('#agent-permission-warning').includes('request content and Canvas images included')", "the Full access warning did not show")
      let fullWarning = try await ui.value("__rebUiProbe.text('#agent-permission-warning')") as? String ?? ""
      let fullChoices = try await ui.value("document.querySelectorAll('#agent-permission-warning input').length") as? Int
      XCTAssertEqual(fullChoices, 0, "Full access is the one consent: no second choice")
      for item in ["JavaScript and other source text", "Request and response bodies", "They capture what yours do"] {
        XCTAssert(fullWarning.contains(item), "Full access names \(item): \(fullWarning)")
      }
      try await agentConsentShowsLevel(ui, "Full access", size.name)
      try await agentLayoutIsClean(ui, "consent full")
      try await ui.screenshot("agent-consent-full-\(size.name)")
      try await ui.click("#agent-level-read-only")
      try await ui.waitUntil("__rebUiProbe.count('#agent-permission-warning') === 0", "Read only did not take the warning away")
      try await ui.click("#agent-consent-accept")
      // Earlier rows from this session replace the empty state after a window change.
      try await ui.waitUntil("\(on) && __rebUiProbe.count('#agent-consent-accept') === 0", timeout: 20, "the agent did not turn on")
      let badge = try await ui.value("!document.getElementById('agent-permission').hidden && __rebUiProbe.text('#agent-permission')") as? String
      XCTAssertEqual(badge, "Read only", "the header names the running level")
      try await ui.settle()
      _ = try memorySample(ui, "on-idle-\(size.name)")
      try await ui.screenshot("agent-empty-\(size.name)")
      // Keyboard path: the composer takes focus, Return sends.
      try await ui.click("#agent-input")
      try await ui.type("What loaded?")
      try await ui.key(36, "\r")
      // Each citation is checked on its own, so wait until both have settled:
      // the real one as a link and the invented one labeled, before reading or clicking.
      try await ui.waitUntil(settled("What loaded?"), timeout: 20, "the answer and its citations did not settle")
      let log = try await ui.value("__rebUiProbe.text('#agent-log')") as? String ?? ""
      XCTAssert(log.contains("get_artifacts"), "the tool call is visible: \(log)")
      XCTAssert(log.contains("not verified"), "the invented citation stays labeled: \(log)")
      XCTAssert(log.contains("<img src=x"), "model markup is literal text: \(log)")
      let inert = try await ui.json("__rebUiProbe.inertness([])")
      XCTAssertEqual(inert["executed"] as? Bool, false, "model output must not execute: \(inert)")
      XCTAssertEqual(inert["injectedElements"] as? Int, 0, "model output must not create elements: \(inert)")
      try await agentLayoutIsClean(ui, "conversation")
      try await ui.screenshot("agent-conversation-\(size.name)")
      // Every result the provider received is one key press away, collapsed
      // to a single line until then.
      let collapsed = try await ui.value("document.querySelector('.agent-tool-summary').getAttribute('aria-expanded') === 'false' && __rebUiProbe.exists('.agent-tool-detail') === 0") as? Bool
      XCTAssertEqual(collapsed, true, "tool results start collapsed")
      _ = try await ui.value("(document.querySelector('.agent-tool-summary').focus(), 1)")
      try await ui.key(49, " ")
      try await ui.waitUntil("__rebUiProbe.count('.agent-tool-detail') === 1 && document.activeElement === document.querySelector('.agent-tool-summary')", "Space did not open the tool result")
      // An open result is drawn once and stays mounted. A log rebuilt every
      // frame drops the next click in it, as the citation click below did.
      try await ui.settle()
      let steady = try await ui.value("(async () => { const row = document.querySelector('.agent-tool'); await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return document.querySelector('.agent-tool') === row && __rebUiProbe.count('.agent-tool-detail') === 1; })()") as? Bool
      XCTAssertEqual(steady, true, "an open tool result must not be rebuilt each frame")
      try await agentLayoutIsClean(ui, "tool result")
      try await ui.screenshot("agent-tool-result-\(size.name)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("__rebUiProbe.exists('.agent-tool-detail') === 0", "Return did not close the tool result")
      // The model picker opens, moves and closes from the keyboard.
      _ = try await ui.value("(document.getElementById('agent-model').focus(), 1)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("!document.getElementById('agent-picker').hidden && document.getElementById('agent-picker').contains(document.activeElement)", "Return did not open the model picker")
      let firstItem = try await ui.value("document.activeElement.dataset.focusKey") as? String
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      let movedItem = try await ui.value("document.activeElement.dataset.focusKey") as? String
      XCTAssertNotEqual(firstItem, movedItem, "Down moves through the picker")
      let pickerClipped = try await ui.value("__rebUiProbe.clippedText('#agent-picker')") as? [String] ?? ["no probe result"]
      XCTAssertEqual(pickerClipped, [], "the model picker fits at \(size.name)")
      try await ui.screenshot("agent-picker-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.getElementById('agent-picker').hidden && document.activeElement.id === 'agent-model'", "Escape did not close the picker back to its button")
      // A verified citation opens the existing row.
      try await ui.click(".agent-cite")
      try await ui.waitUntil("!document.getElementById('screen-sources').hidden", timeout: 10, "the citation did not open Sources")
      // An action waits on an explicit decision, and the request takes focus
      // when the researcher is in the dock.
      try await ui.click("#agent-input")
      _ = try await ui.script(#"__rebAgentEvent({type:'approval',turnId:'t',callId:'rendered',name:'capture_action',arguments:'{"action":"pause"}'}); return true;"#)
      try await ui.waitUntil("__rebUiProbe.count('[data-approve]') === 1", "the approval row did not show")
      try await ui.waitUntil("document.activeElement?.classList.contains('agent-approval')", "the approval did not take focus")
      let approval = try await ui.value("__rebUiProbe.text('.agent-approval')") as? String ?? ""
      XCTAssert(approval.contains("Allow once") && !approval.contains("Always"), "only Allow once and Deny are offered: \(approval)")
      try await agentLayoutIsClean(ui, "approval")
      try await ui.screenshot("agent-approval-\(size.name)")
      // A long conversation keeps only nearby rows mounted.
      _ = try await ui.script("""
        for (let index = 0; index < 400; index += 1) {
          __rebAgentEvent({type: 'tool', id: 'long-' + index, turnId: 't', name: 'get_events', arguments: '{"limit":50}', state: 'done',
            result: JSON.stringify({events: Array.from({length: 80}, (_, row) => ({session_id: '1', process_id: '2', sequence_number: String(row), type: 'request_started'}))}),
            resultBytes: 8000, isError: false});
          __rebAgentEvent({type: 'text', rowId: 'long-text-' + index, turnId: 't', delta: 'Observation ' + index + ': ' + 'word '.repeat(120)});
        }
        return true;
        """)
      try await ui.settle()
      try await ui.waitUntil("__rebUiProbe.exists('.agent-rows .agent-row') > 0", "the long transcript did not render")
      let mounted = try await ui.value("__rebUiProbe.exists('.agent-rows .agent-row')") as? Int ?? 0
      XCTAssert(mounted < 200, "a long conversation mounts only nearby rows (\(mounted))")
      _ = try memorySample(ui, "long-conversation-\(size.name)")
      try await agentLayoutIsClean(ui, "long conversation")
      try await ui.screenshot("agent-long-\(size.name)")
      // Turn off, in the header menu, is a full stop.
      try await agentTurnOff(ui)
      try await ui.waitUntil("!\(on) && __rebUiProbe.text('#agent-surface').includes('The agent is off')", timeout: 15, "the agent did not turn off")
      let stopped = try await ui.value("webkit.messageHandlers.rebAgent.postMessage({op: 'status'}).then(status => status.engine.childRunning)") as? Bool
      XCTAssertEqual(stopped, false, "turning off stops the tool server")
      try await ui.click("#agent-close")
      try await ui.waitUntil("document.getElementById('agent-dock').hidden", "the dock did not close")
      _ = try memorySample(ui, "closed-after-\(size.name)")
    }
    // Both themes, at the default size. The saved theme goes back to dark even
    // when a step fails, so later tests start from the theme they expect.
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)
    try await ui.reload()
    try await ui.click("#theme-toggle")
    do {
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "the light theme did not apply")
      try await ui.click("#agent-toggle")
      try await ui.waitUntil("__rebUiProbe.count('#agent-turn-on') === 1 && !document.getElementById('agent-turn-on').disabled", "the setup state did not show")
      try await ui.screenshot("agent-off-light")
      try await ui.click("#agent-turn-on")
      try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the consent step did not show")
      try await ui.screenshot("agent-consent-light")
      try await ui.click("#agent-consent-accept")
      try await ui.waitUntil(on, timeout: 20, "the agent did not turn on")
      try await ui.click("#agent-input")
      try await ui.type("Again")
      try await ui.key(36, "\r")
      try await ui.waitUntil(settled("Again"), timeout: 20, "the light theme answer did not settle")
      try await agentLayoutIsClean(ui, "light")
      try await ui.screenshot("agent-conversation-light")
      try await agentTurnOff(ui)
      try await ui.click("#agent-close")
    } catch {
      try? await restoreDarkTheme(ui)
      throw error
    }
    try await restoreDarkTheme(ui)
    // Full access: consent turns it on with nothing asked after it, the
    // header says Full access, and More lowers it at once without turning
    // the agent off.
    try await ui.reload()
    try await ui.click("#agent-toggle")
    try await ui.waitUntil("__rebUiProbe.count('#agent-turn-on') === 1 && !document.getElementById('agent-turn-on').disabled", "the setup state did not show")
    try await ui.click("#agent-turn-on")
    try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the consent step did not show")
    try await ui.click("#agent-level-full")
    try await ui.waitUntil("__rebUiProbe.text('#agent-permission-warning').includes('request content and Canvas images included')", "the Full access warning did not show")
    try await agentConsentShowsLevel(ui, "Full access", "default")
    try await ui.click("#agent-consent-accept")
    try await ui.waitUntil("\(on) && __rebUiProbe.text('#agent-permission') === 'Full access'", timeout: 20, "Full access did not turn on")
    XCTAssertNil(ui.window.attachedSheet, "consent is the only confirmation: no sheet opens")
    // Full access is saved for the next app run like any level, and the dock
    // button carries it, with the dock closed too.
    XCTAssertEqual(try agentSavedLevel(expected), "full", "Full access is saved for the next app run")
    let mode = (try FileManager.default.attributesOfItem(atPath: expected.agentPreferences)[.posixPermissions] as? NSNumber)?.intValue
    XCTAssertEqual(mode, 0o600, "the saved agent choices are the researcher's alone")
    let toggle = try await ui.json("({level: document.getElementById('agent-toggle').dataset.level ?? null, label: document.getElementById('agent-toggle').getAttribute('aria-label'), dot: getComputedStyle(document.getElementById('agent-toggle'), '::after').backgroundColor})")
    XCTAssertEqual(toggle["level"] as? String, "full", "\(toggle)")
    XCTAssertEqual(toggle["label"] as? String, "Agent, on at Full access", "\(toggle)")
    XCTAssertNotEqual(toggle["dot"] as? String ?? "rgba(0, 0, 0, 0)", "rgba(0, 0, 0, 0)", "the toggle shows the level dot: \(toggle)")
    try await ui.click("#agent-close")
    try await ui.waitUntil("document.getElementById('agent-dock').hidden", "the dock did not close")
    try await ui.screenshot("agent-toggle-full-closed")
    try await ui.click("#agent-toggle")
    try await ui.waitUntil("!document.getElementById('agent-dock').hidden && \(on)", "the dock did not open again on")
    let fullTools = try await ui.value("webkit.messageHandlers.rebAgent.postMessage({op: 'status'}).then(status => [status.engine.permission, status.tools.some(tool => tool.name === 'get_artifact_text')].join(','))") as? String
    XCTAssertEqual(fullTools, "full,true", "native runs Full access with the content reads")
    try await agentLayoutIsClean(ui, "full access")
    try await ui.screenshot("agent-badge-full")
    try await ui.click("#agent-more")
    try await ui.waitUntil("!document.getElementById('agent-menu').hidden && !document.getElementById('agent-lower-read-only').hidden", "the lower choices did not show")
    // The menu is a popover over the log, so only its own text is checked.
    let menuClipped = try await ui.value("__rebUiProbe.clippedText('#agent-menu')") as? [String] ?? ["no probe result"]
    XCTAssertEqual(menuClipped, [], "the lower choices fit in the menu")
    try await ui.screenshot("agent-menu-lower")
    try await ui.click("#agent-lower-read-only")
    try await ui.waitUntil("__rebUiProbe.text('#agent-permission') === 'Read only' && __rebUiProbe.text('#agent-log').includes('Permission lowered to Read only')", timeout: 15, "lowering did not apply")
    let lowered = try await ui.value("webkit.messageHandlers.rebAgent.postMessage({op: 'status'}).then(status => [status.engine.phase, status.engine.permission, status.tools.some(tool => tool.name === 'get_artifact_text')].join(','))") as? String
    XCTAssertEqual(lowered, "ready,read-only,false", "native lowered the level and kept the agent on")
    XCTAssertEqual(try agentSavedLevel(expected), "read-only", "a lowered level is saved")
    try await ui.screenshot("agent-badge-lowered")
    try await agentTurnOff(ui)
    try await ui.click("#agent-close")
    // A Claude subscription turn through the real bridge, the stand-in claude
    // CLI and the packaged tool server, then a full stop of the CLI.
    try await ui.reload()
    try await ui.click("#agent-toggle")
    try await ui.click("[data-provider=\"claude\"]")
    try await ui.click("[data-auth=\"subscription\"]")
    try await ui.waitUntil("__rebUiProbe.text('#agent-account-text').includes('through your Claude CLI')", timeout: 20,
      "the Claude CLI did not report its sign-in")
    try await agentLayoutIsClean(ui, "claude subscription")
    try await ui.screenshot("agent-claude-subscription")
    try await ui.click("#agent-turn-on")
    try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the subscription consent did not show")
    let disclosure = try await ui.value("__rebUiProbe.text('#agent-surface')") as? String ?? ""
    XCTAssert(disclosure.contains("Claude CLI installed and signed in on this Mac") && disclosure.contains("own local use"),
      "the disclosure names the researcher's own CLI: \(disclosure)")
    try await ui.click("#agent-consent-accept")
    try await ui.waitUntil(on, timeout: 20, "the subscription agent did not turn on")
    try await ui.click("#agent-input")
    try await ui.type("What did the CLI read? SCENARIO:read")
    try await ui.key(36, "\r")
    // "Looking at the session." and get_session_summary come only from the stand-in CLI.
    try await ui.waitUntil("__rebUiProbe.text('#agent-log').includes('Looking at the session.') " +
      "&& [...document.querySelectorAll('.agent-tool-summary')].some(row => row.textContent.includes('get_session_summary') && row.querySelector('.agent-tool-state-done')) " +
      "&& document.getElementById('agent-send').getAttribute('aria-label') === 'Send'", timeout: 30, "the CLI turn did not finish")
    let cliLog = try await ui.value("__rebUiProbe.text('#agent-log')") as? String ?? ""
    XCTAssert(cliLog.contains("get_session_summary"), "the CLI's tool call is visible: \(cliLog)")
    try await agentLayoutIsClean(ui, "claude subscription turn")
    try await ui.screenshot("agent-claude-cli-turn")
    try await agentTurnOff(ui)
    try await ui.waitUntil("!\(on)", timeout: 15, "the subscription agent did not turn off")
    let cliStopped = try await ui.value("webkit.messageHandlers.rebAgent.postMessage({op: 'status'}).then(status => status.engine.cliRunning)") as? Bool
    XCTAssertEqual(cliStopped, false, "turning off ends the CLI")
    try await ui.click("[data-auth=\"key\"]")
    try await ui.click("#agent-close")
  }

  // A researcher copies a request while the agent's answer streams in: native
  // hands the page an event about every 20 ms, some of them between the press
  // and the click, and the copy still keeps the activation WebKit asks of a
  // clipboard write. It runs after test0AgentPanel, on the document the app
  // loaded, which alone reaches the agent bridge.
  @MainActor
  func test0bCopyWhileAgentStreams() async throws {
    let expected = try Expectations.load()
    let pasteboard = NSPasteboard.general
    let saved = pasteboard.string(forType: .string)
    defer { pasteboard.clearContents(); if let saved { pasteboard.setString(saved, forType: .string) } }
    let ui = try await prepare(windowSizes[0])
    let on = "['ready', 'running', 'stopped'].includes(document.getElementById('agent-dock').dataset.state)"
    try await ui.click("#agent-toggle")
    try await ui.waitUntil("__rebUiProbe.count('#agent-turn-on') === 1 && !document.getElementById('agent-turn-on').disabled", "the setup state did not show")
    try await ui.click("#agent-turn-on")
    try await ui.waitUntil("__rebUiProbe.count('#agent-consent-accept') === 1", "the consent step did not show")
    try await ui.click("#agent-level-read-only")
    try await ui.click("#agent-consent-accept")
    try await ui.waitUntil("\(on) && __rebUiProbe.count('#agent-consent-accept') === 0", timeout: 20, "the agent did not turn on")
    try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
    try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
    // The dock stacks the Traffic split at this width; the list stays usable.
    try await assertTrafficListRows(ui, "agent dock traffic detail", shortSplit: true, atLeast: 5)
    try await assertFooterItemsWhole(ui, "agent dock traffic detail")
    try await assertTrafficScopeClear(ui, "agent dock traffic detail")
    // The dock dragged to its widest: its divider keeps the workspace 540 px.
    try await widestDock(ui, "agent dock", divider: "agent") {
      try await assertTrafficListRows(ui, "agent dock at its widest", shortSplit: true, atLeast: 2)
      try await assertFooterItemsWhole(ui, "agent dock at its widest")
      try await ui.screenshot("traffic-agent-dock-widest")
    }
    // A window 1,101 px wide beside the default dock leaves the list about 555 px.
    try await ui.resize(width: 1101, height: windowSizes[0].height)
    try await assertTrafficScopeClear(ui, "agent dock in a 1101 px window")
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)
    // The stand-in provider streams this answer a word at a time until the app hangs up.
    try await ui.click("#agent-input")
    try await ui.type("Stream slowly")
    try await ui.key(36, "\r")
    let streamed = "(__rebUiProbe.text('#agent-log').match(/streamed-word-/g) ?? []).length"
    try await ui.waitUntil("\(streamed) > 0", timeout: 20, "the answer did not start streaming")
    for attempt in 1...5 {
      try await ui.waitUntil("document.querySelector('#request-copy-url').textContent === 'Copy'", "Copy did not return to its label")
      try await ui.click("#request-copy-url")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') !== null", "the Copy menu did not open")
      pasteboard.clearContents()
      let before = try await ui.value(streamed) as? Int ?? 0
      try await ui.click(".traffic-row-menu [role=menuitem]", containing: "Copy as cURL", holding: .milliseconds(150))
      try await ui.waitUntil("document.querySelector('#request-copy-url').textContent !== 'Copy'", "Copy as cURL did not finish")
      let after = try await ui.value(streamed) as? Int ?? 0
      XCTAssertGreaterThan(after, before, "attempt \(attempt): the answer streamed through the click")
      let copied = try await ui.json("({label: document.querySelector('#request-copy-url').textContent, notice: document.querySelector('#investigation-notice')?.textContent ?? ''})")
      XCTAssertEqual(copied["label"] as? String, "Copied", "attempt \(attempt): \(copied)")
      let curl = pasteboard.string(forType: .string) ?? ""
      XCTAssertTrue(curl.hasPrefix("curl 'https://\(expected.requestBodyHost)/"), "attempt \(attempt): \(curl)")
    }
    let streaming = try await ui.value("document.getElementById('agent-send').getAttribute('aria-label') !== 'Send'") as? Bool
    XCTAssertEqual(streaming, true, "the answer was still streaming after the last copy")
    try await ui.screenshot("agent-copy-while-streaming")
    try await agentTurnOff(ui)
    try await ui.waitUntil("!\(on)", timeout: 15, "the agent did not turn off")
    try await ui.click("#agent-close")
  }

  // Data sharing in this session. The driver saved it on, so the titlebar
  // says so at every size and its label opens Settings. Off there applies at
  // once: the label goes, and the dock says nothing goes to a model provider
  // and offers no way to turn the agent on. On again applies only from the
  // next session. The session panel and the agent bridge answer only the
  // document the app loaded, so this runs before any test opens the start
  // panel, and after the only tests that turn the agent on.
  @MainActor
  func test0cDataSharingThisSession() async throws {
    let ui = try await prepare(windowSizes[0])
    let expected = try Expectations.load()
    try await ui.waitUntil("document.getElementById('session-sharing').hidden === false", "the titlebar does not say data sharing is on")
    let shown = try await ui.json("({text: document.getElementById('session-sharing').textContent, title: document.getElementById('session-sharing').title, localOnly: document.getElementById('local-only').hidden})")
    XCTAssertEqual(shown["text"] as? String, "Data sharing on", "\(shown)")
    XCTAssertEqual(shown["localOnly"] as? Bool, true, "the status bar claims Local only beside Data sharing on: \(shown)")
    XCTAssertTrue((shown["title"] as? String ?? "").contains("model provider"), "\(shown)")
    for size in windowSizes {
      try await ui.resize(width: size.width, height: size.height)
      try await assertLayout(ui, ".titlebar", "\(size.name) titlebar with data sharing")
      try await ui.screenshot("titlebar-data-sharing-\(size.name)")
    }
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)

    do {
      try await ui.click("#session-sharing")
      let settings = try await settingsWindow()
      try await waitFor("the titlebar label did not bring Settings forward") { settings.isKeyWindow }
      let sharing: NSButton = try settingsView(settings, "settings-data-sharing")
      let status: NSTextField = try settingsView(settings, "settings-sharing-status")
      XCTAssertEqual(sharing.state, .on)
      XCTAssertTrue(status.stringValue.hasPrefix("On for this session"), status.stringValue)

      settings.makeFirstResponder(sharing)
      try nativeKey(settings, 49, " ")
      try await waitFor("Space did not turn data sharing off") { sharing.state == .off }
      XCTAssertEqual(status.stringValue, "Off for this session: the in-app agent sends nothing captured to a model provider.")
      // The switch is the in-app agent's; reb-api mcp clients keep their own flags.
      let mcpNote: NSTextField = try settingsView(settings, "settings-mcp-note")
      // Word joiners (U+2060) keep each flag on one line; the words are plain.
      let mcpText = mcpNote.stringValue.replacingOccurrences(of: "\u{2060}", with: "")
      XCTAssertTrue(mcpText.contains("scripts/reb-api-mcp.sh") && mcpText.contains("--permission or --allow-content"), mcpText)
      let disclosure: NSTextField = try settingsView(settings, "settings-agent-disclosure")
      XCTAssertTrue(disclosure.stringValue.contains("your question, the excerpts you pin and the results of the tools")
        && disclosure.stringValue.contains("Full access also sends captured content"), disclosure.stringValue)
      var stored = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.settingsStore))) as? [String: Any]
      XCTAssertEqual(stored?["data_sharing"] as? Bool, false, "\(String(describing: stored))")
      try await ui.waitUntil("document.getElementById('session-sharing').hidden", "the titlebar still names data sharing")
      let localOnly = try await ui.value("document.getElementById('local-only').hidden") as? Bool
      XCTAssertEqual(localOnly, false, "the status bar says Local only again once sharing is off")
      if try await ui.value("document.getElementById('agent-dock').hidden") as? Bool == true { try await ui.click("#agent-toggle") }
      try await ui.waitUntil("document.getElementById('agent-surface').textContent.includes('Data sharing is off')",
        "the dock does not say data sharing is off")
      let notice = try await ui.value("document.getElementById('agent-surface').textContent") as? String ?? ""
      XCTAssertTrue(notice.contains("The in-app agent sends nothing from this session") && notice.contains("not this switch"), notice)
      let turnOn = try await ui.value("document.getElementById('agent-turn-on') === null") as? Bool
      XCTAssertEqual(turnOn, true, "nothing can turn the agent on")
      try await agentLayoutIsClean(ui, "data sharing off")
      try await ui.screenshot("agent-dock-sharing-off")
      // Its notice opens Settings.
      try await ui.click("#agent-open-settings")
      try await waitFor("Open Settings did not bring Settings forward") { settings.isKeyWindow }

      settings.makeFirstResponder(sharing)
      try nativeKey(settings, 49, " ")
      try await waitFor("Space did not turn data sharing on") { sharing.state == .on }
      XCTAssertEqual(status.stringValue, "This session started with data sharing off and keeps it off. It applies from the next session.")
      stored = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: expected.settingsStore))) as? [String: Any]
      XCTAssertEqual(stored?["data_sharing"] as? Bool, true, "\(String(describing: stored))")
      try await ui.waitUntil("document.getElementById('agent-surface').textContent.includes('Data sharing starts next session')",
        "the dock does not say sharing waits for the next session")
      let still = try await ui.value("document.getElementById('session-sharing').hidden") as? Bool
      XCTAssertEqual(still, true, "this session keeps sharing off")
      try await settingsScreenshot(ui, settings, "settings-sharing-next-session", showing: sharing)
      try nativeKey(settings, 53, "\u{1b}")
      try await waitFor("Escape did not close Settings") { !settings.isVisible }
      try await ui.click("#agent-close")
    } catch {
      NSApp.windows.first { $0.identifier?.rawValue == "origin-trace-settings" }?.close()
      throw error
    }
  }

  @MainActor
  private func restoreDarkTheme(_ ui: Harness) async throws {
    _ = try await ui.script(
      "if (document.documentElement.dataset.theme === 'light') document.querySelector('#theme-toggle').click(); return true;")
    try await ui.waitUntil("document.documentElement.dataset.theme === 'dark'", "the dark theme did not come back")
  }

  // Earlier rows of this session come back after a reload, citations included,
  // so an answer is the cited row after the latest matching question.
  private func answered(_ question: String) -> String {
    "(() => { const rows = [...document.querySelectorAll('#agent-log .agent-row')]; " +
      "const asked = rows.findLastIndex(row => row.classList.contains('agent-row-user') && row.textContent.includes(\(String(reflecting: question)))); " +
      "return asked >= 0 && rows.slice(asked + 1).some(row => row.querySelector('.agent-cite')); })()"
  }

  private func settled(_ question: String) -> String {
    "(\(answered(question)) && (() => { const rows = [...document.querySelectorAll('#agent-log .agent-row')]; " +
      "const asked = rows.findLastIndex(row => row.classList.contains('agent-row-user') && row.textContent.includes(\(String(reflecting: question)))); " +
      "return rows.slice(asked + 1).some(row => row.querySelector('.agent-cite-note')); })())"
  }
}
