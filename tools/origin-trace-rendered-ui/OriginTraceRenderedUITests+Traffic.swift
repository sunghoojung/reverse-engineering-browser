import AppKit
import XCTest

extension OriginTraceRenderedUITests {
  // The Traffic footer's items break between each other in every layout: a
  // count, such as "98.0 kB transferred ·", never breaks, and a longer item
  // breaks only when it fills the width it flows in: the status's own, or
  // the footer's where the status has no box and its items flow among the
  // footer's buttons. The footer sits below the rows and inside the list,
  // whatever its height.
  @MainActor
  func assertFooterItemsWhole(_ ui: Harness, _ context: String) async throws {
    let footer = try await ui.json("""
      (() => { const status = document.querySelector('#request-window-status');
        const flow = getComputedStyle(status).display === 'contents' ? status.parentElement : status, flowStyle = getComputedStyle(flow);
        const width = flow.getBoundingClientRect().width - parseFloat(flowStyle.paddingLeft) - parseFloat(flowStyle.paddingRight)
          - parseFloat(flowStyle.borderLeftWidth) - parseFloat(flowStyle.borderRightWidth);
        const lines = item => { const range = document.createRange(); range.selectNodeContents(item);
          return new Set([...range.getClientRects()].filter(rect => rect.width > 0).map(rect => Math.round(rect.top))).size; };
        const items = [...status.children], counts = items.filter(item => item.matches('.request-window-count'));
        const box = selector => document.querySelector(selector).getBoundingClientRect();
        const rows = box('#request-rows'), bar = box('#screen-traffic .request-window'), pane = box('#screen-traffic .request-pane');
        const broken = items.filter(item => lines(item) > 1 && (counts.includes(item) || item.getBoundingClientRect().width < width - 1));
        return {items: items.length, counts: counts.length, broken: broken.map(item => item.textContent),
          lines: lines(status), width, text: status.textContent, display: getComputedStyle(status).display,
          rowsBottom: rows.bottom, footerTop: bar.top, footerBottom: bar.bottom, paneBottom: pane.bottom}; })()
      """)
    print("RENDERED_UI_TRAFFIC_FOOTER \(context) \(footer)")
    XCTAssertEqual(footer["counts"] as? Int, 3, "\(context): requests, transferred and resources are separate counts: \(footer)")
    XCTAssertEqual(footer["broken"] as? [String] ?? ["unreadable"], [], "\(context): a footer item broke across lines: \(footer)")
    XCTAssertLessThanOrEqual(footer["rowsBottom"] as? Double ?? .infinity, (footer["footerTop"] as? Double ?? 0) + 1,
      "\(context): the footer covers no row: \(footer)")
    XCTAssertLessThanOrEqual(footer["footerBottom"] as? Double ?? .infinity, (footer["paneBottom"] as? Double ?? 0) + 1,
      "\(context): the list cuts off its footer: \(footer)")
  }

  // The time overview sits above the column header and the footer is whole
  // inside the list, with the Console open as with it closed. A list the
  // Console leaves short, for its width, puts the overview behind the footer's
  // Time range.
  @MainActor
  func assertTrafficListInOrder(_ ui: Harness, _ context: String, compact: Bool) async throws {
    try await ui.settle()
    let list = try await ui.json("""
      (() => { const box = selector => { const node = document.querySelector(selector); if (!node?.getClientRects().length) return null;
          const rect = node.getBoundingClientRect(); return {top: rect.top, bottom: rect.bottom}; };
        const pane = box('#screen-traffic .request-pane'), overview = box('#request-overview'), head = box('#screen-traffic .request-head'),
          rows = box('#request-rows'), footer = box('#screen-traffic .request-window');
        return {overviewShown: Boolean(overview), rangeButton: Boolean(box('#request-overview-toggle')),
          overviewAbove: !overview || overview.bottom <= head.top + 1, rowsBelowHead: head.bottom <= rows.top + 1,
          footerInside: rows.bottom <= footer.top + 1 && footer.bottom <= pane.bottom + 1, pane, overview, head, rows, footer}; })()
      """)
    print("RENDERED_UI_TRAFFIC_ORDER \(context) \(list)")
    XCTAssertEqual(list["overviewShown"] as? Bool, !compact, "\(context): the overview is \(compact ? "behind Time range" : "shown"): \(list)")
    XCTAssertEqual(list["rangeButton"] as? Bool, compact, "\(context): Time range stands in for the overview only when it is folded: \(list)")
    XCTAssertEqual(list["overviewAbove"] as? Bool, true, "\(context): the overview is above the column header: \(list)")
    XCTAssertEqual(list["rowsBelowHead"] as? Bool, true, "\(context): the rows are below the column header: \(list)")
    XCTAssertEqual(list["footerInside"] as? Bool, true, "\(context): the footer is whole below the rows: \(list)")
  }

