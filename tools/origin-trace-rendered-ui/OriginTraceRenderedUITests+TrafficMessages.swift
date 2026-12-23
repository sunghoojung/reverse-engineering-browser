import XCTest

extension OriginTraceRenderedUITests {
  // A WebSocket is a row of Traffic with a Messages tab in place of a body and a
  // response: how it ended, what went each way in order, a filter, and one
  // message whole. The rows are copied from the recorded store in
  // tools/fixtures/native-websocket: 500 small messages of which only those near
  // the view are in the page, a connection Shields refused and one whose log
  // lacks a segment. The list and the message each scroll in their own area, and
  // Escape closes the message before the request.
  @MainActor
  func test49WebSocketMessages() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .type-filter[data-filter=\"socket\"]")
      try await ui.waitUntil("document.querySelectorAll('#screen-traffic .request-row').length === 4", "\(size.name): the type filter does not list the four connections")
      try await openSocket(ui, "ticks", size.name)
      try await ui.waitUntil("document.querySelectorAll('#messages-inspector .traffic-message-rows [data-direction]').length > 5",
        "\(size.name): the messages did not load")
      let tabs = try await ui.json("""
        ({shown: [...document.querySelectorAll('#screen-traffic .inspector-tab')].filter(tab => !tab.hidden).map(tab => tab.textContent),
          state: document.querySelector('.traffic-message-state').innerText, totals: document.querySelector('.traffic-message-totals').innerText,
          count: document.querySelector('.traffic-message-count').innerText, rows: document.querySelectorAll('.traffic-message-rows .traffic-message-row').length})
        """)
      XCTAssertEqual(tabs["shown"] as? [String], ["General", "Messages", "Headers", "Cookies", "Initiator", "Timing", "Signals", "Evidence"], size.name)
      XCTAssertTrue((tabs["state"] as? String ?? "").hasPrefix("Closed by the page"), "\(size.name): \(tabs)")
      XCTAssertEqual(tabs["count"] as? String, "500 messages", size.name)
      XCTAssertLessThan(tabs["rows"] as? Int ?? .max, 120, "\(size.name): only the rows near the view are in the page")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) messages")
      try await ui.screenshot("traffic-messages-\(size.name)")

      // The keyboard goes through the list; End is the last message.
      _ = try await ui.value("document.querySelector('.traffic-message-rows').focus({focusVisible: true})")
      try await ui.key(119, "\u{F72B}", modifiers: [.function])
      try await ui.waitUntil("document.querySelector('.traffic-message .traffic-response-code') !== null", "\(size.name): End did not open the last message")
      let last = try await ui.json("""
        (() => { const row = document.querySelector('.traffic-message-rows [aria-selected="true"]'), list = document.querySelector('.traffic-message-rows');
          const box = row?.getBoundingClientRect(), view = list.getBoundingClientRect(), code = document.querySelector('.traffic-message .traffic-response-code').getBoundingClientRect(),
            pane = document.querySelector('#messages-inspector').getBoundingClientRect();
          return {index: row?.dataset.index, visible: box && box.top >= view.top - 1 && box.bottom <= view.bottom + 1, active: document.activeElement === list,
            codeInside: code.height >= 40 && code.bottom <= pane.bottom + 1 && code.right <= pane.right + 1}; })()
        """)
      XCTAssertEqual(last["index"] as? String, "499", "\(size.name): \(last)")
      XCTAssertEqual(last["visible"] as? Bool, true, "\(size.name): the selected row is in view: \(last)")
      XCTAssertEqual(last["active"] as? Bool, true, "\(size.name): the keyboard stays in the list: \(last)")
      XCTAssertEqual(last["codeInside"] as? Bool, true, "\(size.name): the message is inside the pane: \(last)")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) selected message")
      try await ui.screenshot("traffic-message-selected-\(size.name)")
      try await lightScreenshot(ui, "traffic-message-selected", size.name, scope: "#screen-traffic")
      try await ui.key(53, "\u{1B}")
      let closed = try await ui.json("""
        ({message: document.querySelector('.traffic-message').hidden, request: !document.querySelector('#screen-traffic .detail-pane').hidden})
        """)
      XCTAssertEqual(closed["message"] as? Bool, true, "\(size.name): Escape closes the message: \(closed)")
      XCTAssertEqual(closed["request"] as? Bool, true, "\(size.name): and leaves the request open: \(closed)")

      // A filter by direction counts what it left.
      try await ui.click(".traffic-message-tools button", containing: "Received")
      try await ui.waitUntil("/^\\d+ of 500 messages$/.test(document.querySelector('.traffic-message-count').innerText) && [...document.querySelectorAll('.traffic-message-rows [data-direction]')].every(row => row.dataset.direction === 'received')",
        "\(size.name): the direction filter did not apply")

      // What a session lacks is said where it is missing.
      try await openSocket(ui, "disk", size.name)
      try await ui.waitUntil("document.querySelector('.traffic-message-rows [data-direction=\"none\"]')?.innerText.includes('Not stored') === true",
        "\(size.name): the missing segment has no row")
      let gap = try await ui.value("document.querySelector('.traffic-message-gap').innerText") as? String ?? ""
      XCTAssertTrue(gap.contains("not stored whole"), "\(size.name): \(gap)")
      try await ui.screenshot("traffic-messages-missing-\(size.name)")

      try await openSocket(ui, "beacon", size.name)
      try await ui.waitUntil("document.querySelector('.traffic-message-empty').innerText.startsWith('It never opened')", "\(size.name): a refused connection says why it has no message")
      let blocked = try await ui.value("document.querySelector('.traffic-message-state').innerText") as? String ?? ""
      XCTAssertEqual(blocked, "Blocked by Shields. The request never reached the server.", size.name)

      // General has the same facts, and another kind of request its own tabs again.
      try await openSocket(ui, "chat", size.name)
      try await ui.click("#inspector-tab-general")
      try await ui.waitUntil("document.querySelector('#exchange-inspector .traffic-socket')?.innerText.includes('permessage-deflate') === true", "\(size.name): General has no handshake")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) socket general")
      try await assertInert(ui, "\(size.name) sockets")
      try await ui.screenshot("traffic-socket-general-\(size.name)")
      try await ui.click("#screen-traffic .type-filter[data-filter=\"all\"]")
      try await ui.reveal("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await ui.click("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await ui.waitUntil("document.querySelector('#inspector-tab-messages').hidden && !document.querySelector('#inspector-tab-response').hidden",
        "\(size.name): a request without messages still offers them")
    }
  }

  @MainActor
  private func openSocket(_ ui: Harness, _ name: String, _ context: String) async throws {
    try await ui.reveal("#screen-traffic .request-row", containing: name)
    try await ui.click("#screen-traffic .request-row", containing: name)
    try await ui.waitUntil("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.innerText.includes('\(name)') === true && !document.querySelector('#inspector-tab-messages').hidden",
      "\(context): the \(name) connection did not open")
    try await ui.click("#inspector-tab-messages")
  }
}
