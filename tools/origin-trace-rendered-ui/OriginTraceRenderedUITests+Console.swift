import XCTest

extension OriginTraceRenderedUITests {
  // The Console transcript keeps every entry and draws only the rows near the
  // viewport. This test's page fetch stands in for a live capture document
  // that logs twelve thousand messages of mixed heights and then one of 1 MiB,
  // so WebKit itself lays out the window: the drawn rows stay few and always
  // cover the viewport, the scroll offset, PageDown, Home, End and Command-Up
  // and -Down reach every part of the transcript, Home lands on the start and
  // stays there even when pressed while PageDown still moves, the large
  // message is drawn whole and inside its wrap width, and search finds a row
  // that is not in the document.
  @MainActor
  func test45ConsoleTranscriptKeepsEveryEntry() async throws {
    // The rows in the document, the largest gap between visible rows, and the
    // message numbers drawn, in order. Gaps and the end are whole pixels, since
    // rows lay out at fractions of one.
    let window = """
      (() => {
        const scroll = document.querySelector('#native-console-scroll'), view = scroll.getBoundingClientRect();
        const top = view.top + scroll.clientTop, bottom = top + scroll.clientHeight;
        const rows = [...document.querySelector('#native-console-output').children], boxes = rows.map(row => row.getBoundingClientRect());
        const number = row => Number(/^rendered message (\\d+)/.exec(row.querySelector('pre')?.textContent ?? '')?.[1] ?? -1);
        let edge = top, gap = 0;
        for (const box of boxes.filter(box => box.bottom > top + 0.5 && box.top < bottom - 0.5)) { gap = Math.max(gap, box.top - edge); edge = Math.max(edge, box.bottom); }
        gap = Math.max(gap, bottom - edge);
        const numbers = rows.map(number).filter(value => value >= 0), visible = rows.findIndex((row, index) => boxes[index].bottom > top + 0.5);
        const large = rows.findIndex(row => row.querySelector('pre')?.textContent.length === 1 << 20);
        return {drawn: rows.length, gap: Math.floor(gap), numbers: numbers.length, first: numbers[0] ?? -1, last: numbers.at(-1) ?? -1,
          contiguous: numbers.every((value, index) => !index || value === numbers[index - 1] + 1),
          visible: visible < 0 ? -2 : number(rows[visible]), firstDrawn: rows[0]?.textContent.slice(0, 40) ?? '',
          large: large >= 0, largeHeight: large < 0 ? 0 : Math.round(boxes[large].height), largeEnd: large < 0 ? 0 : Math.floor(Math.abs(boxes[large].bottom - bottom)),
          offset: Math.round(scroll.scrollTop), end: Math.round(scroll.scrollHeight - scroll.clientHeight),
          count: document.querySelector('#native-console-output-count').textContent};
      })()
      """
    let frames = "new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))"
    // Records each scroll, scrollend, key and layout write on the transcript,
    // and each frame whose geometry changed, so a failed wait shows how the
    // transcript got where it is. Scrolls are seen before the transcript's
    // own listener can answer them. A step is a scroll the layout did not write;
    // the app's WebKit fires scrollend after each one, so scrollend does not
    // say a scroll is over. keys() says, for each key, how many steps came
    // since the key before it, whether the transcript handled it, and how many
    // writes followed it. paging() describes the last PageDown as WebKit's
    // smooth scroll, which moves 1000 px a second for at most 200 ms by the
    // clock: its steps, how far they went and so how long it ran, the frames
    // that began 10 ms or more into it and before its end, the layout's
    // writes while it ran, and when the next key went down and how far the
    // scroll had gone by then, with the keys, steps, writes and frame times
    // it is read from. A write that stops it part way also ends its steps
    // early, so writes count until the frame after its last step where that
    // is later; the layout settles a scroll no sooner than two frames after
    // the one with its last step. relay() posts rebTranscriptStep on the
    // first step after the next PageDown. still(ms) resolves once the
    // transcript has not scrolled for that long.
    let recorder = """
      (() => {
        const scroll = document.querySelector('#native-console-scroll'), output = document.querySelector('#native-console-output');
        const offset = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollTop'), log = [], keys = [], marks = [], stamps = [];
        const geometry = () => `top ${offset.get.call(scroll)} height ${scroll.scrollHeight} padding ${output.style.paddingTop} ${output.style.paddingBottom}`;
        let moved = performance.now(), last = '', repeats = 0, steps = 0, written = null, relay = false;
        const note = text => { log.push(`${performance.now().toFixed(1)} ${text}`); if (log.length > 500) log.splice(0, 100); last = ''; };
        const mark = (kind, value) => { marks.push([performance.now(), kind, value]); if (marks.length > 500) marks.splice(0, 100); };
        Object.defineProperty(scroll, 'scrollTop', {configurable: true, get() { return offset.get.call(this); },
          set(value) {
            note(`write ${value} over ${geometry()}`); offset.set.call(this, value); written = offset.get.call(this); mark('w', written);
            if (keys.length) ++keys[keys.length - 1].writes;
          }});
        document.addEventListener('scroll', event => {
          if (event.target !== scroll) return;
          moved = performance.now(); note(`scroll ${geometry()}`);
          if (offset.get.call(scroll) === written) { written = null; return; }
          ++steps; mark('s', offset.get.call(scroll));
          if (relay && keys.at(-1)?.key === 'PageDown') { relay = false; note('relay'); window.webkit.messageHandlers.rebTranscriptStep.postMessage(true); }
        }, true);
        document.addEventListener('scrollend', event => { if (event.target === scroll) note(`scrollend ${geometry()}`); }, true);
        document.addEventListener('keydown', event => {
          keys.push({key: event.key, steps, handled: false, writes: 0}); steps = 0;
          mark('k', {key: event.key, top: offset.get.call(scroll)});
          note(`keydown ${event.key}${event.metaKey ? ' with Command' : ''}`);
        }, true);
        document.addEventListener('keydown', event => { if (keys.length) keys[keys.length - 1].handled = event.defaultPrevented; });
        document.addEventListener('keyup', event => note(`keyup ${event.key}`), true);
        (function frame(time) {
          if (time) { stamps.push(time); if (stamps.length > 500) stamps.splice(0, 100); }
          const now = geometry();
          if (now !== last) { note(`frame ${now}`); last = now; repeats = 1; }
          else log[log.length - 1] = log[log.length - 1].replace(/ x\\d+$/, '') + ` x${++repeats}`;
          requestAnimationFrame(frame);
        })();
        window.__rebTranscript = {
          log: () => log.slice(-200).join('\\n'),
          keys: () => keys.slice(-8),
          paging: () => {
            const index = marks.findLastIndex(([, kind, value]) => kind === 'k' && value.key === 'PageDown');
            if (index < 0) return {};
            const [at, , {top: start}] = marks[index], next = marks.findIndex(([, kind], position) => position > index && kind === 'k');
            const during = marks.slice(index + 1, next < 0 ? marks.length : next), moves = during.filter(([, kind]) => kind === 's');
            const distance = (moves.at(-1)?.[2] ?? start) - start, duration = Math.min(200, distance);
            const last = moves.at(-1)?.[0] ?? at, until = Math.max(at + duration, stamps.find(time => time > last) ?? Infinity);
            const shown = ([time, kind, value]) => `${Math.round(time - at)}${kind}${kind === 'k' ? `${value.key}@${value.top}` : value}`;
            return {steps: moves.length, distance, duration, inside: stamps.filter(time => time >= at + 10 && time <= at + duration).length,
              writes: during.filter(([time, kind]) => kind === 'w' && time <= until).length,
              next: next < 0 ? null : {key: marks[next][2].key, after: Math.round(marks[next][0] - at), moved: marks[next][2].top - start},
              timeline: `${marks.slice(index, next < 0 ? marks.length : next + 1).map(shown).join(' ')}; frames ${stamps.filter(time => time > at - 50 && time < at + 400).map(time => Math.round(time - at)).join(' ')}`};
          },
          relay: () => { relay = true; return true; },
          still: ms => new Promise(done => (function frame(now) { if (now - moved >= ms) done(true); else requestAnimationFrame(frame); })(performance.now())),
        };
        return true;
      })()
      """
    // Where the lines of the 1 MiB message end, against its wrap width. The
    // message is one character repeated in a monospace font, so every line
    // but the last holds as many as fit, and the last holds the rest. Line
    // boxes alone miss the fault, since WebKit reports them from the same
    // drifting widths, so the line count and the last line's width are
    // checked too. WebKit counts content within 1/64 px of the width as fitting.
    let wrap = """
      (() => {
        const pre = [...document.querySelectorAll('#native-console-output pre')].find(node => node.textContent.length === 1 << 20);
        if (!pre) return {found: false};
        const style = getComputedStyle(pre), box = pre.getBoundingClientRect(), side = name => parseFloat(style[name]), round = value => Math.round(value * 10) / 10;
        const start = box.left + side('borderLeftWidth') + side('paddingLeft'), edge = box.right - side('borderRightWidth') - side('paddingRight');
        const height = box.height - side('borderTopWidth') - side('paddingTop') - side('paddingBottom') - side('borderBottomWidth');
        const sample = document.createElement('span');
        sample.style.cssText = 'position: absolute; visibility: hidden; white-space: pre';
        for (const name of ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontStretch', 'letterSpacing']) sample.style[name] = style[name];
        sample.textContent = pre.textContent.slice(0, 1000); document.body.append(sample);
        const advance = sample.getBoundingClientRect().width / 1000; sample.remove();
        const length = pre.textContent.length, fits = Math.floor((edge - start + 1 / 64) / advance), lines = Math.round(height / side('lineHeight'));
        const expected = Math.ceil(length / fits), remainder = length - (expected - 1) * fits;
        const range = document.createRange(); range.selectNodeContents(pre);
        const boxes = [...range.getClientRects()].filter(rect => rect.width > 0), top = boxes[boxes.length - 1].top;
        const last = boxes.filter(rect => Math.abs(rect.top - top) < 1), lastLeft = Math.min(...last.map(rect => rect.left)), lastRight = Math.max(...last.map(rect => rect.right));
        const widest = Math.max(...boxes.map(rect => rect.right));
        return {found: true, runs: pre.querySelectorAll('wbr').length + 1, start: round(start), edge: round(edge), advance, fits, lines, expected,
          lastLeft: round(lastLeft), lastRight: round(lastRight), lastWidth: round(lastRight - lastLeft), remainderWidth: round(remainder * advance), widest: round(widest),
          inside: lines === expected && Math.abs(lastLeft - start) <= 0.5 && Math.abs(lastRight - lastLeft - remainder * advance) <= 0.5 && lastRight <= edge + 0.5 && widest <= edge + 0.5};
      })()
      """
    // A wait that says where the transcript was, and how it got there, if it times out.
    func wait(_ ui: Harness, _ condition: String, timeout: TimeInterval = 15, _ message: String) async throws {
      do { try await ui.waitUntil(condition, timeout: timeout, message) }
      catch {
        let state = (try? await ui.json(window)) ?? [:]
        let events = (try? await ui.value("window.__rebTranscript?.log() ?? ''")) as? String ?? ""
        let keys = (try? await ui.value("JSON.stringify(window.__rebTranscript?.keys() ?? [])")) as? String ?? ""
        throw HarnessError("\(error) \(state)\nkeys \(keys)\n\(events)")
      }
    }
    for size in windowSizes {
      let ui = try await prepare(size)
      _ = try await ui.script(
        """
        const original = window.fetch.bind(window);
        const reply = value => new Response(JSON.stringify(value), {status: 200, headers: {'Content-Type': 'application/json'}});
        const total = 12000, page = 1000;
        let session = null, sent = 0, large = false;
        const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
        const listing = () => ({...state(), document_source: 'live_capture', live_available: true, binding_id: '5', truncated: false,
          selected_target_id: session ? '31' : null, document_start_supported: false, message: 'live capture',
          targets: [{id: '31', origin: 'https://authorized.test', label: 'top #31', url: 'https://authorized.test/', main_frame: true}]});
        window.fetch = async (input, init) => {
          const path = typeof input === 'string' ? input : input.url;
          if (path === '/api/native-console') return reply(listing());
          if (path.startsWith('/api/native-console/document-start')) return reply({contract_version: 4, available: true,
            state: session ? 'ready' : 'idle', session_id: session, document_start: {status: 'unavailable', permitted: false, scripts: [],
              message: 'This live capture does not permit document-start scripts'},
            limits: {record_bytes: 4294967295, page_bytes: 8388608, retained_bytes: 67108864}});
          if (path !== '/api/native-console/actions') return original(input, init);
          const action = JSON.parse(init.body);
          if (action.action === 'connect_live') { session = '77'; return reply(listing()); }
          if (action.action === 'stop') { session = null; return reply(state()); }
          if (action.command?.operation !== 'poll') return reply({...state(), request_id: '1', runtime: {status: 'ok', text: 'Complete'}});
          // A page of a thousand messages at a time, every 97th two lines
          // tall, then the 1 MiB message alone, as the bridge pages a backlog.
          const messages = [], time = Date.now();
          if (sent < total) for (const end = sent + page; sent < end; ++sent) messages.push({level: sent % 7 ? 'info' : 'warning',
            text: sent % 97 ? `rendered message ${sent}` : `rendered message ${sent}\\nsecond line`, time});
          else if (!large) { large = true; messages.push({level: 'info', text: 'x'.repeat(1 << 20), time}); }
          return reply({...state(), request_id: '1', runtime: {status: 'ok', messages, dropped: 0, more: sent < total || !large}});
        };
        return true;
        """)
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("!document.querySelector('#native-console-mode').disabled", "\(size.name): the Console did not finish its availability check")
      _ = try await ui.value(
        """
        (() => { const mode = document.querySelector('#native-console-mode'); mode.value = 'live_capture'; mode.dispatchEvent(new Event('change')); return true; })()
        """)
      try await ui.waitUntil("document.querySelectorAll('#native-console-target option[value=\"31\"]').length === 1",
        "\(size.name): the live capture document was not listed")
      _ = try await ui.value(
        """
        (() => { const target = document.querySelector('#native-console-target'); target.value = '31'; target.dispatchEvent(new Event('change'));
          const consent = document.querySelector('#native-console-live-consent'); consent.checked = true; consent.dispatchEvent(new Event('change'));
          document.querySelector('#native-console-start').click(); return true; })()
        """)
      try await wait(ui, "(() => { const state = \(window); return state.large && state.largeEnd === 0; })()", timeout: 60,
        "\(size.name): the transcript did not follow to the end of twelve thousand messages and the 1 MiB one")
      _ = try await ui.value(frames)

      // At the end the 1 MiB message is drawn whole, below the last small rows.
      let end = try await ui.json(window)
      let entries = Int((end["count"] as? String ?? "").replacingOccurrences(of: ",", with: "").split(separator: " ").first ?? "") ?? 0
      XCTAssertGreaterThan(entries, 12000, "\(size.name): every message is an entry: \(end)")
      XCTAssertEqual(end["large"] as? Bool, true, "\(size.name): the 1 MiB message is drawn whole: \(end)")
      XCTAssertGreaterThan(end["largeHeight"] as? Int ?? 0, 100_000, "\(size.name): the 1 MiB message wraps in full: \(end)")
      XCTAssertLessThan(end["drawn"] as? Int ?? .max, 250, "\(size.name): only rows near the viewport are drawn: \(end)")
      XCTAssertEqual(end["offset"] as? Int, end["end"] as? Int, "\(size.name): the transcript follows its end: \(end)")
      XCTAssertEqual(end["gap"] as? Double, 0, "\(size.name): drawn rows cover the viewport at the end: \(end)")
      let wrapped = try await ui.json(wrap)
      XCTAssertEqual(wrapped["inside"] as? Bool, true, "\(size.name): every line of the 1 MiB message stays inside its wrap width: \(wrapped)")
      try await ui.screenshot("console-transcript-end-\(size.name)")

      // A quarter of the way down is the middle of the small rows, which are
      // estimated until drawn. Each scroll step there draws only what it
      // reaches and leaves no gap.
      _ = try await ui.value("(() => { const scroll = document.querySelector('#native-console-scroll'); scroll.scrollTop = scroll.scrollHeight / 4; return true; })()")
      _ = try await ui.value(frames)
      let middle = try await ui.json(window)
      let visible = middle["visible"] as? Int ?? -1
      XCTAssertTrue((1000...11000).contains(visible), "\(size.name): a quarter of the way down reaches the middle rows: \(middle)")
      let steps = try await ui.json(
        """
        (async () => {
          const scroll = document.querySelector('#native-console-scroll');
          let gap = 0, drawn = 0, contiguous = true, moved = 0;
          const start = (\(window)).visible;
          for (let step = 0; step < 40; ++step) {
            scroll.scrollTop += step < 20 ? 137 : -211;
            await \(frames);
            const state = \(window);
            gap = Math.max(gap, state.gap); drawn = Math.max(drawn, state.drawn); contiguous &&= state.contiguous; moved = state.visible - start;
          }
          return {gap, drawn, contiguous, moved};
        })()
        """)
      XCTAssertEqual(steps["gap"] as? Double, 0, "\(size.name): every scroll step leaves the viewport covered: \(steps)")
      XCTAssertLessThan(steps["drawn"] as? Int ?? .max, 250, "\(size.name): scrolling draws only rows near the viewport: \(steps)")
      XCTAssertEqual(steps["contiguous"] as? Bool, true, "\(size.name): the drawn rows are consecutive messages: \(steps)")
      XCTAssertLessThan(steps["moved"] as? Int ?? 0, 0, "\(size.name): scrolling up moved back past where it started: \(steps)")
      try await assertLayout(ui, "#native-console-panel", "\(size.name) Console transcript middle")
      try await ui.screenshot("console-transcript-middle-\(size.name)")

      // The keyboard scrolls the focused transcript. PageDown is WebKit's own
      // smooth scroll, which a frame shows where the clock says, so each frame
      // drawn while it runs is a step and a frame longer than the whole scroll
      // sees it only arrive. A lone one takes a step in each of at least three
      // frames, or in each frame that began while it ran where fewer did, and
      // the layout never writes the offset while it runs, since a write stops
      // it part way.
      _ = try await ui.value(recorder)
      _ = try await ui.value("(() => { document.querySelector('#native-console-scroll').focus({focusVisible: true}); return true; })()")
      let before = try await ui.json(window)
      try await ui.key(121, "\u{F72D}", modifiers: [.function])
      try await wait(ui, "(\(window)).visible > \(before["visible"] as? Int ?? 0)", "\(size.name): PageDown did not scroll the transcript")
      _ = try await ui.value("window.__rebTranscript.still(300)")
      let paged = try await ui.json(window)
      let lone = try await ui.json("window.__rebTranscript.paging()")
      let pressed = try await ui.json("window.__rebTranscript.keys().at(-1)")
      print("RENDERED_UI_PAGEDOWN \(size.name) lone \(lone)")
      XCTAssertEqual(paged["gap"] as? Double, 0, "\(size.name): PageDown leaves the viewport covered: \(paged)")
      XCTAssertEqual(pressed["handled"] as? Bool, false, "\(size.name): PageDown is WebKit's own scroll: \(pressed)")
      XCTAssertEqual(lone["writes"] as? Int, 0, "\(size.name): the layout wrote the offset while PageDown moved: \(lone)")
      let inside = lone["inside"] as? Int ?? 0
      XCTAssertGreaterThanOrEqual(lone["steps"] as? Int ?? 0, min(3, max(1, inside)),
        "\(size.name): a lone PageDown takes a step in each frame drawn while it moves, at least three where \(inside) were: \(lone)")

      // Home pressed while a second PageDown still moves lands on the start,
      // in one write by the transcript, and stays there. The page reports
      // PageDown's first step and the test presses Home from that report, with
      // no script call between them. A try counts when Home went down after
      // that step and before PageDown had gone as far as a lone one; one that
      // did not is made again, up to five times. None counting fails, unless
      // every Home went down after a lone PageDown's time was over, as on a
      // runner whose frames are longer than the whole scroll.
      let relay = PageSignal { [weak ui] in try? ui?.press(115, "\u{F729}", modifiers: [.function]) }
      let pages = ui.webView.configuration.userContentController
      pages.add(relay, contentWorld: .page, name: "rebTranscriptStep")
      defer { pages.removeScriptMessageHandler(forName: "rebTranscriptStep", contentWorld: .page) }
      let distance = lone["distance"] as? Int ?? 0, duration = lone["duration"] as? Int ?? 0
      var home: [String: Any] = [:], overlapped = false, late = true, tries: [String] = []
      for attempt in 0..<5 {
        _ = try await ui.value("window.__rebTranscript.relay()")
        try await ui.key(121, "\u{F72D}", modifiers: [.function], settling: false)
        try await wait(ui, "window.__rebTranscript.keys().at(-1)?.key === 'Home'", "\(size.name): Home was not pressed on PageDown's first step")
        try await wait(ui, "(\(window)).offset === 0", "\(size.name): Home pressed while PageDown moved did not reach the start of the transcript")
        home = try await ui.json("window.__rebTranscript.keys().at(-1)")
        let paging = try await ui.json("window.__rebTranscript.paging()"), next = paging["next"] as? [String: Any] ?? [:]
        tries.append("\(home) \(paging)")
        overlapped = (home["steps"] as? Int ?? 0) >= 1 && (next["moved"] as? Int ?? .max) < distance
        late = late && (next["after"] as? Int ?? 0) >= duration
        if overlapped || attempt == 4 { break }
        _ = try await ui.value("(() => { document.querySelector('#native-console-scroll').scrollTop = \(paged["offset"] as? Int ?? 0); return true; })()")
        _ = try await ui.value("window.__rebTranscript.still(300)")
      }
      if !overlapped && late {
        print("RENDERED_UI_PAGEDOWN \(size.name) no Home went down while PageDown moved; each came after its \(duration) ms: \(tries)")
      } else if !overlapped {
        XCTFail("\(size.name): in none of 5 tries did Home go down while PageDown still moved (after its first step and short of \(distance) px): \(tries)")
      }
      XCTAssertEqual(home["handled"] as? Bool, true, "\(size.name): the transcript went to its start itself: \(home)")
      _ = try await ui.value("window.__rebTranscript.still(300)")
      let start = try await ui.json(window)
      XCTAssertEqual(start["offset"] as? Int, 0, "\(size.name): Home stays at the start once PageDown's steps were due: \(start)")
      XCTAssertEqual(start["first"] as? Int, 0, "\(size.name): the first message is drawn at the start: \(start)")
      XCTAssertEqual(start["firstDrawn"] as? String, "Context selected: top #31 · https://auth", "\(size.name): the first entry is kept: \(start)")
      XCTAssertEqual(start["gap"] as? Double, 0, "\(size.name): drawn rows cover the viewport at the start: \(start)")
      try await ui.screenshot("console-transcript-start-\(size.name)")

      // End, Command-Up and Command-Down reach their edges the same way.
      let atEnd = "(() => { const state = \(window); return state.large && state.largeEnd === 0; })()"
      try await ui.key(119, "\u{F72B}", modifiers: [.function])
      try await wait(ui, atEnd, "\(size.name): End did not return to the 1 MiB message")
      try await ui.key(126, "\u{F700}", modifiers: [.command, .function, .numericPad])
      try await wait(ui, "(\(window)).offset === 0", "\(size.name): Command-Up did not reach the start of the transcript")
      try await ui.key(125, "\u{F701}", modifiers: [.command, .function, .numericPad])
      try await wait(ui, atEnd, "\(size.name): Command-Down did not return to the 1 MiB message")
      let edges = try await ui.value("window.__rebTranscript.keys().slice(-3).map(key => `${key.key} ${key.handled}`).join(', ')") as? String ?? ""
      let keys = try await ui.value("JSON.stringify(window.__rebTranscript.keys())") as? String ?? ""
      XCTAssertEqual(edges, "End true, ArrowUp true, ArrowDown true", "\(size.name): the transcript went to each edge itself: \(keys)")

      // Search runs over every entry, drawn or not, and Escape restores them.
      try await ui.click("#native-console-search")
      _ = try await ui.value(
        """
        (() => { const filter = document.querySelector('#native-console-filter'); filter.value = 'rendered message 4242'; filter.dispatchEvent(new Event('input')); return true; })()
        """)
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === `1 / ${(\(entries)).toLocaleString('en-US')} entries`",
        "\(size.name): search did not find the one undrawn match")
      _ = try await ui.value(frames)
      let found = try await ui.json(window)
      XCTAssertEqual(found["numbers"] as? Int, 1, "\(size.name): search draws only its match: \(found)")
      XCTAssertEqual(found["first"] as? Int, 4242, "\(size.name): search drew the matching message: \(found)")
      try await assertLayout(ui, "#native-console-panel", "\(size.name) Console transcript search")
      try await ui.screenshot("console-transcript-search-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === `${(\(entries)).toLocaleString('en-US')} entries`",
        "\(size.name): closing search did not restore every entry")
    }
  }
}