  // A list stacked above an open request keeps whole rows in view, whether
  // the window or a dock stacked it (#551): the short split compacts the
  // list's chrome and gives it the larger share.
  @MainActor
  func assertTrafficListRows(_ ui: Harness, _ context: String, shortSplit: Bool, atLeast minimum: Int) async throws {
    let list = try await ui.json("""
      (() => { const rows = document.querySelector('#request-rows'), row = rows.querySelector('.request-row');
        const grid = document.querySelector('#screen-traffic .traffic-grid'), box = node => node.getBoundingClientRect();
        return {shortSplit: grid.dataset.shortSplit ?? 'unset', split: box(grid).height, list: box(grid.querySelector('.request-pane')).height,
          rowsHeight: rows.clientHeight, rowHeight: row?.offsetHeight ?? 0,
          visible: row ? Math.floor((rows.clientHeight + 0.5) / row.offsetHeight) : 0}; })()
      """)
    print("RENDERED_UI_TRAFFIC_ROWS \(context) \(list)")
    XCTAssertEqual(list["shortSplit"] as? String, String(shortSplit), "\(context): the split's compact state: \(list)")
    XCTAssertGreaterThanOrEqual(list["visible"] as? Int ?? 0, minimum, "\(context): the list keeps \(minimum) whole rows in view: \(list)")
  }

  // The tab strip, its "+N tabs" menu and the Domain filter keep apart at any
  // width a window or dock leaves the list, and the selected tab shows whole:
  // a short split puts them on the filter's line only where they fit.
  @MainActor
  func assertTrafficScopeClear(_ ui: Harness, _ context: String, inline: Bool? = nil, layout: Bool = true) async throws {
    try await ui.settle()
    let scope = try await ui.json("""
      (() => { const box = node => { if (!node || !node.getClientRects().length) return null; const rect = node.getBoundingClientRect();
          return {left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom}; };
        const meet = (a, b) => Boolean(a && b && a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5);
        const strip = document.querySelector('#request-tab-scopes'), chip = strip.querySelector('[aria-selected="true"]'), name = chip?.querySelector('strong');
        const parts = {strip: box(strip), menu: box(document.querySelector('#request-tab-more')), domain: box(document.querySelector('#screen-traffic .request-domain-filter')),
          chip: box(chip), list: box(document.querySelector('#screen-traffic .request-pane'))};
        return {inline: document.querySelector('#screen-traffic .traffic-grid').dataset.scopeInline ?? 'unset',
          list: parts.list ? Math.round(parts.list.right - parts.list.left) : 0, chip: chip?.textContent ?? '', menu: document.querySelector('#request-tab-more').hidden ? '' : 'shown',
          collisions: [['strip', 'menu'], ['strip', 'domain'], ['menu', 'domain']].filter(([a, b]) => meet(parts[a], parts[b])).map(pair => pair.join(' and ')),
          chipWhole: Boolean(parts.chip && parts.strip && parts.chip.left >= parts.strip.left - 0.5 && parts.chip.right <= parts.strip.right + 0.5
            && name && name.scrollWidth <= name.clientWidth + 0.5),
          domainInside: Boolean(parts.domain && parts.list && parts.domain.right <= parts.list.right + 0.5)}; })()
      """)
    print("RENDERED_UI_TRAFFIC_SCOPE \(context) \(scope)")
    XCTAssertEqual(scope["collisions"] as? [String] ?? ["unreadable"], [], "\(context): the tab strip, its menu and Domain overlap: \(scope)")
    XCTAssertEqual(scope["chipWhole"] as? Bool, true, "\(context): the selected tab shows whole: \(scope)")
    XCTAssertEqual(scope["domainInside"] as? Bool, true, "\(context): Domain stays inside the list: \(scope)")
    if let inline { XCTAssertEqual(scope["inline"] as? String, String(inline), "\(context): the tab filters' line: \(scope)") }
    if layout { try await assertLayout(ui, "#screen-traffic .request-pane", "\(context) list controls") }
  }

  // Beside a short stacked inspector the timing strip waits behind the
  // footer's Time range button, which shows and hides it from the keyboard
  // or a click; a range set on it keeps it shown.
  @MainActor
  private func assertTimeRangeReachable(_ ui: Harness, _ context: String) async throws {
    let strip = "getComputedStyle(document.querySelector('#request-overview')).display"
    let expanded = "document.querySelector('#request-overview-toggle').getAttribute('aria-expanded')"
    let hiddenFirst = try await ui.value(strip) as? String
    XCTAssertEqual(hiddenFirst, "none", "\(context): the strip waits behind its button")
    try await assertFullyVisible(ui, "#request-overview-toggle", "\(context) Time range button")
    try await ui.click("#request-overview-toggle")
    try await ui.waitUntil("\(strip) !== 'none' && \(expanded) === 'true'", "\(context): Time range did not show the strip")
    try await assertFullyVisible(ui, "#request-overview .overview-track", "\(context) timing strip")
    try await assertLayout(ui, "#screen-traffic .request-pane", "\(context) timing strip shown")
    try await ui.screenshot("traffic-time-range-shown-\(context.replacingOccurrences(of: " ", with: "-"))")
    _ = try await ui.value("document.querySelector('#request-overview .overview-track').focus()")
    try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
    try await ui.waitUntil("state.trafficRange !== null && document.querySelector('#request-overview-toggle').hidden", "\(context): a range on the shown strip did not hold it")
    try await ui.key(53, "\u{1B}")
    try await ui.waitUntil("state.trafficRange === null && \(strip) !== 'none'", "\(context): clearing the range closed a strip the button opened")
    _ = try await ui.value("document.querySelector('#request-overview-toggle').focus()")
    try await ui.key(36, "\r")
    try await ui.waitUntil("\(strip) === 'none' && \(expanded) === 'false'", "\(context): Time range did not hide the strip from the keyboard")
    let focused = try await ui.value("document.activeElement?.id") as? String
    XCTAssertEqual(focused, "request-overview-toggle", "\(context): focus stays on the button")
  }

