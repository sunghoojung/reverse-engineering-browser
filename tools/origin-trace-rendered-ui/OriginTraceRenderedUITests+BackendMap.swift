import XCTest

extension OriginTraceRenderedUITests {
  // Backend opens from the sidebar at both sizes, reads the session's map once,
  // and lays out its tabs, lists and detail without clipping. Arrow keys move
  // between the tabs and between hosts, and the selection follows; captured
  // host names stay text. A citation opens Traffic with its row in view. The
  // rail keeps every workspace and action inside the minimum window.
  @MainActor
  func test46BackendMap() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      let rail = try await ui.json("""
        (() => { const bar = document.querySelector('#sidebar');
          return {overflow: bar.scrollHeight - bar.clientHeight}; })()
        """)
      XCTAssertEqual((rail["overflow"] as? NSNumber)?.intValue ?? -1, 0, "\(size.name): the sidebar does not overflow: \(rail)")
      try await show(ui, "backend")
      try await ui.waitUntil("""
        document.querySelector('#screen-backend').getAttribute('aria-busy') !== 'true' &&
          document.querySelector('#screen-backend .backend-map-status').textContent.includes('requests')
        """, "\(size.name): the backend map did not load")
      let notice = try await ui.value("document.querySelector('#screen-backend .backend-map-notice').dataset.kind") as? String
      XCTAssertNotEqual(notice, "error", "\(size.name): the map read failed")
      try await assertLayout(ui, "#screen-backend", "\(size.name) backend stack")
      try await assertInert(ui, "\(size.name) backend stack")
      try await ui.screenshot("backend-stack-\(size.name)")
      _ = try await ui.value("document.querySelector('#backend-tab-stack').focus()")
      try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("""
        !document.querySelector('#backend-panel-hosts').hidden &&
          document.activeElement === document.querySelector('#backend-tab-hosts')
        """, "\(size.name): Right Arrow did not move to Hosts")
      let hosts = try await ui.value("document.querySelectorAll('#screen-backend .backend-map-host-list .backend-map-item').length") as? Int ?? 0
      XCTAssertGreaterThan(hosts, 0, "\(size.name): Hosts lists the session's hosts")
      if hosts > 1 {
        _ = try await ui.value("document.querySelector('#screen-backend .backend-map-host-list .backend-map-item').focus()")
        try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
        try await ui.waitUntil("""
          (() => { const items = [...document.querySelectorAll('#screen-backend .backend-map-host-list .backend-map-item')];
            return items[1] === document.activeElement && items[1].getAttribute('aria-pressed') === 'true'; })()
          """, "\(size.name): Down Arrow did not select the next host")
      }
      try await assertLayout(ui, "#screen-backend", "\(size.name) backend hosts")
      try await assertInert(ui, "\(size.name) backend hosts")
      try await ui.screenshot("backend-hosts-\(size.name)")
      try await lightScreenshot(ui, "backend-hosts", size.name, scope: "#screen-backend")
      // A citation opens Traffic with its row in view and the keyboard on it.
      let cited = try await ui.value("""
        (() => { for (const host of document.querySelectorAll('#screen-backend .backend-map-host-list .backend-map-item')) {
            host.click();
            const row = [...document.querySelectorAll('#screen-backend .backend-map-host-detail .backend-map-evidence')].at(-1);
            if (row) { row.scrollIntoView({block: 'nearest'}); const lines = row.getClientRects().length && Math.round(row.clientHeight / parseFloat(getComputedStyle(row).lineHeight));
              row.click(); return lines > 1 ? `${row.textContent} takes ${lines} lines` : row.dataset.rowId; } }
          return ''; })()
        """) as? String ?? ""
      XCTAssertNotEqual(cited, "", "\(size.name): no route of a host cites a Traffic row")
      try await ui.waitUntil("""
        document.activeElement?.matches('#screen-traffic .request-row[aria-selected="true"]') === true
        """, "\(size.name): the citation \(cited) did not put the keyboard on its Traffic row")
      let row = try await ui.value("document.activeElement.dataset.requestId") as? String ?? ""
      // A route's citation is one line, however long its row's identity is.
      XCTAssertEqual(cited, row, "\(size.name): the citation opened another row or wraps")
      try await assertFullyVisible(ui, "#screen-traffic .request-row[aria-selected=\"true\"]", "\(size.name) cited Traffic row")
      try await ui.screenshot("backend-citation-\(size.name)")
    }
  }
}
