import XCTest

extension OriginTraceRenderedUITests {
  // A renderer record that no initiator edge reached reads as its own, weaker
  // class: after the gap it did not close, named as having no recorded link,
  // and reported beside coverage rather than inside it.
  // A content-session POST shows its query and retained JSON body on Payload as
  // a keyboard tree and as source; a metadata-only POST says why no bytes
  // exist. Markup in either never runs.
  @MainActor
  func test16RequestTargetAndBody() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let rowText = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.innerText ?? ''") as? String ?? ""
      // The row names the last path segment and the query; the tooltip has the full URL.
      let path = expected.requestBodyTarget.split(separator: "?", maxSplits: 1).first.map(String.init) ?? ""
      let shortName = (path.split(separator: "/").last.map(String.init) ?? "") + expected.requestBodyTarget.dropFirst(path.count)
      XCTAssertTrue(rowText.contains(shortName), "\(size.name): the row shows the captured last segment and query: \(rowText)")
      let nameTitle = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"] .request-name')?.title ?? ''") as? String ?? ""
      XCTAssertTrue(nameTitle.contains(expected.requestBodyTarget), "\(size.name): the name tooltip has the full URL: \(nameTitle)")
      try await ui.click("#inspector-tab-payload")
      try await ui.waitUntil("document.querySelector('#payload-inspector .traffic-payload-tree [role=\"treeitem\"]') !== null", "retained body did not load")
      let payload = try await ui.json("""
        ({tree: document.querySelector('#payload-inspector .traffic-payload-tree').innerText,
          query: document.querySelector('#payload-inspector [data-section="query"]').innerText,
          state: document.querySelector('#payload-inspector [data-section="payload"]').dataset.state,
          detailsOpen: document.querySelector('#payload-inspector .traffic-payload-details').open})
        """)
      XCTAssertEqual(payload["state"] as? String, "captured", "\(size.name): body record state")
      let tree = payload["tree"] as? String ?? ""
      let markup = expected.requestBodyMarker.components(separatedBy: "\"").first ?? expected.requestBodyMarker
      XCTAssertTrue(tree.contains("sitekey") && tree.contains(markup), "\(size.name): captured markup is literal text: \(tree)")
      let query = payload["query"] as? String ?? ""
      let marker = expected.requestBodyTarget.split(separator: "=", maxSplits: 1).last.map(String.init) ?? ""
      XCTAssertTrue(query.contains(marker), "\(size.name): the decoded query parameter is literal text: \(query)")
      XCTAssertEqual(payload["detailsOpen"] as? Bool, false, "\(size.name): Capture details starts collapsed")
      try await assertInert(ui, "\(size.name) request payload")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) request payload")
      try await ui.screenshot("traffic-payload-parsed-\(size.name)")

      // The tree is one Tab stop; arrow keys collapse, expand and move with a visible ring.
      _ = try await ui.value("document.querySelector('#payload-inspector .traffic-payload-tree [tabindex=\"0\"]').focus({focusVisible:true})")
      let expanded = "document.activeElement?.getAttribute('aria-expanded') ?? ''"
      try await ui.key(123, "\u{F702}", modifiers: [.function, .numericPad])
      let collapsed = try await ui.value(expanded) as? String
      XCTAssertEqual(collapsed, "false", "\(size.name): Left collapses the root")
      try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
      let reopened = try await ui.value(expanded) as? String
      XCTAssertEqual(reopened, "true", "\(size.name): Right expands the root")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      let focus = try await ui.json("__rebUiProbe.focusState()")
      let selected = try await ui.value("document.activeElement?.getAttribute('aria-selected') ?? ''") as? String
      XCTAssertEqual(selected, "true", "\(size.name): Down selects the next row: \(focus)")
      XCTAssertTrue((focus["element"] as? String ?? "").contains("sitekey"), "\(size.name): Down moves to the first key: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): the tree row shows keyboard focus: \(focus)")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): \(focus)")
      try await ui.screenshot("traffic-payload-keyboard-\(size.name)")

      try await ui.click("#payload-inspector .traffic-payload-details > summary")
      let details = try await ui.value("document.querySelector('#payload-inspector .traffic-payload-details').innerText") as? String ?? ""
      for phrase in ["Retained in full", "application/json", "SHA-256", "In-memory bytes", "Artifact ID"] {
        XCTAssertTrue(details.contains(phrase), "\(size.name): Capture details names \(phrase): \(details)")
      }
      XCTAssertFalse(details.contains("artifact URL"), "\(size.name): the duplicate URL row is gone: \(details)")
      try await ui.click("#payload-inspector button", containing: "Source")
      try await ui.waitUntil("document.querySelector('#payload-inspector .traffic-payload-lines .traffic-payload-line') !== null", "payload source did not render")
      // Raw text shows until the backend's layout arrives.
      try await ui.waitUntil("document.querySelector('#payload-inspector .traffic-payload-lines').innerText.includes('\"sitekey\": \"site-key\"')", "\(size.name): payload source was not laid out")
      let source = try await ui.value("document.querySelector('#payload-inspector .traffic-payload-lines').innerText") as? String ?? ""
      XCTAssertTrue(source.contains("\"sitekey\": \"site-key\""), "\(size.name): Source is pretty-printed: \(source.prefix(200))")
      try await assertInert(ui, "\(size.name) request payload source")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) request payload source")
      try await ui.screenshot("traffic-payload-source-\(size.name)")
      try await ui.click("#payload-inspector button", containing: "Parsed")

      try await ui.click("#screen-traffic .request-row", containing: expected.metadataBodyHost)
      try await ui.waitUntil(
        "(document.querySelector('#payload-inspector [data-section=\"payload\"]')?.innerText ?? '').includes('content capture was off')",
        "metadata-only body state did not render")
      let metadata = try await ui.value("document.querySelector('#payload-inspector').innerText") as? String ?? ""
      XCTAssertTrue(metadata.contains("application/x-www-form-urlencoded"), "\(size.name): metadata session keeps the type: \(metadata)")
      XCTAssertTrue(metadata.contains("recorded only in content capture sessions"), "\(size.name): metadata session stays host-only: \(metadata)")
      let views = try await ui.value("document.querySelectorAll('#payload-inspector .traffic-payload-view').length") as? Int ?? -1
      XCTAssertEqual(views, 0, "\(size.name): no payload view exists for a metadata-only request")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) metadata-only payload")
      try await ui.screenshot("traffic-payload-metadata-\(size.name)")
    }
  }

  // A retained response body reads as inert, colored text on Response and as a
  // JSON tree on Preview, with the keyboard reaching both tabs.
  @MainActor
  func test24ResponseAndPreviewTabs() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.responseBodyHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.click("#inspector-tab-response")
      try await ui.waitUntil("document.querySelector('#response-inspector .traffic-response-code') !== null", "retained response did not load")
      let response = try await ui.json("""
        ({text: document.querySelector('#response-inspector .traffic-response-code').innerText,
          panel: document.querySelector('#response-inspector').innerText,
          state: document.querySelector('#response-inspector').dataset.state,
          colored: document.querySelectorAll('#response-inspector .traffic-response-code .syntax-string').length,
          labelled: document.querySelector('#response-inspector').getAttribute('aria-labelledby')})
        """)
      XCTAssertEqual(response["state"] as? String, "captured", "\(size.name): response body record state")
      XCTAssertEqual(response["labelled"] as? String, "inspector-tab-response")
      // Response shows the JSON source and Preview quotes strings, so the marker's quotes stay escaped.
      let escapedMarker = expected.responseBodyMarker.replacingOccurrences(of: "\"", with: "\\\"")
      XCTAssertTrue((response["text"] as? String ?? "").contains(escapedMarker), "\(size.name): captured markup is literal text")
      XCTAssertGreaterThan(response["colored"] as? Int ?? 0, 0, "\(size.name): JSON strings are colored")
      for phrase in ["Retained in full", "application/json", "SHA-256", "Pretty print", "Wrap", "Hex", "Copy"] {
        XCTAssertTrue((response["panel"] as? String ?? "").contains(phrase), "\(size.name): Response names \(phrase)")
      }
      try await assertInert(ui, "\(size.name) response body")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) response body")
      try await ui.screenshot("traffic-response-\(size.name)")

      try await ui.click("#response-inspector [data-control='pretty']")
      try await ui.waitUntil("document.querySelectorAll('#response-inspector .traffic-response-line').length > 3", "pretty print did not split the body")
      // The shared code view: the backend Oxc layout, and a clicked token names its exact raw range.
      let notes = try await ui.value("document.querySelector('#response-inspector').innerText") as? String ?? ""
      XCTAssertFalse(notes.contains("Whitespace layout"), "\(size.name): JSON responses use the Oxc layout: \(notes)")
      try await ui.click("#response-inspector .traffic-response-code .syntax-key")
      try await ui.waitUntil("/ · raw \\d+:\\d+–\\d+:\\d+ \\(offsets \\d+–\\d+\\)$/.test(document.querySelector('#response-inspector .code-view-raw')?.textContent ?? '')",
        "\(size.name): a laid-out token did not report its raw range")
      try await assertInert(ui, "\(size.name) pretty response")

      // Left arrow from Response moves to Preview, as on every inspector tab.
      _ = try await ui.value("(document.querySelector('#inspector-tab-response').focus(), true)")
      try await ui.key(123, "\u{F702}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("document.activeElement?.id === 'inspector-tab-preview'", "arrow key did not reach Preview")
      try await ui.waitUntil("document.querySelector('#response-inspector .traffic-payload-tree') !== null", "JSON preview did not render")
      // The tree opens at the root; the captured string is two levels down.
      for key in ["tasks:", "0:"] {
        try await ui.click("#response-inspector .traffic-payload-tree [role=\"treeitem\"]", containing: key)
      }
      try await ui.waitUntil("document.querySelector('#response-inspector .traffic-payload-tree').textContent.includes('note')", "\(size.name): the nested preview row did not open")
      let preview = try await ui.value("document.querySelector('#response-inspector .traffic-payload-tree').textContent") as? String ?? ""
      XCTAssertTrue(preview.contains("challenge"), "\(size.name): the tree names its keys: \(preview)")
      XCTAssertTrue(preview.contains(escapedMarker), "\(size.name): tree strings are literal text")
      try await assertInert(ui, "\(size.name) response preview")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) response preview")
      try await ui.screenshot("traffic-preview-\(size.name)")
      try await ui.click("#inspector-tab-general")
    }
  }

  // protocol/native-network-v3.md "Bodies the proxy never sees": a memory-cache
  // reuse shows the retained bytes of the request it names and opens it, a
  // service worker's answer names the worker's own fetch of the same URL, a
  // stream still arriving says how much had arrived, and hex pages by range.
  @MainActor
  func test34ResponseBodyCases() async throws {
    let expected = try Expectations.load()
    let panel = "document.querySelector('#response-inspector').innerText"
    let code = "(document.querySelector('#response-inspector .traffic-response-code')?.innerText ?? '')"
    let row = { (request: Int) in "#screen-traffic .request-row[data-request-id$=\":R\(expected.bodyCaseProcess):\(request)\"]" }
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      // Rows mount as they scroll, so each is revealed by its path first. A
      // row shows its name (REUSED_TARGET without the slash) above its host.
      try await ui.click("#screen-traffic .request-row", containing: "sprite.json?v=1")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let selectedReuse = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.dataset.requestId ?? ''") as? String ?? ""
      XCTAssertTrue(selectedReuse.hasSuffix(":R\(expected.bodyCaseProcess):62"), "\(size.name): the reuse row is selected: \(selectedReuse)")
      try await ui.click("#inspector-tab-response")
      try await ui.waitUntil("document.querySelector('#response-inspector .traffic-response-code') !== null",
        "\(size.name): the reused request's bytes did not load")
      let reused = try await ui.json("""
        ({text: document.querySelector('#response-inspector .traffic-response-code').innerText,
          panel: document.querySelector('#response-inspector').innerText,
          state: document.querySelector('#response-inspector').dataset.state,
          open: document.querySelector('#response-inspector .traffic-response-open')?.textContent ?? ''})
        """)
      XCTAssertEqual(reused["state"] as? String, "memory_cache", "\(size.name): the reuse's body case")
      let reusedPanel = reused["panel"] as? String ?? ""
      for phrase in ["Reused from the memory cache", "That request's retained body is shown here", "Artifact (reused request)"] {
        XCTAssertTrue(reusedPanel.contains(phrase), "\(size.name): the reuse names \(phrase): \(reusedPanel)")
      }
      let escaped = expected.reusedMarker.replacingOccurrences(of: "\"", with: "\\\"")
      XCTAssertTrue((reused["text"] as? String ?? "").contains(escaped), "\(size.name): the reused bytes are literal text")
      XCTAssertTrue((reused["open"] as? String ?? "").hasPrefix("Open the request it reused"), "\(size.name): \(reused)")
      try await assertInert(ui, "\(size.name) reused response")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) reused response")
      try await ui.screenshot("traffic-response-memory-cache-\(size.name)")
      // The link selects the request whose response Blink reused.
      try await ui.click("#response-inspector .traffic-response-open")
      try await ui.waitUntil("(document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.dataset.requestId ?? '').endsWith(':R\(expected.bodyCaseProcess):61')",
        "\(size.name): the reuse did not open its source request")

      // A service worker's answer: no body for the page's request, and the
      // worker's own request for the same URL while it was open.
      _ = try await ui.reveal("#screen-traffic .request-row", containing: expected.workerAnswerHost)
      try await ui.click(row(63))
      try await ui.click("#inspector-tab-response")
      try await ui.waitUntil("\(panel).includes('requested this URL while this request was open')",
        "\(size.name): the worker's own fetch was not found")
      let answered = try await ui.value(panel) as? String ?? ""
      XCTAssertTrue(answered.contains("Served by a service worker") && answered.contains("The records do not say whether it answered with those bytes"),
        "\(size.name): \(answered)")
      let workerLink = try await ui.value("document.querySelector('#response-inspector .traffic-response-open')?.textContent ?? ''") as? String ?? ""
      XCTAssertTrue(workerLink.contains("Open the worker's request (retained in full)"), "\(size.name): \(workerLink)")
      let shownCode = try await ui.value("document.querySelectorAll('#response-inspector .traffic-response-code').length") as? Int
      XCTAssertEqual(shownCode, 0, "\(size.name): the worker's bytes are not shown as the page's")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) service worker answer")
      try await ui.screenshot("traffic-response-service-worker-\(size.name)")

      // A stream still arriving says how much had arrived at its snapshot.
      try await ui.click("#screen-traffic .request-row", containing: expected.partialHost)
      try await ui.click("#inspector-tab-response")
      try await ui.waitUntil("\(panel).includes('Still arriving: 1,100 bytes had arrived')", "\(size.name): the partial body is not said")
      let partial = try await ui.value(panel) as? String ?? ""
      XCTAssertTrue(partial.contains("at snapshot 2") && partial.contains("The record of the ended body replaces it"), "\(size.name): \(partial)")
      try await ui.screenshot("traffic-response-partial-\(size.name)")

      // Hex pages by range to the end of the body, one 256 KiB window at a time.
      try await ui.click("#screen-traffic .request-row", containing: expected.hexBodyHost)
      try await ui.click("#inspector-tab-response")
      try await ui.waitUntil("\(code).startsWith('00000000')", "\(size.name): the binary body did not open as hex")
      let first = try await ui.value(panel) as? String ?? ""
      XCTAssertTrue(first.contains("Hex shows bytes 0 to 262,143 of 614,400 bytes"), "\(size.name): \(first.prefix(400))")
      try await ui.click("#response-inspector [data-control='hex-next']")
      try await ui.waitUntil("\(code).startsWith('00040000')", "\(size.name): Next did not show the second window")
      try await ui.click("#response-inspector [data-control='hex-next']")
      try await ui.waitUntil("\(panel).includes('Hex shows bytes 524,288 to 614,399 of 614,400 bytes')",
        "\(size.name): the last window does not end the body")
      let stopped = try await ui.value("document.querySelector('#response-inspector [data-control=\"hex-next\"]').getAttribute('aria-disabled')") as? String
      XCTAssertEqual(stopped, "true", "\(size.name): Next stops at the end of the body")
      // The keyboard steps back.
      _ = try await ui.value("(document.querySelector('#response-inspector [data-control=\"hex-previous\"]').focus(), true)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("\(code).startsWith('00040000')", "\(size.name): Return on Previous did not step back")
      try await assertInert(ui, "\(size.name) hex window")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) hex window")
      try await ui.screenshot("traffic-response-hex-\(size.name)")
      try await ui.click("#inspector-tab-general")
    }
  }

  // protocol/native-network-v3.md: the Headers tab of a content-session request
  // shows General, response and request headers read from retained blocks;
  // markup in a value is literal text. A metadata-only request says why none exist.
  @MainActor
  func test25RequestHeaders() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.click("#inspector-tab-headers")
      try await ui.waitUntil("document.querySelectorAll('#headers-inspector .traffic-header-row').length === 6", "retained header blocks did not load")
      let headers = try await ui.json("""
        ({titles: [...document.querySelectorAll('#headers-inspector summary')].map(node => node.firstChild.textContent),
          text: document.querySelector('#headers-inspector').innerText,
          selected: document.querySelector('#inspector-tab-headers').getAttribute('aria-selected'),
          clipped: [...document.querySelectorAll('#headers-inspector .traffic-header-row')].some(row => row.scrollWidth > row.clientWidth + 1)})
        """)
      XCTAssertEqual(headers["titles"] as? [String] ?? [], ["General", "Response headers (200)", "Request headers"], "\(size.name): \(headers)")
      XCTAssertEqual(headers["selected"] as? String, "true", "\(size.name): the Headers tab is selected")
      XCTAssertEqual(headers["clipped"] as? Bool, false, "\(size.name): header rows are not clipped")
      let text = headers["text"] as? String ?? ""
      for phrase in ["127.0.0.1:8443", "set-cookie", ":method", expected.headerValueMarker] {
        XCTAssertTrue(text.contains(phrase), "\(size.name): Headers shows \(phrase): \(text)")
      }
      XCTAssertFalse(text.contains("Provisional headers are shown"), "\(size.name): the network block replaces provisional headers")
      try await assertInert(ui, "\(size.name) request headers")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) request headers")
      try await ui.screenshot("traffic-request-headers-\(size.name)")

      try await ui.click("#headers-inspector .traffic-headers-tools button", containing: "Raw")
      try await ui.waitUntil("document.querySelector('#headers-inspector .traffic-headers-raw') !== null", "Raw view did not open")
      let raw = try await ui.value("document.querySelector('#headers-inspector .traffic-headers-raw').innerText") as? String ?? ""
      XCTAssertTrue(raw.contains("set-cookie: hc=1; Secure; HttpOnly"), "\(size.name): Raw shows the exact block: \(raw)")
      try await ui.screenshot("traffic-request-headers-raw-\(size.name)")

      try await ui.click("#screen-traffic .request-row", containing: expected.metadataBodyHost)
      try await ui.waitUntil(
        "(document.querySelector('#headers-inspector')?.innerText ?? '').includes('recorded only in content capture sessions')",
        "metadata-only headers state did not render")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) metadata-only headers")
      try await ui.click("#inspector-tab-general")
    }
  }

  // "Cookies" in protocol/native-network-v3.md: the Cookies tab shows the
  // response and request cookies of retained lists, filtered-out request
  // cookies on request, a blocked Set-Cookie's reason, and a name's
  // provenance to the script that wrote it. Markup in a value is literal text.
  @MainActor
  func test26RequestCookies() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.requestBodyHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.click("#inspector-tab-cookies")
      try await ui.waitUntil("document.querySelectorAll('#cookies-inspector .traffic-cookie-table tbody tr').length === 3", "retained cookie lists did not load")
      let cookies = try await ui.json("""
        ({titles: [...document.querySelectorAll('#cookies-inspector summary')].map(node => node.firstChild.textContent),
          text: document.querySelector('#cookies-inspector').innerText,
          selected: document.querySelector('#inspector-tab-cookies').getAttribute('aria-selected'),
          blocked: document.querySelector('#cookies-inspector .traffic-cookie-blocked .traffic-cookie-col-blocked')?.title ?? '',
          tooltip: document.querySelector('#cookies-inspector .traffic-cookie-blocked .traffic-cookie-col-value')?.title ?? ''})
        """)
      XCTAssertEqual(cookies["titles"] as? [String] ?? [], ["Response cookies", "Request cookies"], "\(size.name): \(cookies)")
      XCTAssertEqual(cookies["selected"] as? String, "true", "\(size.name): the Cookies tab is selected")
      let text = cookies["text"] as? String ?? ""
      for phrase in ["hc", "sid", "track", "Show filtered out request cookies (1)", "Partition Key Site"] {
        XCTAssertTrue(text.contains(phrase), "\(size.name): Cookies shows \(phrase): \(text)")
      }
      XCTAssertFalse(text.contains("pref"), "\(size.name): filtered-out cookies stay hidden until asked for")
      XCTAssertTrue((cookies["blocked"] as? String ?? "").contains("SameSite=None without Secure"), "\(size.name): \(cookies)")
      XCTAssertEqual(cookies["tooltip"] as? String, expected.cookieValueMarker, "\(size.name): the full value is the tooltip")
      // A table cut at the pane's edge says how many columns are outside it.
      let cut = try await ui.json("""
        (() => { const boxes = [...document.querySelectorAll('#cookies-inspector .traffic-cookie-table-box')];
          return {boxes: boxes.length, wrong: boxes.filter(box => {
            const wrap = box.querySelector('.traffic-cookie-table-wrap'), hint = box.querySelector('.traffic-cookie-more');
            const shown = hint.getClientRects().length > 0 && /^\\d+ more columns? \u{2192}$/.test(hint.textContent);
            return shown !== (wrap.scrollWidth > wrap.clientWidth + 1 &&
              [...wrap.querySelectorAll('th[scope="col"]')].some(cell => cell.offsetLeft + cell.offsetWidth > wrap.clientWidth + 1));
          }).map(box => box.innerText.slice(0, 80))}; })()
        """)
      XCTAssertEqual(cut["boxes"] as? Int, 2, "\(size.name): \(cut)")
      XCTAssertEqual(cut["wrong"] as? [String] ?? ["none"], [], "\(size.name): a cut cookie table names its hidden columns")
      try await assertInert(ui, "\(size.name) request cookies")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) request cookies")
      try await ui.screenshot("traffic-request-cookies-\(size.name)")

      try await ui.click("#cookies-inspector .traffic-cookie-filter input")
      try await ui.waitUntil("(document.querySelector('#cookies-inspector')?.innerText ?? '').includes('samesite_strict')", "filtered-out cookies did not show")
      try await ui.click("#cookies-inspector .traffic-cookie-name", containing: "sid")
      try await ui.waitUntil("(document.querySelector('#cookies-inspector .traffic-cookie-provenance')?.innerText ?? '').includes('the value document.cookie set wrote')", "provenance did not link the script write")
      let provenance = try await ui.value("document.querySelector('#cookies-inspector .traffic-cookie-provenance').innerText") as? String ?? ""
      XCTAssertTrue(provenance.contains("script 77 at character 1234"), "\(size.name): \(provenance)")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) cookie provenance")
      try await ui.screenshot("traffic-cookie-provenance-\(size.name)")
      try await ui.click("#cookies-inspector .traffic-cookie-provenance button", containing: "Close")

      try await ui.click("#screen-traffic .request-row", containing: expected.metadataBodyHost)
      try await ui.waitUntil(
        "(document.querySelector('#cookies-inspector')?.innerText ?? '').includes('recorded only in content capture sessions')",
        "metadata-only cookies state did not render")

      // Timing reads in words and ms; the raw record is in the tooltip. The
      // Evidence button keeps its name and goes back to the tab it came from.
      try await ui.click("#inspector-tab-timing")
      let timing = try await ui.json("""
        (() => { const rows = [...document.querySelectorAll('#request-inspector .field-row')];
          return {text: rows.map(row => row.innerText).join('\\n'), first: rows[0]?.querySelector('.field-value').textContent ?? '',
            raw: rows[0]?.querySelector('.field-value').title ?? ''}; })()
        """)
      XCTAssertEqual(timing["first"] as? String, "0.000 ms", "\(size.name): \(timing)")
      XCTAssertTrue((timing["raw"] as? String ?? "").hasSuffix(" ns on the capture clock"), "\(size.name): \(timing)")
      XCTAssertFalse((timing["text"] as? String ?? "_").contains("_"), "\(size.name): Timing names steps in words: \(timing)")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) timing")
      try await ui.screenshot("traffic-timing-\(size.name)")
      for tab in ["evidence", "timing"] {
        try await ui.click("#request-evidence-toggle")
        let shown = try await ui.json("({tab: state.inspectorTab, name: document.querySelector('#request-evidence-toggle').textContent})")
        XCTAssertEqual(shown["tab"] as? String, tab, "\(size.name): \(shown)")
        XCTAssertEqual(shown["name"] as? String, "Evidence", "\(size.name): the button keeps its name")
      }
      try await ui.click("#inspector-tab-general")
    }
  }

  // A dedicated worker's request stack and its async callers resolve in their
  // own isolates (protocol/native-network-v3.md): a Promise.then registration
  // in the worker, a MessagePort post from another renderer, and a task
  // scheduled with no script, with the callers still not shown listed.
  @MainActor
  func test30WorkerInitiatorStack() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.workerStackHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      let initiatorCell = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"] .request-initiator')?.innerText ?? ''") as? String ?? ""
      XCTAssertTrue(initiatorCell.contains("worker.js:2"), "\(size.name): the Initiator column names the worker frame: \(initiatorCell)")
      try await ui.click("#inspector-tab-initiator")
      try await ui.waitUntil("(document.querySelector('#request-inspector')?.innerText ?? '').includes('MessagePort.postMessage')", "the worker stack did not resolve")
      let panel = try await ui.value("document.querySelector('#request-inspector').innerText") as? String ?? ""
      for phrase in ["Started in a dedicated worker.", "work @ worker.js:2:", "Promise.then", "start @ worker.js:5:",
                     "MessagePort.postMessage · on the document main thread in process \(expected.workerStackPostingProcess)",
                     "post @ page.js:2:", "scheduled while no script ran",
                     "Async callers not shown: ServiceWorker.postMessage and Client.postMessage"] {
        XCTAssertTrue(panel.contains(phrase), "\(size.name): Initiator shows \(phrase): \(panel)")
      }
      XCTAssertFalse(panel.contains("Earlier async callers were not recorded"), "\(size.name): a no-script end is not a cut chain")
      try await assertInert(ui, "\(size.name) worker initiator stack")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) worker initiator stack")
      try await ui.screenshot("traffic-initiator-worker-\(size.name)")
    }
  }

  // "Missing final blocks" in protocol/native-network-v3.md: a content-session
  // request the HTTP cache answered has only provisional headers. The Headers
  // and Cookies tabs say why, and the Traffic footer counts it with the
  // header block an older browser's header budget refused.
  @MainActor
  func test35MissingFinalHeaders() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      // The header and cookie gaps are one footer item: the footer is as
      // tall as without it and nothing in it is cut off, and its breakdown
      // opens with Space and closes with Escape.
      try await ui.waitUntil("document.querySelector('#request-header-gaps')?.hidden === false",
        "\(size.name): the footer did not count its missing header sets")
      let footer = try await ui.json("""
        (() => { const bar = document.querySelector('#screen-traffic .request-window');
          const pane = bar.closest('.request-pane');
          const gaps = document.querySelector('#request-header-gaps');
          const height = bar.getBoundingClientRect().height;
          gaps.hidden = true;
          const without = bar.getBoundingClientRect().height;
          gaps.hidden = false;
          const box = bar.getBoundingClientRect(), view = pane.getBoundingClientRect();
          return {label: gaps.textContent, status: document.querySelector('#request-window-status').textContent,
            grows: height - without, cut: box.bottom > view.bottom + 1 || box.top < view.top - 1}; })()
        """)
      XCTAssertEqual(footer["label"] as? String, "3 header sets missing", "\(size.name): \(footer)")
      XCTAssertEqual((footer["grows"] as? NSNumber)?.doubleValue ?? -1, 0,
        "\(size.name): the gaps item adds no footer line: \(footer)")
      XCTAssertEqual(footer["cut"] as? Bool, false, "\(size.name): the footer is not cut off: \(footer)")
      XCTAssertFalse((footer["status"] as? String ?? "").contains("not kept:"),
        "\(size.name): the reasons are in the breakdown, not the status: \(footer)")
      try await assertLayout(ui, "#screen-traffic .request-window", "\(size.name) missing header sets item")
      _ = try await ui.value("document.querySelector('#request-header-gaps').focus()")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('#request-header-gaps-detail')?.hidden === false",
        "\(size.name): Space did not open the missing header sets")
      let breakdown = try await ui.json("""
        ({expanded: document.querySelector('#request-header-gaps').getAttribute('aria-expanded'),
          items: [...document.querySelectorAll('#request-header-gaps-detail li')].map(item => item.textContent)})
        """)
      XCTAssertEqual(breakdown["expanded"] as? String, "true", "\(size.name): \(breakdown)")
      XCTAssertEqual(breakdown["items"] as? [String] ?? [],
        ["1 header set not kept: past the limit of an older browser",
          "2 requests without the headers that were sent: 1 failed first, 1 answered by the HTTP cache"],
        "\(size.name): the breakdown names each gap and why: \(breakdown)")
      try await ui.screenshot("traffic-header-gaps-\(size.name)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("""
        document.querySelector('#request-header-gaps-detail')?.hidden === true &&
          document.activeElement === document.querySelector('#request-header-gaps')
        """, "\(size.name): Escape did not close the missing header sets and return focus")
      try await ui.click("#screen-traffic .request-row", containing: expected.cachedHeadersHost)
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.click("#inspector-tab-headers")
      try await ui.waitUntil(
        "(document.querySelector('#headers-inspector')?.innerText ?? '').includes('Provisional headers are shown')",
        "\(size.name): the provisional notice did not render")
      let headers = try await ui.value("document.querySelector('#headers-inspector').innerText") as? String ?? ""
      XCTAssertTrue(headers.contains("The HTTP cache answered it without sending a request"),
        "\(size.name): the Headers tab says why the sent headers are missing: \(headers)")
      XCTAssertTrue(headers.contains("after 64 MiB of header blocks were retained, a limit of the browser that recorded this session"),
        "\(size.name): the refused block reads as not retained: \(headers)")
      try await assertInert(ui, "\(size.name) missing final headers")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) missing final headers")
      try await ui.screenshot("traffic-missing-final-headers-\(size.name)")
      try await ui.click("#inspector-tab-cookies")
      try await ui.waitUntil("document.querySelector('#cookies-inspector .traffic-cookie-missing') !== null",
        "\(size.name): the Cookies tab did not list the hop without a list")
      let cookies = try await ui.json("""
        ({text: document.querySelector('#cookies-inspector').innerText,
          reasons: [...document.querySelectorAll('#cookies-inspector .traffic-cookie-missing')].map(node => node.dataset.reason)})
        """)
      XCTAssertEqual(cookies["reasons"] as? [String] ?? [], ["from_cache"], "\(size.name): \(cookies)")
      let cookieText = cookies["text"] as? String ?? ""
      XCTAssertTrue(cookieText.contains("reported no cookie list for this hop") && cookieText.contains("The HTTP cache answered it"),
        "\(size.name): the Cookies tab says why: \(cookieText)")
      XCTAssertFalse(cookieText.contains("No cookie list was retained"), "\(size.name): the reason replaces the bare absence")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) missing final cookies")
      try await ui.screenshot("traffic-missing-final-cookies-\(size.name)")
      try await ui.click("#inspector-tab-general")
    }
  }
}