  // Columns fit the table, every cell with text has a tooltip, and Size, the
  // waterfall and the timing strip follow the fixture's recorded lengths and
  // timestamps. The strip and the column menu work from the keyboard.
  @MainActor
  private func assertTrafficColumns(_ ui: Harness, _ context: String) async throws {
    // Only rows near the view are mounted, and item-3 is below the first screen.
    try await ui.reveal("#screen-traffic .request-row", containing: "item-3.scroll.test")
    let table = try await ui.json("""
      (() => { const shown = cell => cell.getBoundingClientRect().width > 0;
        const row = [...document.querySelectorAll('#screen-traffic .request-row')].find(node => node.innerText.includes('item-3.scroll.test'));
        return {visible: [...document.querySelectorAll('#screen-traffic .request-head [data-column]')].filter(shown).map(cell => cell.dataset.column),
          untitled: [...document.querySelectorAll('#screen-traffic .request-row [data-column]')].filter(cell => shown(cell) && cell.textContent.trim() && !cell.title).length,
          footer: document.querySelector('#request-window-status').textContent,
          bars: document.querySelectorAll('#request-overview .overview-bar').length,
          size: row?.querySelector('.size-transfer')?.textContent ?? '', sizeTitle: row?.querySelector('.request-size')?.title ?? '',
          waterfall: row?.querySelector('.waterfall-bar')?.getBoundingClientRect().width ?? -1}; })()
      """)
    print("RENDERED_UI_TRAFFIC_COLUMNS \(context) \(table)")
    _ = try await ui.value("document.querySelector('#request-rows').scrollTop = 0")
    try await ui.waitUntil("document.querySelector('#screen-traffic .request-row')?.getAttribute('aria-posinset') === '1'", "\(context): the list did not return to its first row")
    let visible = table["visible"] as? [String] ?? []
    XCTAssertEqual(visible.first, "name", "\(context): Name always shows")
    XCTAssertTrue(visible.contains("status") && visible.contains("time"), "\(context): narrow tables drop low-priority columns first: \(visible)")
    XCTAssertFalse(visible.contains("protocol"), "\(context): Protocol is hidden by default")
    if context == "normal" {
      XCTAssertEqual(visible, ["name", "status", "type", "method", "initiator", "size", "time", "waterfall"], "\(context): default columns")
      XCTAssertGreaterThan(table["waterfall"] as? Double ?? 0, 0, "\(context): a completed request has a waterfall bar")
    }
    XCTAssertEqual(table["untitled"] as? Int, 0, "\(context): truncated cells have tooltips")
    let footer = table["footer"] as? String ?? ""
    XCTAssertTrue(footer.contains(" transferred · ") && footer.contains(" resources"), "\(context): footer totals: \(footer)")
    try await assertFooterItemsWhole(ui, context)
    XCTAssertEqual(table["bars"] as? Int, 120, "\(context): the timing strip has one bar per bucket")
    // syntheticTransferSize(3) in evidence-fixture.mjs.
    if visible.contains("size") {
      XCTAssertEqual(table["size"] as? String, "1.0 kB", "\(context): Size shows the recorded transfer size")
    }
    XCTAssertTrue((table["sizeTitle"] as? String ?? "").contains("Transferred: 1,030 bytes."), "\(context): Size tooltip is exact: \(table)")
    _ = try await ui.value("document.querySelector('#request-overview .overview-track').focus()")
    try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
    try await ui.waitUntil("state.trafficRange !== null", "\(context): Right Arrow on the timing strip did not select a time range")
    try await assertLayout(ui, "#screen-traffic", "\(context) traffic time range")
    try await ui.screenshot("traffic-time-range-\(context)")
    try await ui.key(53, "\u{1B}")
    try await ui.waitUntil("state.trafficRange === null", "\(context): Escape did not clear the time range")
    _ = try await ui.value("document.querySelector('#screen-traffic .request-head [data-column=\"name\"]').focus()")
    try await ui.key(109, "\u{F70D}", modifiers: [.shift, .function])
    try await ui.waitUntil("document.activeElement?.closest('.column-menu') !== null", "\(context): Shift+F10 did not open the column menu")
    // A column the width dropped is on but not shown, so the menu must not read as simply checked.
    let droppedColumnsRead = try await ui.value("[...document.querySelectorAll('.column-menu [role=menuitemcheckbox]')].filter(item => (document.querySelector('.request-table')?.dataset.hiddenColumns ?? '').split(' ').includes(item.dataset.columnId) && item.getAttribute('aria-checked') === 'true').length") as? Int ?? -1
    XCTAssertEqual(droppedColumnsRead, 0, "\(context): a column the width dropped must not read as shown")
    try await assertLayout(ui, ".column-menu", "\(context) column menu")
    try await ui.screenshot("traffic-column-menu-\(context)")
    // A mouse click toggles a column and keeps the menu open: WebKit does not
    // focus a clicked button, so the press must not read as focus leaving.
    let protocolItem = ".column-menu [data-column-id=\"protocol\"]"
    try await ui.click(protocolItem)
    try await ui.waitUntil("document.querySelector('\(protocolItem)')?.getAttribute('aria-checked') !== 'false'", "\(context): a click did not turn the Protocol column on")
    try await ui.click(protocolItem)
    try await ui.waitUntil("document.querySelector('\(protocolItem)')?.getAttribute('aria-checked') === 'false'", "\(context): a second click did not turn the Protocol column off")
    _ = try await ui.value("document.querySelector('.column-menu [role=menuitemcheckbox]:not(:disabled)').focus()")
    try await ui.key(53, "\u{1B}")
    try await ui.waitUntil("document.querySelector('.column-menu') === null && document.activeElement?.dataset.column === 'name'",
      "\(context): Escape did not close the column menu and return focus")
  }

  @MainActor
  func test1TrafficRequests() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.waitUntil("__rebUiProbe.count('#screen-traffic .request-row') > 0", "no request rows rendered")
      // Only rows in view and 8 on each side are mounted; every row names its place in the whole list.
      let list = try await ui.json("""
        (() => { const rows = [...document.querySelectorAll('#screen-traffic .request-row')];
          return {mounted: rows.length, size: Number(rows[0].getAttribute('aria-setsize')),
            view: Math.ceil(document.querySelector('#request-rows').clientHeight / rows[0].offsetHeight)}; })()
        """)
      XCTAssertGreaterThanOrEqual(list["size"] as? Int ?? 0, expected.requestCount, "\(size.name): retained native requests are listed: \(list)")
      XCTAssertLessThanOrEqual(list["mounted"] as? Int ?? .max, (list["view"] as? Int ?? 0) + 17, "\(size.name): only rows near the view are mounted: \(list)")
      // Rows and the footer come from the session request index, not the newest window.
      let indexed = try await ui.value("state.trafficIndex?.answer()?.document.total ?? -1") as? Int ?? -1
      XCTAssertGreaterThanOrEqual(indexed, expected.requestCount, "\(size.name): the request index lists the session")
      let footer = try await ui.json("""
        ({text: document.querySelector('#request-window-status').textContent, total: (\(indexed)).toLocaleString('en-US')})
        """)
      let total = footer["total"] as? String ?? "?"
      XCTAssertTrue((footer["text"] as? String ?? "").hasPrefix("\(total) requests"), "\(size.name): footer counts the session: \(footer)")
      try await assertTrafficColumns(ui, size.name)
      // A stored session is a fixed set; none of its requests is new.
      let latestHidden = try await ui.value("document.querySelector('#request-latest').hidden") as? Bool
      XCTAssertEqual(latestHidden, true, "\(size.name): a stored session must not claim new requests")
      try await assertLayout(ui, ".sidebar", "\(size.name) sidebar")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) traffic list")
      try await ui.screenshot("traffic-list-\(size.name)")

      let scroll = try await ui.json("__rebUiProbe.scrollToEnd('#screen-traffic .request-row', '.request-row')")
      XCTAssertEqual(scroll["scrollable"] as? Bool, true, "\(size.name): request list must scroll: \(scroll)")
      XCTAssertEqual(scroll["moved"] as? Bool, true, "\(size.name): request list scroll position must change")
      try await ui.waitUntil("""
        (() => { const last = [...document.querySelectorAll('#screen-traffic .request-row')].at(-1);
          const list = document.querySelector('#request-rows').getBoundingClientRect(), rect = last?.getBoundingClientRect();
          return Boolean(last) && last.getAttribute('aria-posinset') === last.getAttribute('aria-setsize') &&
            rect.height > 0 && rect.top >= list.top - 1 && rect.bottom <= list.bottom + 1; })()
        """, "\(size.name): the last request did not mount at the end of the list")
      try await ui.screenshot("traffic-list-scrolled-\(size.name)")

      try await ui.click("#screen-traffic .request-row", containing: "inert.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let rowText = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"], #screen-traffic .request-row.selected')?.innerText ?? ''") as? String ?? ""
      XCTAssertTrue(rowText.contains(expected.hostileUrlMarker), "\(size.name): hostile URL renders as literal text: \(rowText)")
      try await assertInert(ui, "\(size.name) traffic detail")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) traffic detail")
      try await assertFooterItemsWhole(ui, "\(size.name) traffic detail")
      // Beside the inspector at the default window, below it at the narrowest.
      try await assertTrafficListRows(ui, "\(size.name) traffic detail", shortSplit: size.name == "narrow", atLeast: size.name == "narrow" ? 4 : 8)
      try await assertTrafficScopeClear(ui, "\(size.name) traffic detail", inline: size.name == "narrow")
      try await ui.screenshot("traffic-detail-\(size.name)")

      // End and Home reach the ends of the whole list through unmounted rows; focus follows the selection.
      let ends: [(UInt16, String, String, String)] = [
        (119, "\u{F72B}", "document.activeElement.getAttribute('aria-setsize')", "End"), (115, "\u{F729}", "'1'", "Home")]
      for (code, character, position, name) in ends {
        try await ui.key(code, character, modifiers: [.function])
        try await ui.waitUntil("""
          document.activeElement?.classList.contains('request-row') && document.activeElement.getAttribute('aria-selected') === 'true' &&
            document.activeElement.getAttribute('aria-posinset') === \(position)
          """, "\(size.name): \(name) did not select and focus that end of the list")
      }
      if size.name == "narrow" { try await assertTimeRangeReachable(ui, "narrow traffic detail") }
    }
  }

  // Native rows carry header, cookie and response body records; guest bytecode
  // is binary. Traffic, Export and Sources offer only what that evidence supports.
  @MainActor
  func test7NativeOnlyTrafficExportAndBytecode() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let tabs = try await ui.value("[...document.querySelectorAll('#screen-traffic .inspector-tab')].filter(tab => tab.checkVisibility()).map(tab => tab.innerText.trim()).join('|')") as? String ?? ""
      XCTAssertEqual(tabs, "General|Headers|Payload|Preview|Response|Cookies|Initiator|Timing|Signals|Evidence", "\(size.name): Traffic offers native header, payload, response and cookie tabs, no Compare tab")
      let search = try await ui.value("document.querySelectorAll('#request-search-scope, #request-search-status, #traffic-comparison').length") as? Int ?? -1
      XCTAssertEqual(search, 0, "\(size.name): content search and comparison are removed, not hidden")
      let general = try await ui.value("document.querySelector('#exchange-inspector').innerText") as? String ?? ""
      XCTAssertTrue(general.contains("Response bodies are on the Response tab."), "\(size.name): native coverage is explicit: \(general)")
      let panes = try await ui.value("document.querySelectorAll('#exchange-inspector .exchange-pane').length") as? Int ?? -1
      XCTAssertEqual(panes, 0, "\(size.name): no permanently empty request/response header panes")
      // A horizontal scrollbar takes height from the strip and covers the tabs.
      let strip = try await ui.json("(() => { const strip = document.querySelector('#screen-traffic .inspector-tabs'); return {client: strip.clientHeight, content: strip.querySelector('.inspector-tab').offsetHeight}; })()")
      XCTAssertGreaterThanOrEqual(strip["client"] as? Int ?? 0, strip["content"] as? Int ?? 1, "\(size.name): the inspector tabs are not clipped: \(strip)")
      let hiddenTabs = try await ui.value("(() => { const box = document.querySelector('#screen-traffic .inspector-tabs').getBoundingClientRect(); return [...document.querySelectorAll('#screen-traffic .inspector-tab')].filter(tab => tab.checkVisibility()).filter(tab => { const rect = tab.getBoundingClientRect(); return rect.left < box.left || rect.right > box.right + 1 || rect.bottom > box.bottom + 1; }).map(tab => tab.innerText.trim()).join('|'); })()") as? String ?? "unknown"
      XCTAssertEqual(hiddenTabs, "", "\(size.name): every inspector tab is inside the strip")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) traffic general")
      try await ui.screenshot("traffic-general-\(size.name)")

      // The trace actions leave the signal rows room to be read at every width.
      try await ui.click("#inspector-tab-signals")
      try await ui.waitUntil("document.querySelector('#inspector-tab-signals').getAttribute('aria-selected') === 'true' && !document.querySelector('#request-inspector').hidden", "\(size.name): Signals did not open")
      let signals = try await ui.json("({tree: Math.round(document.querySelector('#field-tree').getBoundingClientRect().width), pane: document.querySelector('#screen-traffic .detail-pane').clientWidth})")
      XCTAssertGreaterThanOrEqual(signals["tree"] as? Int ?? 0, 320, "\(size.name): the trace actions squeeze the signal rows: \(signals)")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) traffic signals")
      try await ui.screenshot("traffic-signals-\(size.name)")
      try await ui.click("#inspector-tab-general")

      try await ui.click("#open-captured-export")
      try await ui.waitUntil("document.querySelector('#captured-export-dialog').open", "export dialog did not open")
      let exportState = try await ui.json("""
        ({formats: [...document.querySelector('[data-export-format]').options].filter(option => !option.hidden).map(option => option.value),
          format: document.querySelector('[data-export-format]').value,
          scope: document.querySelector('[data-export-scope]').value,
          scopes: [...document.querySelector('[data-export-scope]').options].filter(option => !option.hidden).map(option => option.textContent),
          policy: document.querySelector('[data-export-policy]').value,
          policies: [...document.querySelector('[data-export-policy]').options].filter(option => !option.hidden).map(option => option.value),
          fileShown: !document.querySelector('[data-export-file-field]').hidden,
          title: document.querySelector('#captured-export-title').innerText,
          context: document.querySelector('#captured-export-context').innerText})
        """)
      XCTAssertEqual(exportState["formats"] as? [String], ["traffic_har", "sdl"], "\(size.name): Traffic exports its HAR, or converts a local schema: \(exportState)")
      XCTAssertEqual(exportState["format"] as? String, "traffic_har")
      XCTAssertEqual(exportState["scope"] as? String, "list", "\(size.name): the list's Export starts on the list")
      XCTAssertEqual((exportState["scopes"] as? [String])?.first, "Selected request", "\(size.name): \(exportState)")
      XCTAssertTrue((exportState["scopes"] as? [String])?.last?.hasPrefix("All requests · ") == true, "\(size.name): \(exportState)")
      XCTAssertEqual(exportState["policy"] as? String, "raw", "\(size.name): Raw is the default")
      XCTAssertEqual(exportState["policies"] as? [String], ["raw", "credentials_withheld"], "\(size.name): \(exportState)")
      XCTAssertEqual(exportState["fileShown"] as? Bool, false, "\(size.name): the file field is the SDL format's")
      XCTAssertEqual(exportState["title"] as? String, "Export Traffic")
      XCTAssertTrue((exportState["context"] as? String ?? "").hasPrefix("Selected: GET "), "\(size.name): the selected row is named: \(exportState)")
      try await assertLayout(ui, "#captured-export-dialog", "\(size.name) export dialog")
      try await ui.screenshot("export-native-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("!document.querySelector('#captured-export-dialog').open", "Escape did not close export")

      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"109\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('00000000')", "golden guest bytecode did not render as hex")
      let golden = try await ui.value("document.querySelector('#source-code').innerText") as? String ?? ""
      XCTAssertTrue(golden.contains("00000000  00 42 00 00"), "\(size.name): real guest bytecode shows its bytes: \(golden)")
      XCTAssertTrue(golden.contains("|.B..|"), "\(size.name): printable column replaces control bytes")
      XCTAssertFalse(golden.contains("\u{0}"), "\(size.name): NUL bytes are never decoded as text")
      let language = try await ui.value("document.querySelector('#source-language').innerText") as? String
      XCTAssertEqual(language, "Guest bytecode hex", "\(size.name): bytecode is labeled as a hex view")

      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"310\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('3c 69 6d 67')", "hostile bytecode did not render as hex")
      let hostile = try await ui.value("document.querySelector('#source-code').innerText") as? String ?? ""
      let prefix = String(expected.hostileBytecodeMarkup.prefix(16))
      XCTAssertTrue(hostile.contains("|\(prefix)|"), "\(size.name): markup bytes appear only as printable hex-view text: \(hostile)")
      XCTAssertTrue(hostile.contains("ff fe 00 80"), "\(size.name): invalid UTF-8 stays as bytes")
      XCTAssertFalse(hostile.contains("\u{FFFD}"), "\(size.name): no lossy UTF-8 replacement characters")
      try await assertInert(ui, "\(size.name) bytecode hex")
      let icon = try await ui.json("""
        (() => { const icon = document.querySelector('.source-editor-tab[aria-selected="true"] .source-file-icon');
          return {text: icon?.innerText ?? '', clipped: icon ? icon.scrollWidth > icon.clientWidth + 1 : true}; })()
        """)
      XCTAssertEqual(icon["text"] as? String, "BC", "\(size.name): editor tab names the bytecode kind")
      XCTAssertEqual(icon["clipped"] as? Bool, false, "\(size.name): the two-letter kind icon is not clipped")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources bytecode")
      try await ui.screenshot("sources-bytecode-\(size.name)")
    }
  }

  // protocol/native-network-v3.md: a service worker's install-time fetch sits in
  // the tab that registered it, marked as such, and requests no page caused are
  // named in the footer instead of listed.
  // The row menu copies what the request sent, read from its HAR entry, and
  // the dialog exports that HAR. Each copy is read back from the pasteboard.
  @MainActor
  func test43TrafficCopyMenuAndHarExport() async throws {
    let expected = try Expectations.load()
    let pasteboard = NSPasteboard.general
    let saved = pasteboard.string(forType: .string)
    defer { pasteboard.clearContents(); if let saved { pasteboard.setString(saved, forType: .string) } }
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.click("#request-copy-url")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') !== null", "the Copy menu did not open")
      let menu = try await ui.json("""
        ({items: [...document.querySelectorAll('.traffic-row-menu [role=menuitem]')].map(item => item.textContent + (item.disabled ? ' (disabled)' : '')),
          focused: document.activeElement?.textContent, expanded: document.querySelector('#request-copy-url').getAttribute('aria-expanded')})
        """)
      XCTAssertEqual(menu["items"] as? [String], ["Copy URL", "Copy as cURL", "Copy as fetch", "Export HAR…"], "\(size.name): \(menu)")
      XCTAssertEqual(menu["focused"] as? String, "Copy URL", "\(size.name): the first action takes focus")
      XCTAssertEqual(menu["expanded"] as? String, "true")
      try await assertLayout(ui, ".traffic-row-menu", "\(size.name) copy menu")
      try await ui.screenshot("traffic-copy-menu-\(size.name)")
      pasteboard.clearContents()
      try await ui.click(".traffic-row-menu [role=menuitem]", containing: "Copy as cURL")
      try await ui.waitUntil("document.querySelector('#request-copy-url').textContent !== 'Copy'", "Copy as cURL did not finish")
      let copied = try await ui.json("({label: document.querySelector('#request-copy-url').textContent, notice: document.querySelector('#investigation-notice')?.textContent ?? ''})")
      XCTAssertEqual(copied["label"] as? String, "Copied", "\(size.name): \(copied)")
      let curl = pasteboard.string(forType: .string) ?? ""
      XCTAssertTrue(curl.hasPrefix("curl 'https://\(expected.requestBodyHost)/getcaptcha/site-key?s="), "\(size.name): \(curl)")
      for part in ["-H 'cookie: sid=fixture'", "-H 'x-note: \(expected.headerValueMarker)'", "--data-raw '"] {
        XCTAssertTrue(curl.contains(part), "\(size.name): cURL carries \(part): \(curl)")
      }
      XCTAssertFalse(curl.contains(":method") || curl.contains(" -X "), "\(size.name): pseudo-headers and a redundant -X are left out: \(curl)")
      let focus = try await ui.value("document.activeElement?.id ?? ''") as? String
      XCTAssertEqual(focus, "request-copy-url", "\(size.name): focus returns to Copy")
      try await assertInert(ui, "\(size.name) copy menu")

      // Shift+F10 on the focused row opens the same menu; Escape returns focus to the row.
      _ = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]').focus({focusVisible:true})")
      try await ui.key(109, "\u{F70D}", modifiers: [.shift, .function])
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') !== null", "Shift+F10 did not open the row menu")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      let moved = try await ui.value("document.activeElement?.textContent") as? String
      XCTAssertEqual(moved, "Copy as cURL", "\(size.name): Down moves through the actions")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') === null", "Escape did not close the row menu")
      let rowFocus = try await ui.value("document.activeElement?.classList.contains('request-row') ?? false") as? Bool
      XCTAssertEqual(rowFocus, true, "\(size.name): Escape returns focus to the row")

      // A right-click selects the row it is on and opens its menu: a host-only row has no URL to copy.
      try await ui.rightClick("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') !== null", "right-click did not open the row menu")
      let other = try await ui.json("""
        ({selected: document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.innerText ?? '',
          url: document.querySelector('.traffic-row-menu [role=menuitem]').disabled})
        """)
      XCTAssertTrue((other["selected"] as? String ?? "").contains("item-3.scroll.test"), "\(size.name): right-click selects its row: \(other)")
      XCTAssertEqual(other["url"] as? Bool, true, "\(size.name): a host-only row has no URL to copy")
      try await ui.screenshot("traffic-row-menu-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') === null", "Escape did not close the right-click menu")

      // Export HAR… opens the dialog on that row; Copy puts its archive on the pasteboard.
      try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
      try await ui.waitUntil("document.querySelector('#selected-url').textContent.includes('\(expected.requestBodyHost)')", "the body row was not selected again")
      try await ui.click("#request-copy-url")
      try await ui.waitUntil("document.querySelector('.traffic-row-menu') !== null", "the Copy menu did not reopen")
      try await ui.click(".traffic-row-menu [role=menuitem]", containing: "Export HAR")
      try await ui.waitUntil("document.querySelector('#captured-export-dialog').open", "Export HAR… did not open the dialog")
      let dialog = try await ui.json("""
        ({scope: document.querySelector('[data-export-scope]').value, policy: document.querySelector('[data-export-policy]').value,
          context: document.querySelector('#captured-export-context').innerText})
        """)
      XCTAssertEqual(dialog["scope"] as? String, "selected", "\(size.name): \(dialog)")
      XCTAssertEqual(dialog["policy"] as? String, "raw")
      XCTAssertTrue((dialog["context"] as? String ?? "").hasPrefix("Selected: POST https://\(expected.requestBodyHost)/"), "\(size.name): \(dialog)")
      try await assertInert(ui, "\(size.name) Traffic export")
      try await assertLayout(ui, "#captured-export-dialog", "\(size.name) Traffic export")
      try await ui.screenshot("traffic-har-export-\(size.name)")
      _ = try await ui.value("(() => { const field = document.querySelector('[data-export-destination]'); field.value = 'copy'; field.dispatchEvent(new Event('change')); return true; })()")
      pasteboard.clearContents()
      let cleared = pasteboard.changeCount
      try await ui.click("[data-export-submit]")
      do {
        try await ui.waitUntil("document.querySelector('[data-export-status]').textContent.includes('Copied locally')", "the HAR was not copied")
      } catch {
        // WebKit refuses a write when the pasteboard changes while its text
        // is read, and says only NotAllowedError; this says whether it did.
        throw HarnessError("\(error) [pasteboard changes since it was cleared: \(pasteboard.changeCount - cleared), types: \(pasteboard.types?.map(\.rawValue) ?? [])]")
      }
      let har = try JSONSerialization.jsonObject(with: Data((pasteboard.string(forType: .string) ?? "").utf8)) as? [String: Any]
      let log = har?["log"] as? [String: Any]
      let entries = log?["entries"] as? [[String: Any]] ?? []
      // The archive is whole, and says that no record names a response body.
      let facts = log?["_reb"] as? [String: Any] ?? [:]
      XCTAssertTrue(facts["error"] is NSNull, "\(size.name): \(facts)")
      XCTAssertEqual(facts["complete"] as? Bool, false, "\(size.name): \(facts)")
      XCTAssertEqual((facts["missing"] as? [[String: Any]])?.map { $0["part"] as? String }, ["response_body"], "\(size.name): \(facts)")
      XCTAssertEqual(entries.count, 1, "\(size.name): one hop, one entry")
      XCTAssertEqual((entries.first?["request"] as? [String: Any])?["method"] as? String, "POST")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("!document.querySelector('#captured-export-dialog').open", "Escape did not close export")
    }
  }

  @MainActor
  func test28ServiceWorkerRegistrantAndNoPageCounts() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      _ = try await ui.value("""
        (() => { const filter = document.querySelector('#request-filter'); filter.value = '\(expected.registrantHost)';
          filter.dispatchEvent(new Event('input', {bubbles: true})); })()
        """)
      try await ui.reveal("#screen-traffic .request-row", containing: expected.registrantHost)
      let state = try await ui.json("""
        (() => { const row = [...document.querySelectorAll('#screen-traffic .request-row')]
            .find(node => node.innerText.includes('\(expected.registrantHost)'));
          return {marker: row?.querySelector('.request-tab-link')?.textContent ?? '',
            footer: document.querySelector('#request-window-status').textContent,
            unresolvedHidden: document.querySelector('#request-unresolved').hidden}; })()
        """)
      XCTAssertTrue((state["marker"] as? String ?? "").contains("Service worker · installed from 1 tab"),
                    "\(size.name): the registrant link is marked on its row: \(state)")
      XCTAssertTrue((state["footer"] as? String ?? "").contains("2\u{00a0}service worker requests not recorded"),
                    "\(size.name): the footer names the counted no-page requests: \(state)")
      XCTAssertEqual(state["unresolvedHidden"] as? Bool, true, "\(size.name): the linked row is no capture error")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) service worker registrant")
      try await ui.screenshot("traffic-registrant-\(size.name)")
    }
  }

  // protocol/native-network-v3.md "Requests answered in the renderer": a
  // memory-cache reuse is a complete row labelled (memory cache), and a request
  // its service worker ended without a response is Failed, never Pending.
  @MainActor
  func test29RendererAnsweredRows() async throws {
    let expected = try Expectations.load()
    // The narrow layout drops Size and Status, so the row's label and the Size
    // tooltip carry what the cells show.
    let selected = """
      (() => {
        const row = document.querySelector('#screen-traffic .request-row[aria-selected="true"]');
        return {label: row?.getAttribute('aria-label') ?? '', size: row?.querySelector('[data-column="size"]')?.title ?? '',
          general: document.querySelector('#exchange-inspector').innerText};
      })()
      """
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.memoryCacheHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let reused = try await ui.json(selected)
      let label = reused["label"] as? String ?? ""
      XCTAssertTrue(label.contains("(memory cache)") && label.contains(", 200,"),
        "\(size.name): a reuse is a complete (memory cache) row with its status: \(label)")
      XCTAssertTrue((reused["size"] as? String ?? "").contains("Served from the memory cache"),
        "\(size.name): the Size tooltip says no request was made")
      let general = reused["general"] as? String ?? ""
      XCTAssertTrue(general.contains("https://\(expected.memoryCacheHost)\(expected.memoryCacheTarget)"),
        "\(size.name): General shows the reused URL: \(general)")
      XCTAssertTrue(general.contains("(the memory cache) and made no request"), "\(size.name): General says no request was made")
      XCTAssertFalse(general.contains("Headers tab shows retained headers"), "\(size.name): no request record is promised")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) memory-cache row")
      try await ui.screenshot("traffic-memory-cache-\(size.name)")

      try await ui.click("#screen-traffic .request-row", containing: expected.serviceWorkerFailedHost)
      try await ui.waitUntil("document.querySelector('#exchange-inspector').innerText.includes('\(expected.serviceWorkerFailedHost)')",
        "the service-worker row did not open")
      let failed = (try await ui.json(selected))["label"] as? String ?? ""
      XCTAssertTrue(failed.contains("Failed") && failed.contains("(service worker)") && !failed.contains("Pending"),
        "\(size.name): the service worker's end is Failed, never Pending: \(failed)")
      try await ui.screenshot("traffic-service-worker-failed-\(size.name)")

      // The lost-end gap names its row without a request ID, so the row's
      // store read lacks it; the inspector keeps what the index row says.
      // The newest window keeps no gap records, so a row chosen before the
      // request index answers reads Pending, not yet checked against the
      // index, until that answer reaches it.
      try await ui.click("#screen-traffic .request-row", containing: expected.serviceWorkerLostHost)
      try await ui.waitUntil("""
        (() => { const text = document.querySelector('#exchange-inspector').innerText;
          return text.includes('\(expected.serviceWorkerLostHost)') && !text.includes('not yet checked against the request index'); })()
        """, "\(size.name): the lost-end row did not open, or the request index never answered for it")
      let lost = try await ui.json(selected)
      let lostLabel = lost["label"] as? String ?? ""
      XCTAssertTrue(lostLabel.contains("End lost") && !lostLabel.contains("Pending") && !lostLabel.contains("No loader"),
        "\(size.name): the table reads End lost: \(lostLabel)")
      let lostGeneral = lost["general"] as? String ?? ""
      XCTAssertTrue(lostGeneral.contains("End lost") && lostGeneral.contains("its outcome was not recorded"),
        "\(size.name): the inspector agrees with the table: \(lostGeneral)")
      XCTAssertFalse(lostGeneral.contains("Pending") || lostGeneral.contains("No loader"),
        "\(size.name): the inspector does not read Pending: \(lostGeneral)")
      let strip = try await ui.value("document.querySelector('#selected-status').textContent") as? String ?? ""
      XCTAssertEqual(strip, "end lost", "\(size.name): the selected strip agrees")
      try await ui.screenshot("traffic-service-worker-lost-\(size.name)")
    }
  }
}
