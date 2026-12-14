import AppKit
import WebKit
import XCTest

// Hosted inside the packaged Origin Trace app (TEST_HOST), so every check runs
// against the production window and WKWebView. Pointer and keyboard input are
// native AppKit events; JavaScript inspects layout and DOM state and scrolls
// specific targets into view.
@MainActor
final class Harness {
  let window: NSWindow
  let webView: WKWebView
  let output: URL
  let probes: String

  init() throws {
    let environment = ProcessInfo.processInfo.environment
    guard let window = NSApp.windows.first(where: { $0.contentView is WKWebView }),
      let webView = window.contentView as? WKWebView
    else { throw HarnessError("The packaged app did not create its WKWebView window") }
    // Said here, rather than as a wait that times out on every script.
    guard webView.responds(to: Harness.evaluateWithoutGesture) else {
      throw HarnessError("This WebKit has no \(NSStringFromSelector(Harness.evaluateWithoutGesture)), so harness scripts would run as user gestures")
    }
    self.window = window
    self.webView = webView
    output = URL(fileURLWithPath: try Harness.required(environment, "REB_RENDERED_UI_OUTPUT"), isDirectory: true)
    probes = try String(contentsOfFile: try Harness.required(environment, "REB_RENDERED_UI_PROBES"), encoding: .utf8)
  }

  nonisolated static func required(_ environment: [String: String], _ key: String) throws -> String {
    guard let value = environment[key], !value.isEmpty else { throw HarnessError("Missing \(key)") }
    return value
  }

  // xcodebuild starts the host in the background. Keyboard focus and pointer
  // delivery require the real active key window, so ask Launch Services to
  // reopen and activate this same instance, as a user switching to it would.
  // macOS can drop a request: the first tests after xcodebuild started the
  // host have failed to become active within ten seconds of one. A request is
  // sent again every two seconds until the app is active, and a line says
  // when that was needed.
  func activate() async throws {
    let started = Date()
    let deadline = started.addingTimeInterval(45)
    var asked = Date.distantPast
    var requests = 0
    var first = true
    while true {
      if !NSApp.isActive, Date().timeIntervalSince(asked) >= 2 {
        asked = Date()
        requests += 1
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        configuration.addsToRecentItems = false
        configuration.createsNewApplicationInstance = false
        _ = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: configuration)
        NSApp.activate(ignoringOtherApps: true)
      }
      if first || !window.isKeyWindow {
        first = false
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(webView)
      }
      if NSApp.isActive && window.isKeyWindow { break }
      guard Date() < deadline else {
        // Another app that keeps taking the foreground, such as a second
        // rendered run on this Mac, is named so the failure is not read as
        // the product's.
        let front = NSWorkspace.shared.frontmostApplication
        let holder = front.map { "\($0.localizedName ?? "?") PID \($0.processIdentifier) at \($0.bundleURL?.path ?? "?")" } ?? "none"
        throw HarnessError("Origin Trace did not become the active key window after \(requests) requests (active=\(NSApp.isActive), key=\(window.isKeyWindow), frontmost: \(holder))")
      }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
    if requests > 1 {
      print(String(format: "RENDERED_UI_ACTIVATION %d requests, %.1f s", requests, Date().timeIntervalSince(started)))
    }
    // AppKit activation precedes WebKit's asynchronous focus notification.
    // Sending input in that gap can lose a click or suppress :focus-visible.
    try await waitUntil("document.hasFocus()", timeout: 10, "WebKit did not receive native window focus")
  }

  // Opens this same running app again through Launch Services, as a Dock
  // click or a second open does, which delivers the application reopen event.
  func reopen() async throws {
    let configuration = NSWorkspace.OpenConfiguration()
    configuration.activates = true
    configuration.addsToRecentItems = false
    configuration.createsNewApplicationInstance = false
    _ = try await NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: configuration)
    try await settle()
  }

  // The app starts loading --ui-url before the injected bundle runs.
  func waitForInitialLoad() async throws {
    let deadline = Date().addingTimeInterval(30)
    while webView.isLoading || webView.url?.scheme != "http" {
      guard Date() < deadline else {
        throw HarnessError("The packaged app did not load its loopback UI (at \(webView.url?.absoluteString ?? "no page"), loading=\(webView.isLoading))")
      }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
  }

  func resize(width: CGFloat, height: CGFloat) async throws {
    // Reproduce a smaller display without changing the machine's resolution.
    let maximumHeight = ProcessInfo.processInfo.environment["REB_RENDERED_UI_MAX_HEIGHT"].flatMap(Double.init)
    let requestedHeight = min(height, CGFloat(maximumHeight ?? Double(height)))
    var frame = window.frame
    let content = window.contentRect(forFrameRect: frame)
    frame.size = window.frameRect(forContentRect: NSRect(x: 0, y: 0, width: width, height: requestedHeight)).size
    frame.origin.y += content.height - requestedHeight
    window.setFrame(frame, display: true)
    try await settle()
    let size = try await json("({width: innerWidth, height: innerHeight})")
    print("RENDERED_UI_VIEWPORT requested \(width)x\(height), height limit \(requestedHeight), actual \(size)")
    guard (size["width"] as? Double).map({ abs($0 - Double(width)) < 1 }) == true else {
      throw HarnessError("Viewport did not follow the native window: \(size)")
    }
  }

  // WebKit runs JavaScript an app evaluates as a user gesture and, since
  // 265168@main, consumes the page's transient activation when that gesture
  // ends. It ends late when the script leaves a timer or a fetch behind, which
  // WebKit forwards it to: settle() leaves a 500 ms timer. Ending between a
  // native press and its click, it takes the click's activation, and WebKit
  // refuses what the click does, such as a clipboard write. Harness scripts
  // run without a user gesture instead, so only native input activates the
  // page, as for a researcher. The WebKit call that can (SPI since macOS 15)
  // evaluates a classic script. macOS 26 has no such call for an async
  // function, so script() starts one and reads its result with later
  // evaluations.
  private typealias ScriptReply = @convention(block) (AnyObject?, NSError?) -> Void
  private typealias EvaluateWithoutGesture = @convention(c)
    (WKWebView, Selector, NSString, NSURL?, WKFrameInfo?, WKContentWorld, Bool, @escaping ScriptReply) -> Void
  private static let evaluateWithoutGesture =
    NSSelectorFromString("_evaluateJavaScript:withSourceURL:inFrame:inContentWorld:withUserGesture:completionHandler:")

  // Evaluates `source` as a classic script in the page.
  func evaluate(_ source: String) async throws -> Any? {
    let selector = Harness.evaluateWithoutGesture
    let run = unsafeBitCast(webView.method(for: selector), to: EvaluateWithoutGesture.self)
    return try await withCheckedThrowingContinuation { continuation in
      run(webView, selector, source as NSString, nil, nil, .page, false) { value, error in
        if let error { continuation.resume(throwing: error) } else { continuation.resume(returning: value) }
      }
    }
  }

  // Runs `body` as an async function in the page. Its settled result waits in
  // a page map for the next read, every 4 ms. A document that replaced the
  // one it ran in has no entry, which ends the call.
  func script(_ body: String) async throws -> Any? {
    let id = UUID().uuidString
    _ = try await evaluate("""
      (window.__rebHarnessScripts ??= new Map()).set('\(id)', [0, null]);
      (async () => {
      \(body)
      })().then(value => __rebHarnessScripts.set('\(id)', [1, value === undefined ? null : value]),
        error => __rebHarnessScripts.set('\(id)', [2, `${error}\\n${error?.stack ?? ''}`]));
      true
      """)
    let read = "(() => { const entry = window.__rebHarnessScripts?.get('\(id)') ?? [3, null]; " +
      "if (entry[0] !== 0) window.__rebHarnessScripts?.delete('\(id)'); return entry; })()"
    while true {
      let entry = try await evaluate(read) as? [Any] ?? []
      switch entry.first as? Int {
      case 0: try await Task.sleep(for: .milliseconds(4))
      case 1: return entry[1] is NSNull ? nil : entry[1]
      case 2: throw HarnessError("A harness script threw \(entry[1])")
      default: throw HarnessError("The document changed before a harness script finished")
      }
    }
  }

  // Waits for two animation frames so layout and paint reflect the last event.
  func settle() async throws {
    _ = try await script(
      """
      await new Promise(done => {
        requestAnimationFrame(() => requestAnimationFrame(done));
        setTimeout(done, 500);
      });
      return true;
      """)
  }

  func injectProbes() async throws {
    _ = try await evaluate(probes)
  }

  func json(_ expression: String) async throws -> [String: Any] {
    try await injectProbes()
    let raw = try await script(
      "return JSON.stringify(await (async () => (\(expression)))());")
    guard let text = raw as? String, let data = text.data(using: .utf8),
      let value = try JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { throw HarnessError("Probe returned no object for \(expression)") }
    return value
  }

  func value(_ expression: String) async throws -> Any? {
    try await injectProbes()
    let raw = try await script(
      "return JSON.stringify({value: await (async () => (\(expression)))()});")
    guard let text = raw as? String, let data = text.data(using: .utf8),
      let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { throw HarnessError("Probe returned nothing for \(expression)") }
    return object["value"]
  }

  func waitUntil(_ expression: String, timeout: TimeInterval = 15, _ message: String) async throws {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
      if (try? await value(expression)) as? Bool == true { return }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
    // Say whether input was lost or the app refused it (for example a stale
    // history entry), and what an open dialog's status line says, so an
    // intermittent timeout is diagnosable from the log.
    let context = (try? await json(
      "({screens: [...document.querySelectorAll('.screen')].filter(screen => !screen.hidden).map(screen => screen.id).join(','), " +
      "focus: __rebUiProbe.describe(document.activeElement), documentFocused: document.hasFocus(), notice: document.querySelector('#investigation-notice')?.textContent ?? '', " +
      "back: document.querySelector('#investigation-back')?.innerText ?? '', forward: document.querySelector('#investigation-forward')?.innerText ?? '', " +
      "location: location.href, readyState: document.readyState, outgoing: window.__rebOutgoingDocument === true, " +
      "requests: typeof state === 'object' ? state.requests.length : -1, " +
      "dialogStatus: [...document.querySelectorAll('dialog[open] [role=status]')].map(node => node.textContent).join(' | ')})"
    )).map { "\($0)" } ?? "state unavailable"
    throw HarnessError("Timed out: \(message) [active=\(NSApp.isActive), key=\(window.isKeyWindow), \(context)]")
  }

  // The outgoing document satisfies the same readiness condition as the new
  // one, so a fixed sleep can return before navigation and deliver the next
  // click to a page being torn down. Mark the old document and wait for a
  // document without the mark.
  func reload(requireRequests: Bool = true, activating: Bool = true) async throws {
    if activating { try await activate() }
    _ = try await script("window.__rebOutgoingDocument = true; return true;")
    webView.reload()
    try await waitUntil(
      "window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object' && (\(requireRequests ? "state.requests.length > 0" : "true")) && !document.querySelector('#screen-traffic').hidden",
      timeout: 30, "the packaged UI did not load retained evidence")
    try await settle()
  }

  // Opens another loopback UI in this window, such as the large Flow
  // fixture's own backend, and waits for its document.
  func load(_ url: URL) async throws {
    _ = try await script("window.__rebOutgoingDocument = true; return true;")
    webView.load(URLRequest(url: url))
    try await waitUntil(
      "window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 120, "the UI at \(url.absoluteString) did not load")
    try await settle()
  }

  // Reveal just this target and wait for scrolling to settle. A smaller display
  // can clamp the window, so nearby headings and rows need separate reveals.
  @discardableResult
  func reveal(_ selector: String, containing text: String? = nil, block: String = "nearest") async throws -> NSPoint {
    let textArgument = text.map { "'\($0.replacingOccurrences(of: "'", with: "\\'"))'" } ?? "null"
    let probe = "__rebUiProbe.center('\(selector.replacingOccurrences(of: "'", with: "\\'"))', \(textArgument), \(String(reflecting: block))) || {}"
    // A target can render after an asynchronous response: static VM analysis
    // rows follow runtime evidence rows once a cold analysis worker finishes.
    // Wait for the target itself rather than failing on the first frame.
    try await waitUntil("(\(probe)).x !== undefined", "No visible target for \(selector) \(text ?? "")")
    // center() scrolls the target into view, which can still be moving when
    // it returns. Continue only once two measurements after settling agree, so
    // the event cannot land on the row that scrolled into the old position.
    var x = 0.0, y = 0.0, stable = false
    for _ in 0..<20 {
      let point = try await json(probe)
      guard let nextX = point["x"] as? Double, let nextY = point["y"] as? Double else {
        throw HarnessError("No visible target for \(selector) \(text ?? "")")
      }
      try await settle()
      if nextX == x && nextY == y {
        stable = true
        break
      }
      x = nextX
      y = nextY
    }
    guard stable else { throw HarnessError("Target kept moving: \(selector) \(text ?? "")") }
    return NSPoint(x: x, y: y)
  }

  // Native pointer input: AppKit routes the event through WKWebView hit testing.
  // `holding` keeps the button down that long before the release, as a
  // person's click does, while the app keeps running.
  func click(_ selector: String, containing text: String? = nil, holding: Duration = .zero) async throws {
    try await activate()
    let point = try await reveal(selector, containing: text)
    try await activate()
    // CSS pixels map 1:1 to view points; WKWebView reports a flipped view.
    let location = NSPoint(x: point.x, y: webView.isFlipped ? point.y : webView.bounds.height - point.y)
    let windowPoint = webView.convert(location, to: nil)
    for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
      if type == .leftMouseUp && holding > .zero { try await Task.sleep(for: holding) }
      guard let event = NSEvent.mouseEvent(
        with: type, location: windowPoint, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0)
      else { throw HarnessError("Could not create a mouse event") }
      window.sendEvent(event)
    }
    try await settle()
  }

  // Moves the pointer to the window's top-left corner, clear of every
  // control. WebKit replays the last pointer position after a relayout, so a
  // pointer left over a chip would show its hover tooltip in a screenshot.
  func park() async throws {
    try await activate()
    let location = NSPoint(x: 2, y: webView.isFlipped ? 2 : webView.bounds.height - 2)
    guard let event = NSEvent.mouseEvent(
      with: .mouseMoved, location: webView.convert(location, to: nil), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
      windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 0, pressure: 0)
    else { throw HarnessError("Could not create a mouse event") }
    window.sendEvent(event)
    try await settle()
  }

  // A native secondary click: WebKit turns it into the page's contextmenu event.
  func rightClick(_ selector: String, containing text: String? = nil) async throws {
    try await activate()
    let point = try await reveal(selector, containing: text)
    try await activate()
    let location = NSPoint(x: point.x, y: webView.isFlipped ? point.y : webView.bounds.height - point.y)
    let windowPoint = webView.convert(location, to: nil)
    for type in [NSEvent.EventType.rightMouseDown, .rightMouseUp] {
      guard let event = NSEvent.mouseEvent(
        with: type, location: windowPoint, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: type == .rightMouseDown ? 1 : 0)
      else { throw HarnessError("Could not create a mouse event") }
      window.sendEvent(event)
    }
    try await settle()
  }

  // A native press, move and release between two CSS points, as a researcher
  // drags a pane divider. Each move settles so the page sees every step.
  func drag(from start: NSPoint, to end: NSPoint, steps: Int = 8) async throws {
    try await activate()
    func send(_ type: NSEvent.EventType, _ point: NSPoint) throws {
      let location = NSPoint(x: point.x, y: webView.isFlipped ? point.y : webView.bounds.height - point.y)
      guard let event = NSEvent.mouseEvent(
        with: type, location: webView.convert(location, to: nil), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1)
      else { throw HarnessError("Could not create a mouse event") }
      window.sendEvent(event)
    }
    try send(.leftMouseDown, start)
    for step in 1...steps {
      let fraction = CGFloat(step) / CGFloat(steps)
      try send(.leftMouseDragged, NSPoint(x: start.x + (end.x - start.x) * fraction, y: start.y + (end.y - start.y) * fraction))
      try await settle()
    }
    try send(.leftMouseUp, end)
    try await settle()
  }

  // Without settling, the next step starts while the key's work, such as a
  // scroll animation, may still run.
  func key(_ code: UInt16, _ characters: String, modifiers: NSEvent.ModifierFlags = [], settling: Bool = true) async throws {
    try await activate()
    try press(code, characters, modifiers: modifiers)
    if settling { try await settle() }
  }

  // One press and release, sent to the window at once and without first
  // activating it, so a test can send it from a callback.
  func press(_ code: UInt16, _ characters: String, modifiers: NSEvent.ModifierFlags = []) throws {
    for type in [NSEvent.EventType.keyDown, .keyUp] {
      guard let event = NSEvent.keyEvent(
        with: type, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, characters: characters,
        charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)
      else { throw HarnessError("Could not create a key event") }
      window.sendEvent(event)
    }
  }

  // Types into the focused field with native key events, one character each.
  func type(_ text: String) async throws {
    for character in text {
      try await key(0, String(character))
    }
  }

  // The window AppKit draws, for native dialogs WebKit snapshots cannot see.
  // An on-screen alert draws its text with vibrancy in the window server, so
  // cacheDisplay and layer rendering leave it blank. A process may capture its
  // own window without screen recording permission; the window list API that
  // does so is deprecated, so it is looked up rather than linked.
  func screenshot(window panel: NSWindow, _ name: String) throws {
    typealias Capture = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
    let defaultHandle = UnsafeMutableRawPointer(bitPattern: -2)
    guard let symbol = dlsym(defaultHandle, "CGWindowListCreateImage") else { throw HarnessError("Window capture is unavailable") }
    let capture = unsafeBitCast(symbol, to: Capture.self)
    // kCGWindowListOptionIncludingWindow; ignore framing, best resolution.
    guard let image = capture(.null, 1 << 3, UInt32(panel.windowNumber), 1 | (1 << 3))?.takeRetainedValue(),
      let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
    else { throw HarnessError("Could not capture \(name)") }
    try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
    try png.write(to: output.appendingPathComponent("\(name).png"))
    print("RENDERED_UI_SCREENSHOT \(name) \(image.width)x\(image.height)")
  }

  // macOS defaults to Tab moving only between text fields and lists; Option+Tab
  // then reaches every control, as in Safari. With Full Keyboard Access on,
  // plain Tab already does. Either way every control must be reachable.
  func tab(shift: Bool = false) async throws {
    var modifiers: NSEvent.ModifierFlags = shift ? [.shift] : []
    if !NSApp.isFullKeyboardAccessEnabled { modifiers.insert(.option) }
    try await key(48, "\t", modifiers: modifiers)
  }

  // Puts a VM card heading at the top of the finding panels, and the panels at
  // the top of the findings workspace. Earlier clicks and scrollIntoView calls
  // otherwise leave both scroll positions arbitrary, so a screenshot could start
  // mid-card or slice through a control of the card above it.
  func revealVmHeading(_ panel: String, _ heading: String) async throws {
    let result = try await json(
      """
      (() => {
        const panel = document.querySelector(\(String(reflecting: panel)));
        const heading = [...(panel?.querySelectorAll('h4') ?? [])].find(item => item.textContent === \(String(reflecting: heading)));
        if (!heading) return {missing: true};
        const panels = heading.closest('.vm-workbench-panels'), workspace = panels.closest('#vm-findings-workspace');
        // Keep the heading's own top margin, and the card's top border when the
        // heading opens the card; a borderless card collapses that margin outside it.
        const card = heading.closest('.vm-workspace-card');
        const gap = parseFloat(getComputedStyle(heading).marginTop) +
          (card.firstElementChild === heading ? parseFloat(getComputedStyle(card).borderTopWidth) : 0);
        workspace.scrollTop += panels.getBoundingClientRect().top - workspace.getBoundingClientRect().top;
        panels.scrollTop += heading.getBoundingClientRect().top - gap - panels.getBoundingClientRect().top;
        const shown = heading.getBoundingClientRect(), frame = panels.getBoundingClientRect();
        return {visible: shown.top >= frame.top && shown.bottom <= frame.bottom};
      })()
      """)
    guard result["missing"] == nil else { throw HarnessError("No VM card heading \(heading) in \(panel)") }
    XCTAssertEqual(result["visible"] as? Bool, true, "VM card heading \(heading) is not fully visible")
    try await settle()
  }

  // Every direct heading, paragraph (notices included) and pager of a VM
  // workspace card in the panel starts 12px inside the card's content edge,
  // the inset of .vm-workspace-heading. Returns each offender.
  func vmCardInsetOffenders(_ panel: String) async throws -> [String] {
    let result = try await json(
      """
      (() => {
        const root = document.querySelector(\(String(reflecting: panel)));
        const cards = [...(root.matches('.vm-workspace-card') ? [root] : []), ...root.querySelectorAll('.vm-workspace-card')];
        const offenders = [];
        for (const card of cards) {
          const edge = card.getBoundingClientRect().left + parseFloat(getComputedStyle(card).borderLeftWidth);
          for (const item of card.querySelectorAll(':scope > h4, :scope > p:not(.vm-effect-detail), :scope > .vm-evidence-pager')) {
            const box = (item.matches('.vm-evidence-pager') ? item.firstElementChild : item).getBoundingClientRect();
            const inset = Math.round(box.left - edge);
            if (box.width > 0 && inset !== 12) offenders.push(`${item.tagName.toLowerCase()} "${item.textContent.slice(0, 40)}" at ${inset}px`);
          }
        }
        return {offenders, cards: cards.length};
      })()
      """)
    guard (result["cards"] as? Int ?? 0) > 0 else { throw HarnessError("No VM workspace card in \(panel)") }
    return result["offenders"] as? [String] ?? ["probe returned no offenders list"]
  }

  func screenshot(_ name: String) async throws {
    try await settle()
    // Two frames can land inside an entrance animation: the start panel has
    // been captured at a fifth of its opacity. The finite animations running
    // now get two seconds to finish; infinite ones, such as a spinner, are
    // left running. The wait is polled from here, so a page whose timers stop
    // cannot hold the screenshot.
    _ = try await script(
      """
      window.__rebScreenshotAnimations = document.getAnimations().filter(animation => animation.playState === 'running'
        && Number.isFinite(animation.effect?.getComputedTiming().endTime));
      return true;
      """)
    let deadline = Date().addingTimeInterval(2)
    while true {
      let running = try await script(
        """
        return window.__rebScreenshotAnimations.filter(animation => animation.playState === 'running').map(animation => {
          const target = animation.effect?.target;
          const node = target ? target.tagName.toLowerCase() + (target.id ? `#${target.id}` : '') + [...target.classList].map(name => `.${name}`).join('') : 'no target';
          return `${animation.animationName ?? animation.transitionProperty ?? 'animation'} on ${node} at ${Math.round(animation.currentTime ?? -1)} of ${Math.round(animation.effect.getComputedTiming().endTime)} ms`;
        });
        """) as? [String] ?? []
      if running.isEmpty { break }
      guard Date() < deadline else {
        print("RENDERED_UI_ANIMATION_RUNNING \(name): \(running.joined(separator: "; "))")
        break
      }
      try await Task.sleep(nanoseconds: 50_000_000)
    }
    _ = try await script("delete window.__rebScreenshotAnimations; return true;")
    let configuration = WKSnapshotConfiguration()
    configuration.afterScreenUpdates = true
    let image = try await webView.takeSnapshot(configuration: configuration)
    guard let tiff = image.tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff),
      let png = bitmap.representation(using: .png, properties: [:])
    else { throw HarnessError("Could not encode \(name)") }
    try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
    try png.write(to: output.appendingPathComponent("\(name).png"))
    print("RENDERED_UI_SCREENSHOT \(name) \(Int(webView.bounds.width))x\(Int(webView.bounds.height))")
  }
}

struct HarnessError: Error, CustomStringConvertible {
  let description: String
  init(_ description: String) { self.description = description }
}

// Answers a message the page posts, on the app's main thread as it arrives,
// so a test can act on something the page saw with no script call between.
@MainActor
final class PageSignal: NSObject, WKScriptMessageHandler {
  let received: @MainActor () -> Void
  init(_ received: @escaping @MainActor () -> Void) { self.received = received }
  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
    received()
  }
}

struct Expectations: Decodable {
  let hostileUrlMarker: String
  let hostileSourceMarker: String
  let hostileBytecodeMarkup: String
  let requestCount: Int
  let sourceLines: Int
  let namedGapReasons: [String]
  let requestBodyHost: String
  let requestBodyTarget: String
  let requestBodyMarker: String
  let metadataBodyHost: String
  let responseBodyHost: String
  let responseBodyMarker: String
  let budgetHost: String
  let diskReserveHost: String
  let headerValueMarker: String
  let cookieValueMarker: String
  let cachedHeadersHost: String
  let invocationArtifactId: String
  let minifiedArtifactId: String
  let memoryCacheHost: String
  let memoryCacheTarget: String
  let serviceWorkerFailedHost: String
  let serviceWorkerLostHost: String
  let invocationSiteStore: String
  let workerStackHost: String
  let workerStackPostingProcess: Int
  let registrantHost: String
  let debuggerProcess: Int
  let debuggerFrame: String
  let debuggerArtifactId: String
  let bodyCaseProcess: Int
  let reusedHost: String
  let reusedMarker: String
  let workerAnswerHost: String
  let partialHost: String
  let hexBodyHost: String
  let hexBodyBytes: Int
  let recordedSession: String
  let sessionPreferences: String
  let agentPreferences: String
  let settingsStore: String
  let launchSessionPreferences: String
  let launchSettingsStore: String

  static func load() throws -> Expectations {
    let text = try Harness.required(ProcessInfo.processInfo.environment, "REB_RENDERED_UI_EXPECT")
    return try JSONDecoder().decode(Expectations.self, from: Data(text.utf8))
  }
}

// The app's default window and its enforced minimum (narrowest supported).
let windowSizes: [(name: String, width: CGFloat, height: CGFloat)] = [
  ("normal", 1180, 790), ("narrow", 760, 560),
]

// Phrases of controls that belonged to removed CDP features. Native evidence
// must not advertise them anywhere in the shipped UI.
let removedFeaturePhrases = [
  "WebSocket", "Breakpoint", "breakpoint", "Paused frame", "paused frame", "Call stack", "Live scripts",
  "Cookie import", "Import cookies", "Element screenshot", "Marker execution", "Run marker", "Local override",
  "Find in Memory", "Runtime hook", "Resume", "Step over", "Step into", "API catalog", "Passive security report", "Capture actions",
  "Include headers and bodies", "Use selected as baseline", "Clear baseline", "Field trace", "Live Debugger",
]

final class OriginTraceRenderedUITests: XCTestCase {
  override func setUp() {
    continueAfterFailure = true
  }

  @MainActor
  private func prepare(_ size: (name: String, width: CGFloat, height: CGFloat)) async throws -> Harness {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    try await ui.activate()
    try await ui.resize(width: size.width, height: size.height)
    try await ui.reload()
    return ui
  }

  @MainActor
  private func assertLayout(_ ui: Harness, _ scope: String, _ context: String,
                            file: StaticString = #filePath, line: UInt = #line) async throws {
    // Layout is judged as it paints: a ResizeObserver resizes a canvas after
    // layout in the same frame, so a probe between the DOM change and that
    // frame measures a size the user never sees.
    try await ui.settle()
    let layout = try await ui.json("__rebUiProbe.layoutIssues('\(scope)')")
    let issues = layout["issues"] as? [String] ?? ["probe failed"]
    XCTAssertGreaterThan(layout["inView"] as? Int ?? 0, 0, "\(context): no visible controls in \(scope)", file: file, line: line)
    XCTAssertEqual(issues, [], "\(context): layout defects in \(scope)", file: file, line: line)
    let clipped = try await ui.value("__rebUiProbe.clippedText('\(scope)')") as? [String] ?? ["probe failed"]
    XCTAssertEqual(clipped, [], "\(context): clipped text in \(scope)", file: file, line: line)
  }

  // The same state in the light theme, set the way the theme toggle sets it,
  // without a click that could close an overlaid sidebar. Frames can stop
  // (a covered window, a starved machine), so this wait, like settle() and
  // every in-page wait for two frames here, also ends on a timer.
  @MainActor
  private func lightScreenshot(_ ui: Harness, _ name: String, _ size: String, scope: String = "#debugger-sidebar") async throws {
    _ = try await ui.value("""
      (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null;
        document.documentElement.dataset.theme = 'light';
        await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
      """)
    try await assertLayout(ui, scope, "\(size) \(name) light")
    try await ui.screenshot("\(name)-light-\(size)")
    _ = try await ui.value("""
      (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
        else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
      """)
  }

  @MainActor
  private func assertInert(_ ui: Harness, _ context: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    let inert = try await ui.json("__rebUiProbe.inertness([])")
    XCTAssertEqual(inert["executed"] as? Bool, false, "\(context): a captured value executed", file: file, line: line)
    XCTAssertEqual(inert["injectedElements"] as? Int, 0, "\(context): captured markup became DOM", file: file, line: line)
  }

  @MainActor
  private func show(_ ui: Harness, _ screen: String) async throws {
    // Every workspace, Flow, Analyst and Tools included, is a direct sidebar entry.
    try await ui.click(".primary-nav .nav-button[data-screen='\(screen)']")
    try await ui.waitUntil("!document.querySelector('#screen-\(screen)').hidden", "\(screen) screen did not open")
  }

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

  // A Sources toolbar command that did not fit the row sits in More; open
  // More first, as a researcher would, then choose it.
  @MainActor
  private func clickSourceTool(_ ui: Harness, _ selector: String) async throws {
    let moved = try await ui.value("document.querySelector('.source-more-menu').contains(document.querySelector(\(String(reflecting: selector))))") as? Bool
    if moved == true { try await ui.click("#source-more > summary") }
    try await ui.click(selector)
  }

  // No control meets the block graph's divider. The linear view's rows are
  // swept through one row height of scroll offsets, so a row's sliver cannot
  // pass under the divider at whatever offset the window size leaves.
  @MainActor
  private func assertGraphDividerClear(_ ui: Harness, _ context: String,
                                       file: StaticString = #filePath, line: UInt = #line) async throws {
    let sweep = try await ui.json("""
      (() => { const wrap = document.querySelector('#source-code-wrap'), start = wrap.scrollTop, found = [];
        const from = Math.max(0, Math.min(start, wrap.scrollHeight - wrap.clientHeight - 19));
        for (let offset = 0; offset <= 18; offset += 0.5) {
          wrap.scrollTop = from + offset;
          const result = __rebUiProbe.dividerReach('#pane-divider-source-graph', '#screen-sources', ['#source-code-wrap']);
          if (!result.shown) { wrap.scrollTop = start; return {shown: false}; }
          for (const item of result.offenders) found.push(`scrollTop ${wrap.scrollTop}: ${item}`);
        }
        wrap.scrollTop = start;
        return {shown: true, scrolls: wrap.scrollHeight > wrap.clientHeight + 19, offenders: [...new Set(found)].slice(0, 20)}; })()
      """)
    XCTAssertEqual(sweep["shown"] as? Bool, true, "\(context): the graph and linear split has its divider", file: file, line: line)
    XCTAssertEqual(sweep["scrolls"] as? Bool, true, "\(context): the linear view scrolls through a full row", file: file, line: line)
    XCTAssertEqual(sweep["offenders"] as? [String], [], "\(context): controls under the block graph divider", file: file, line: line)
    try await assertLayout(ui, "#screen-sources", context, file: file, line: line)
  }

  @MainActor
  private func assertFullyVisible(_ ui: Harness, _ selector: String, _ context: String,
                                  file: StaticString = #filePath, line: UInt = #line) async throws {
    let box = try await ui.json("__rebUiProbe.box(\(String(reflecting: selector)))")
    let height = box["height"] as? Double ?? 0
    XCTAssertGreaterThan(height, 0, "\(context): missing \(selector)", file: file, line: line)
    XCTAssertEqual(box["visibleHeight"] as? Double ?? -1, height, accuracy: 1,
      "\(context): vertically clipped \(selector): \(box)", file: file, line: line)
    XCTAssertEqual(box["visibleWidth"] as? Double ?? -1, box["width"] as? Double ?? 0, accuracy: 1,
      "\(context): horizontally clipped \(selector): \(box)", file: file, line: line)
  }

  // Scrolling assertions are explicit. assertFullyVisible must stay passive
  // for fixed chrome, at-rest analysis, and product-driven keyboard navigation.
  @MainActor
  private func revealAndAssertFullyVisible(_ ui: Harness, _ selector: String, _ context: String,
                                          file: StaticString = #filePath, line: UInt = #line) async throws {
    try await ui.reveal(selector, block: "center")
    try await assertFullyVisible(ui, selector, context, file: file, line: line)
    print("RENDERED_UI_REVEALED \(context) \(try await ui.json("__rebUiProbe.box(\(String(reflecting: selector)))"))")
  }

  @MainActor
  private func usesCompactVmLayout(_ ui: Harness) async throws -> Bool {
    // AppKit may clamp a requested window to its display. Test the media query
    // against the actual CSS viewport instead of the requested dimensions.
    let compact = try await ui.value("matchMedia('(max-width: 900px), (max-height: 650px)').matches") as? Bool
    return try XCTUnwrap(compact)
  }

  @MainActor
  private func assertCompleteCompactFindings(_ ui: Harness, _ context: String) async throws {
    guard try await usesCompactVmLayout(ui) else { return }
    let complete = """
      (() => { const list = document.querySelector('#vm-list').getBoundingClientRect();
        const rows = [...document.querySelectorAll('#vm-list .vm-row')].map(row => row.getBoundingClientRect());
        const visible = rows.filter(row => Math.min(row.bottom, list.bottom) - Math.max(row.top, list.top) > 1);
        return visible.length === 2 && visible.every(row => row.top >= list.top - 1 && row.bottom <= list.bottom + 1); })()
      """
    try await ui.waitUntil(complete, "\(context): compact Program Trees must settle on two complete findings")
    try await assertFullyVisible(ui, "#vm-list .vm-row[aria-selected='true']", "\(context) selected finding")
  }

  @MainActor
  private func assertHandlerColumns(_ ui: Harness, _ context: String) async throws {
    let columns = try await ui.json("""
      (() => { const row = document.querySelector('.vm-workbench-listing .vm-handler-row');
        const opcode = row.querySelector('.vm-handler-opcode');
        const text = document.createRange(); text.selectNodeContents(opcode);
        return {textRight: text.getBoundingClientRect().right,
          labelLeft: row.querySelector('.vm-handler-label').getBoundingClientRect().left}; })()
      """)
    print("RENDERED_UI_HANDLER_COLUMNS \(context) \(columns)")
    XCTAssertGreaterThanOrEqual((columns["labelLeft"] as? Double ?? 0) - (columns["textRight"] as? Double ?? .infinity), 5,
      "\(context): opcode text keeps a readable gap before the operation label")
  }

  @MainActor
  private func assertVmDock(_ ui: Harness, _ context: String) async throws {
    let geometry = try await ui.json("""
      (() => { const box = __rebUiProbe.box; return {
        grid: box('#vm-findings-workspace > .vm-grid'), detail: box('#vm-detail'),
        panels: box('.vm-workbench-panels'), tabs: box('.vm-workbench-tabs'),
        footer: box('.vm-program-example > summary'), status: box('.statusbar')}; })()
      """)
    print("RENDERED_UI_VM_DOCK \(context) \(geometry)")
    let grid = geometry["grid"] as? [String: Double] ?? [:]
    let detail = geometry["detail"] as? [String: Double] ?? [:]
    let panels = geometry["panels"] as? [String: Double] ?? [:]
    let tabs = geometry["tabs"] as? [String: Double] ?? [:]
    let footer = geometry["footer"] as? [String: Double] ?? [:]
    let status = geometry["status"] as? [String: Double] ?? [:]
    if try await usesCompactVmLayout(ui) {
      XCTAssertEqual(detail["width"] ?? -1, grid["width"] ?? 0, accuracy: 1,
        "\(context): compact findings give the full column to evidence")
    }
    XCTAssertEqual(panels["bottom"] ?? -1, tabs["top"] ?? 0, accuracy: 1,
      "\(context): analysis scroller ends exactly at the tab strip")
    XCTAssertLessThanOrEqual(footer["bottom"] ?? .infinity, status["top"] ?? 0,
      "\(context): example footer ends before the status bar")
    try await assertFullyVisible(ui, ".vm-program-example > summary", "\(context) example footer")
    try await assertFullyVisible(ui, ".vm-workbench-tabs", "\(context) analysis tabs")
  }

  // Program Trees lists findings before the opcode workspace behind the Symbol
  // Tree and handler listing, and its host links, arrive; each arrival
  // rebuilds the detail. A test that selects a finding and reads its analysis
  // waits until the detail and the tree are no longer busy, not only for the
  // findings.
  @MainActor
  private func openVmFindings(_ ui: Harness) async throws {
    try await show(ui, "vm")
    try await ui.waitUntil("document.querySelectorAll('#vm-list .vm-row').length > 0", "VM findings did not load")
    try await ui.waitUntil("document.querySelector('#vm-detail[aria-busy=\"false\"]') !== null && " +
      "document.querySelector('#vm-symbol-list[aria-busy=\"false\"]') !== null",
      "the opcode workspace and host links behind the selected finding did not load")
  }

  @MainActor
  private func setVmAnalysisExpanded(_ ui: Harness, _ expanded: Bool) async throws {
    let toggle = try await ui.json("""
      ({...__rebUiProbe.box('#vm-analysis-toggle'),
        expanded: document.querySelector('#vm-analysis-toggle')?.getAttribute('aria-expanded') === 'true'})
      """)
    if (toggle["visibleHeight"] as? Double ?? 0) > 0 && toggle["expanded"] as? Bool != expanded {
      try await ui.click("#vm-analysis-toggle")
    }
  }

  @MainActor
  func test10VmAnalysisPaneAcrossDockTabs() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      let tabs = try await ui.value("[...document.querySelectorAll('.vm-workbench-tabs [data-vm-panel]')].map(tab => tab.dataset.vmPanel)") as? [String] ?? []
      XCTAssertGreaterThan(tabs.count, 1)
      var initialHeight: Double?
      for tab in tabs {
        try await ui.click("[data-vm-panel='\(tab)']")
        let pane = try await ui.json("""
          (() => { const box = __rebUiProbe.box;
            const toggle = document.querySelector('#vm-analysis-toggle');
            const collapsed = box('#vm-analysis-toggle').visibleHeight > 0 && toggle?.getAttribute('aria-expanded') === 'false';
            const top = collapsed ? box('#vm-analysis-toggle').top : box('#vm-findings-workspace > .vm-grid').top;
            const bottom = box('.vm-workbench-inspector').top;
            return {collapsed, top, bottom, height: bottom - top,
              header: box('#vm-analysis-toggle'), tree: box('.vm-list-pane'), body: box('.vm-workbench-body')}; })()
          """)
        print("RENDERED_UI_ANALYSIS_PANE \(size.name) \(tab) \(pane)")
        let height = pane["height"] as? Double ?? 0
        if pane["collapsed"] as? Bool == true {
          try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) collapsed analysis header")
          let header = pane["header"] as? [String: Double] ?? [:]
          XCTAssertEqual(height, header["height"] ?? 0, accuracy: 1, "\(size.name): collapsed pane contains only its complete header")
          for key in ["tree", "body"] {
            let hidden = pane[key] as? [String: Double] ?? [:]
            XCTAssertEqual(hidden["visibleHeight"] ?? -1, 0, "\(size.name): collapsed \(key) leaves no text fragments")
          }
        } else {
          // These must fit together at rest, including just above the compact
          // breakpoint. Revealing them here would hide a squeezed-pane defect.
          XCTAssertGreaterThanOrEqual(height, 120, "\(size.name): analysis needs space for its header and a complete row")
          try await assertFullyVisible(ui, ".vm-workbench-listing .vm-workspace-heading", "\(size.name) analysis heading")
          try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row", "\(size.name) analysis row")
        }
        if let initialHeight {
          XCTAssertEqual(height, initialHeight, accuracy: 1, "\(size.name): changing dock tabs must not resize analysis")
        } else { initialHeight = height }
        if ["native-wasm", "host-links"].contains(tab) {
          try await ui.screenshot("vm-analysis-\(tab)-\(size.name)")
        }
      }
      if try await usesCompactVmLayout(ui) {
        let header = try await ui.json("__rebUiProbe.box('#vm-analysis-toggle')")
        XCTAssertGreaterThan(header["visibleHeight"] as? Double ?? 0, 0, "\(size.name): compact analysis has an expandable header")
        if (header["visibleHeight"] as? Double ?? 0) == 0 { continue }
        try await setVmAnalysisExpanded(ui, true)
        try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) expanded analysis header")
        try await assertFullyVisible(ui, ".vm-list-head", "\(size.name) Program Trees heading")
        try await assertFullyVisible(ui, "#vm-list .vm-row", "\(size.name) first finding")
        try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol")
        let viewport = try await ui.json("__rebUiProbe.box('#vm-findings-workspace > .vm-grid')")
        XCTAssertGreaterThanOrEqual(viewport["visibleHeight"] as? Double ?? 0, 120, "\(size.name): expanded analysis has a useful viewport")
        try await ui.click("#vm-symbol-list .vm-symbol-row")
        try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row", "\(size.name) reachable handler")
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): Symbol Tree navigation leaves no clipped tree fragment above the evidence")
        try await ui.screenshot("vm-analysis-expanded-\(size.name)")
        try await ui.click("#vm-analysis-toggle")
        // WebKit on macOS does not focus buttons on a pointer click. Reach
        // the disclosure through native keyboard navigation before Space.
        try await ui.tab(shift: true)
        print("RENDERED_UI_ANALYSIS_FOCUS_BEFORE \(size.name) \(try await ui.json("__rebUiProbe.focusState()"))")
        try await ui.tab()
        let focus = try await ui.json("__rebUiProbe.focusState()")
        print("RENDERED_UI_ANALYSIS_FOCUS \(size.name) \(focus)")
        XCTAssertTrue((focus["element"] as? String ?? "").contains("#vm-analysis-toggle"), "\(size.name): keyboard reaches the analysis header")
        XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): analysis header has visible keyboard focus")
        try await ui.key(49, " ")
        let expanded = try await ui.value("document.querySelector('#vm-analysis-toggle').getAttribute('aria-expanded')") as? String
        XCTAssertEqual(expanded, "true", "\(size.name): Space expands the analysis header")
        try await ui.key(49, " ")
        try await assertFullyVisible(ui, "#vm-analysis-toggle", "\(size.name) keyboard collapse")
      }
    }
  }

  @MainActor
  func test12VmRetainedSiteNavigation() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='dispatch']")
      try await ui.click("[data-vm-panel-content='dispatch'] button", containing: "Select retained site")
      try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row[aria-selected='true']", "\(size.name) retained site navigation")
      if try await usesCompactVmLayout(ui) {
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): navigation starts at the evidence without a clipped tree fragment")
      }
      try await ui.screenshot("vm-retained-site-navigation-\(size.name)")
    }
  }

  @MainActor
  func test11VmOpcodeHeaderSpacing() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 18446744073709551615")
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.click("#vm-symbol-list .vm-symbol-row")
      try await assertFullyVisible(ui, ".vm-workspace-title", "\(size.name) opcode header")
      try await assertFullyVisible(ui, ".vm-workbench-listing .vm-handler-row[aria-selected='true']", "\(size.name) opcode navigation")
      if try await usesCompactVmLayout(ui) {
        let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
        XCTAssertEqual(tree["visibleHeight"] as? Double ?? -1, 0, accuracy: 1,
          "\(size.name): opcode navigation leaves no partial tree above the evidence")
      }
      let spacing = try await ui.json("""
        (() => { const head = document.querySelector('.vm-workspace-title');
          const evidence = head.nextElementSibling;
          return {gap: evidence.getBoundingClientRect().top - head.getBoundingClientRect().bottom,
            head: __rebUiProbe.box('.vm-workspace-title'), evidence: evidence.outerHTML,
            marginTop: getComputedStyle(evidence).marginTop, marginBottom: getComputedStyle(evidence).marginBottom}; })()
        """)
      print("RENDERED_UI_OPCODE_HEADER \(size.name) \(spacing)")
      XCTAssertEqual(spacing["gap"] as? Double ?? .infinity, 0, accuracy: 1,
        "\(size.name): evidence notice follows Opcode workspace without an empty band")
      try await ui.screenshot("vm-opcode-header-\(size.name)")
    }
  }

  // The Traffic footer's items break between each other in every layout: a
  // count, such as "98.0 kB transferred ·", never breaks, and a longer item
  // breaks only when it fills the width it flows in: the status's own, or
  // the footer's where the status has no box and its items flow among the
  // footer's buttons. The footer sits below the rows and inside the list,
  // whatever its height.
  @MainActor
  private func assertFooterItemsWhole(_ ui: Harness, _ context: String) async throws {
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

  // A list stacked above an open request keeps whole rows in view, whether
  // the window or a dock stacked it (#551): the short split compacts the
  // list's chrome and gives it the larger share.
  @MainActor
  private func assertTrafficListRows(_ ui: Harness, _ context: String, shortSplit: Bool, atLeast minimum: Int) async throws {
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
  private func assertTrafficScopeClear(_ ui: Harness, _ context: String, inline: Bool? = nil, layout: Bool = true) async throws {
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

  // An open dock dragged to its widest leaves the workspace the 540 px its
  // divider keeps (pane_layout.js); the tab filters then keep their own line,
  // clear of each other. Home on the divider forgets the drag.
  @MainActor
  private func widestDock(_ ui: Harness, _ dock: String, divider: String, then checks: () async throws -> Void) async throws {
    try await ui.waitUntil("!document.querySelector('#pane-divider-\(divider)').hidden", "\(dock): the dock has no divider")
    try await dragWorkspaceDivider(ui, divider, toWorkspace: true, dock)
    try await ui.waitUntil("Math.abs(document.querySelector('.main').getBoundingClientRect().width - 540) < 1", "\(dock): the workspace did not take its narrowest width")
    try await assertTrafficScopeClear(ui, "\(dock) at its widest", inline: false)
    try await checks()
    _ = try await ui.value("(document.querySelector('#pane-divider-\(divider)').focus(), 1)")
    try await ui.key(115, "\u{F729}")
    try await ui.waitUntil("document.querySelector('.main').getBoundingClientRect().width > 550 && !('\(divider)' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}'))",
      "\(dock): Home on the divider did not bring the workspace back")
  }

  // Drags a workspace divider from its middle to past its limit: toward the
  // workspace, or toward the window edge past the Console or dock. Nothing
  // may cover the divider where the pointer takes it.
  @MainActor
  private func dragWorkspaceDivider(_ ui: Harness, _ divider: String, toWorkspace: Bool, _ context: String,
                                    file: StaticString = #filePath, line: UInt = #line) async throws {
    let points = try await ui.json("""
      (() => { const d = document.querySelector('#pane-divider-\(divider)'), r = d.getBoundingClientRect(), w = document.querySelector('#workspace').getBoundingClientRect();
        const x = r.left + r.width / 2, y = r.top + r.height / 2, horizontal = d.dataset.axis === 'x';
        const to = \(toWorkspace) ? (horizontal ? w.left + 20 : w.top + 20) : (horizontal ? innerWidth - 2 : innerHeight - 2);
        return {x, y, toX: horizontal ? to : x, toY: horizontal ? y : to, taken: !d.hidden && document.elementFromPoint(x, y) === d}; })()
      """)
    XCTAssertEqual(points["taken"] as? Bool, true, "\(context): the \(divider) divider takes the pointer: \(points)", file: file, line: line)
    try await ui.drag(from: NSPoint(x: points["x"] as? Double ?? 0, y: points["y"] as? Double ?? 0),
                      to: NSPoint(x: points["toX"] as? Double ?? 0, y: points["toY"] as? Double ?? 0))
  }

  // A workspace divider sits centered in the 6 px gap between the workspace
  // and `pane` and follows the pointer to both minimums. Tab reaches it with
  // visible focus; arrows move it 10 px, 50 px with Shift, and stop at the
  // minimum; Home restores the default split and forgets the change.
  @MainActor
  private func assertWorkspaceDivider(_ ui: Harness, _ divider: String, beside pane: String, minimums: (Double, Double), _ context: String,
                                      shot: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    let id = "#pane-divider-\(divider)"
    try await ui.waitUntil("!document.querySelector('\(id)').hidden", "\(context): the \(divider) divider is missing")
    let state = """
      (() => { const d = document.querySelector('\(id)'), r = d.getBoundingClientRect(), horizontal = d.dataset.axis === 'x';
        const a = document.querySelector('#workspace > .main').getBoundingClientRect(), b = document.querySelector('\(pane)').getBoundingClientRect();
        const middle = horizontal ? r.left + r.width / 2 : r.top + r.height / 2, edges = horizontal ? [a.right, b.left] : [a.bottom, b.top];
        return {shown: !d.hidden, now: Number(d.getAttribute('aria-valuenow')), min: Number(d.getAttribute('aria-valuemin')), max: Number(d.getAttribute('aria-valuemax')),
          workspace: horizontal ? a.width : a.height, pane: horizontal ? b.width : b.height, gap: edges[1] - edges[0], offset: middle - (edges[0] + edges[1]) / 2,
          saved: '\(divider)' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}')}; })()
      """
    func number(_ values: [String: Any], _ key: String) -> Double { values[key] as? Double ?? .nan }
    let start = try await ui.json(state)
    print("RENDERED_UI_WORKSPACE_DIVIDER \(context) \(start)")
    XCTAssertEqual(number(start, "gap"), 6, accuracy: 0.5, "\(context): the panels keep their gap: \(start)", file: file, line: line)
    XCTAssertEqual(number(start, "offset"), 0, accuracy: 0.5, "\(context): the divider is centered in the gap: \(start)", file: file, line: line)
    XCTAssertEqual(number(start, "min"), minimums.0, "\(context): the workspace keeps its minimum: \(start)", file: file, line: line)

    try await dragWorkspaceDivider(ui, divider, toWorkspace: true, context, file: file, line: line)
    let narrowest = try await ui.json(state)
    XCTAssertEqual(number(narrowest, "workspace"), minimums.0, accuracy: 1, "\(context): a drag stops at the workspace minimum: \(narrowest)", file: file, line: line)
    XCTAssertEqual(number(narrowest, "now"), number(narrowest, "min"), accuracy: 1, "\(context): the divider reports the minimum: \(narrowest)", file: file, line: line)
    try await ui.screenshot("\(shot)-workspace-minimum")
    try await dragWorkspaceDivider(ui, divider, toWorkspace: false, context, file: file, line: line)
    let widest = try await ui.json(state)
    XCTAssertEqual(number(widest, "pane"), minimums.1, accuracy: 1, "\(context): a drag stops at the \(pane) minimum: \(widest)", file: file, line: line)
    XCTAssertEqual(number(widest, "now"), number(widest, "max"), accuracy: 1, "\(context): the divider reports its maximum: \(widest)", file: file, line: line)

    // Tab from the control before the divider reaches it, as a keyboard
    // user does; the drag above focused it with the pointer.
    let previous = try await ui.value("""
      (() => { const d = document.querySelector('\(id)');
        const stops = [...document.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex]')].filter(element =>
          element.tabIndex >= 0 && !element.disabled && element.getClientRects().length && getComputedStyle(element).visibility === 'visible' && !element.closest('[inert]'));
        const before = stops[stops.indexOf(d) - 1]; before?.focus({preventScroll: true}); return before ? __rebUiProbe.describe(before) : 'none'; })()
      """) as? String ?? "none"
    try await ui.tab()
    let focus = try await ui.json("__rebUiProbe.focusState()")
    XCTAssertEqual(focus["id"] as? String, "pane-divider-\(divider)", "\(context): Tab from \(previous) reaches the divider: \(focus)", file: file, line: line)
    XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(context): the divider matches :focus-visible: \(focus)", file: file, line: line)
    XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(context): the divider shows a focus indicator: \(focus)", file: file, line: line)
    // Up or Left moves the divider toward the workspace, never past its
    // minimum: a short range has no room for a whole step.
    let arrow: (UInt16, String) = divider == "native-console" ? (126, "\u{F700}") : (123, "\u{F702}")
    try await ui.key(arrow.0, arrow.1, modifiers: [.function, .numericPad])
    let step = try await ui.json(state)
    XCTAssertEqual(number(step, "now"), max(number(step, "min"), number(widest, "now") - 10), accuracy: 1,
      "\(context): an arrow moves the divider 10 px: \(step)", file: file, line: line)
    try await ui.key(arrow.0, arrow.1, modifiers: [.shift, .function, .numericPad])
    let shifted = try await ui.json(state)
    XCTAssertEqual(number(shifted, "now"), max(number(shifted, "min"), number(step, "now") - 50), accuracy: 1,
      "\(context): Shift moves the divider 50 px: \(shifted)", file: file, line: line)
    try await ui.screenshot("\(shot)-focus")
    let remaining = max(0, Int(((number(shifted, "now") - number(shifted, "min")) / 50).rounded(.up))) + 1
    for _ in 0..<min(remaining, 40) { try await ui.key(arrow.0, arrow.1, modifiers: [.shift, .function, .numericPad]) }
    let floor = try await ui.json(state)
    XCTAssertEqual(number(floor, "workspace"), minimums.0, accuracy: 1, "\(context): the keyboard stops at the workspace minimum: \(floor)", file: file, line: line)
    try await ui.key(115, "\u{F729}")
    let reset = try await ui.json(state)
    XCTAssertEqual(number(reset, "now"), number(start, "now"), accuracy: 1, "\(context): Home restores the default split: \(reset)", file: file, line: line)
    XCTAssertEqual(reset["saved"] as? Bool, false, "\(context): Home forgets the saved split: \(reset)", file: file, line: line)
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
      XCTAssertTrue((footer["text"] as? String ?? "").hasPrefix("\(total) / \(total) requests"), "\(size.name): footer counts the session: \(footer)")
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

  @MainActor
  func test2SourcesRetainedArtifact() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      // Native guest artifacts are an adapter JSON recipe and a bytecode buffer, not JavaScript.
      for (artifact, icon, kind) in [("108", "AD", "guest adapter JSON"), ("109", "BC", "guest bytecode")] {
        let find = "document.querySelector('#source-tree [role=treeitem][data-artifact-id=\"\(artifact)\"]')"
        let shown = try await ui.value("\(find)?.querySelector('.source-file-icon')?.innerText ?? ''") as? String ?? ""
        XCTAssertEqual(shown, icon, "\(size.name): artifact \(artifact) is labeled \(icon), not JS")
        let label = try await ui.value("\(find)?.getAttribute('aria-label') ?? ''") as? String ?? ""
        XCTAssertTrue(label.contains(kind), "\(size.name): artifact \(artifact) names its kind: \(label)")
      }
      // The retained request body, header blocks and cookie lists (artifacts 320 to 324 and 326) are Traffic evidence, never source files.
      let tree = try await ui.value("document.querySelector('#source-tree')?.textContent ?? ''") as? String ?? ""
      XCTAssertFalse(tree.contains(expected.requestBodyHost), "\(size.name): Sources lists no request body origin: \(tree)")
      let rows = try await ui.json("""
        (() => { const row = document.querySelector('#source-tree [data-artifact-id="303"]');
          return {name: row?.querySelector('.source-tree-raw')?.textContent ?? 'missing', meta: row?.querySelector('.source-tree-meta')?.textContent ?? '',
            groups: [...document.querySelectorAll('#source-tree [data-source-tree-kind="group"] .source-tree-raw')].map(node => node.textContent),
            body: Boolean(document.querySelector('#source-tree [data-artifact-id="320"]'))}; })()
        """)
      XCTAssertEqual(rows["body"] as? Bool, false, "\(size.name): Sources lists no request body file")
      XCTAssertFalse((rows["name"] as? String ?? "artifact").contains("artifact"), "\(size.name): file rows show plain names: \(rows)")
      XCTAssertEqual(rows["meta"] as? String, "303", "\(size.name): the artifact ID is the muted meta column: \(rows)")
      let groups = rows["groups"] as? [String] ?? []
      XCTAssertTrue(groups.contains("Dynamic (eval / new Function)") && groups.contains("WebAssembly"), "\(size.name): eval and Wasm sources have their own groups: \(groups)")
      // The keyboard reaches the whole tree: End, Home and type-ahead, with visible focus.
      let rowIndex = "Number(document.activeElement?.style.getPropertyValue('--source-row') ?? -1)"
      _ = try await ui.value("document.querySelector('#source-tree [role=treeitem][tabindex=\"0\"]').focus({focusVisible:true})")
      try await ui.key(119, "\u{F72B}", modifiers: [.function])
      let last = try await ui.value("\(rowIndex) === document.querySelector('#source-tree .source-tree-canvas').offsetHeight / 24 - 1") as? Bool
      XCTAssertEqual(last, true, "\(size.name): End reaches the last tree row")
      let endFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(endFocus["focusVisible"] as? Bool, true, "\(size.name): the focused tree row shows keyboard focus: \(endFocus)")
      XCTAssertEqual(endFocus["inViewport"] as? Bool, true, "\(size.name): End scrolls the last row into view: \(endFocus)")
      try await ui.key(115, "\u{F729}", modifiers: [.function])
      let home = try await ui.value("\(rowIndex)") as? Int
      XCTAssertEqual(home, 0, "\(size.name): Home reaches the first tree row")
      // PageDown moves focus, so the focused row never stays behind out of view.
      try await ui.key(121, "\u{F72D}", modifiers: [.function])
      let paged = try await ui.value("\(rowIndex)") as? Int ?? 0
      XCTAssertGreaterThan(paged, 0, "\(size.name): PageDown moves focus down the tree")
      let pageFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(pageFocus["inViewport"] as? Bool, true, "\(size.name): PageDown keeps the focused row in view: \(pageFocus)")
      try await ui.key(115, "\u{F729}", modifiers: [.function])
      try await ui.type("w")
      let typed = try await ui.value("document.activeElement?.querySelector('.source-tree-raw')?.textContent ?? ''") as? String ?? ""
      XCTAssertTrue(typed.lowercased().hasPrefix("w"), "\(size.name): type-ahead moves to a row starting with w: \(typed)")
      // The filter keeps matching files and their folders; Escape restores the tree.
      try await ui.click("#source-tree-filter")
      try await ui.type("glue")
      let filtered = try await ui.json("""
        ({files: [...document.querySelectorAll('#source-tree [data-artifact-id]')].map(row => row.dataset.artifactId),
          origin: [...document.querySelectorAll('#source-tree [data-source-tree-kind="origin"] .source-tree-raw')].map(node => node.textContent)})
        """)
      XCTAssertEqual(filtered["files"] as? [String], [expected.invocationArtifactId], "\(size.name): the filter keeps only matching files: \(filtered)")
      XCTAssertEqual(filtered["origin"] as? [String], ["hcaptcha.test"], "\(size.name): a match keeps its origin: \(filtered)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources filter")
      try await ui.screenshot("sources-tree-filter-\(size.name)")
      try await ui.key(53, "\u{1B}")
      let cleared = try await ui.value("document.querySelector('#source-tree-filter').value === '' && document.querySelectorAll('#source-tree [data-artifact-id]').length > 1") as? Bool
      XCTAssertEqual(cleared, true, "\(size.name): Escape clears the filter and restores the tree")
      // A 20-digit artifact ID never squeezes the name it labels: the ID takes
      // what the name leaves and keeps its last digits, and the row's title
      // keeps it whole.
      try await ui.click("#source-tree-filter")
      try await ui.type("18446744073709551615")
      let wide = try await ui.json("""
        (() => { const row = document.querySelector('#source-tree [data-artifact-id="18446744073709551615"]');
          const raw = row?.querySelector('.source-tree-raw'), meta = row?.querySelector('.source-tree-meta');
          return {found: Boolean(row), name: raw?.textContent ?? '', nameClipped: raw ? raw.scrollWidth > raw.clientWidth + 1 : true,
            metaWidth: meta?.clientWidth ?? 0, metaDirection: meta ? getComputedStyle(meta).direction : '', title: row?.title ?? ''}; })()
        """)
      XCTAssertEqual(wide["found"] as? Bool, true, "\(size.name): the golden artifact is a Sources file: \(wide)")
      XCTAssertEqual(wide["nameClipped"] as? Bool, false, "\(size.name): a 20-digit ID leaves its name whole: \(wide)")
      XCTAssertEqual(wide["metaDirection"] as? String, "rtl", "\(size.name): a clipped ID loses its leading digits: \(wide)")
      XCTAssertTrue((wide["title"] as? String ?? "").contains("artifact 18446744073709551615"), "\(size.name): the row's title names the whole ID: \(wide)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources wide artifact ID")
      try await ui.screenshot("sources-tree-wide-id-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"303\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('retainedLine')", "retained source did not render")
      let source = try await ui.value("document.querySelector('#source-code').innerText") as? String ?? ""
      XCTAssertTrue(source.contains(expected.hostileSourceMarker), "\(size.name): captured markup shows as source text")
      try await assertInert(ui, "\(size.name) sources")
      try await assertLayout(ui, "#screen-sources", "\(size.name) sources")
      try await ui.screenshot("sources-artifact-\(size.name)")
      let scroll = try await ui.json("__rebUiProbe.scrollToEnd('#source-code', '#source-code > *')")
      XCTAssertEqual(scroll["scrollable"] as? Bool, true, "\(size.name): long source must scroll: \(scroll)")
      XCTAssertEqual(scroll["lastVisible"] as? Bool, true, "\(size.name): last retained line reachable: \(scroll)")
      try await ui.screenshot("sources-artifact-scrolled-\(size.name)")
    }
  }

  @MainActor
  func test3InvestigationNavigation() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "item-3.scroll.test")
      try await show(ui, "sources")
      try await ui.waitUntil("!document.querySelector('#investigation-navigation').hidden && !document.querySelector('#investigation-back').disabled", "investigation history did not record the request")
      try await assertLayout(ui, "#investigation-navigation", "\(size.name) investigation navigation")
      try await ui.screenshot("investigation-back-available-\(size.name)")
      // Alt+Left is the documented keyboard route back to the previous stop.
      try await ui.key(123, "\u{F702}", modifiers: [.option, .function, .numericPad])
      try await ui.waitUntil("!document.querySelector('#screen-traffic').hidden", "Alt+Left did not return to Traffic")
      let selected = try await ui.value("document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"], #screen-traffic .request-row.selected')?.innerText ?? ''") as? String ?? ""
      XCTAssertTrue(selected.contains("item-3.scroll.test"), "\(size.name): Back restores the selected request: \(selected)")
      try await ui.screenshot("investigation-returned-\(size.name)")
      try await ui.click("#investigation-forward")
      try await ui.waitUntil("!document.querySelector('#screen-sources').hidden", "Forward did not reopen Sources")
    }
  }

  @MainActor
  func test4VmNativeGuestRows() async throws {
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("normal", 1180, 790), ("narrow", 760, 560),
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol tree")
      try await assertHandlerColumns(ui, size.name)
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.screenshot("vm-navigator-\(size.name)")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='native-wasm']")
      let panel = "[data-vm-panel-content='native-wasm']"
      try await ui.waitUntil("!document.querySelector(\"\(panel)\")?.hidden", "native observations panel did not open")
      let text = try await ui.value("document.querySelector(\"\(panel)\").innerText") as? String ?? ""
      XCTAssertTrue(text.contains("Native guest state"), "\(size.name): guest section renders")
      XCTAssertTrue(text.contains("18446744073709551615"), "\(size.name): wide guest instance identity renders exactly: \(text)")
      XCTAssertFalse(text.contains("No native guest samples retained"), "\(size.name): real C++ guest sample is retained")
      try await ui.click("\(panel) details.vm-effect-row summary")
      let expanded = try await ui.value("document.querySelector(\"\(panel) details.vm-effect-row\").open") as? Bool
      XCTAssertEqual(expanded, true, "\(size.name): native input expands retained guest evidence")
      try await ui.click("\(panel) details.vm-effect-row summary")
      // Each target must be reachable in the actual viewport. The heading and
      // row need not fit together when AppKit clamps the window to the display.
      _ = try await ui.value("document.querySelector('.vm-workbench-panels').scrollTop = 0")
      try await revealAndAssertFullyVisible(ui, "\(panel) h4:nth-of-type(2)", "\(size.name) guest heading")
      try await ui.screenshot("vm-native-guest-heading-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(panel) details.vm-effect-row summary", "\(size.name) guest row")
      try await assertInert(ui, "\(size.name) vm")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm native guest")
      try await assertVmDock(ui, size.name)
      let guestInset = try await ui.vmCardInsetOffenders(panel)
      XCTAssertEqual(guestInset, [], "\(size.name) vm native guest: card content shares the 12px inset")
      try await ui.screenshot("vm-native-guest-\(size.name)")

      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 18446744073709551615")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='native-wasm']")
      let physical = try await ui.value("document.querySelector(\"\(panel)\").innerText") as? String ?? ""
      XCTAssertTrue(physical.contains("guest PC unknown"), "\(size.name): physical rows never claim a guest PC: \(physical)")
      _ = try await ui.value("document.querySelector('.vm-workbench-panels').scrollTop = 0")
      try await revealAndAssertFullyVisible(ui, "\(panel) h4:first-of-type", "\(size.name) native heading")
      try await ui.screenshot("vm-native-physical-heading-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(panel) details.vm-effect-row summary", "\(size.name) native row")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm native physical")
      try await assertVmDock(ui, size.name)
      let physicalInset = try await ui.vmCardInsetOffenders(panel)
      XCTAssertEqual(physicalInset, [], "\(size.name) vm native physical: card content shares the 12px inset")
      try await ui.screenshot("vm-native-physical-\(size.name)")

      // The structural classification renders as inert text on the dispatch
      // rows; this golden module's constant selector is not an interpreter.
      try await ui.click("[data-vm-panel='dispatch']")
      let dispatch = "[data-vm-panel-content='dispatch']"
      try await ui.waitUntil("!document.querySelector(\"\(dispatch)\")?.hidden", "dispatch sites panel did not open")
      let structure = try await ui.value("document.querySelector(\"\(dispatch)\").innerText") as? String ?? ""
      XCTAssertTrue(structure.contains("Dispatch structure"), "\(size.name): classification section renders: \(structure)")
      XCTAssertTrue(structure.contains("switch_on_value / constant / unknown · not an interpreter loop"),
        "\(size.name): classification axes render on the dispatch rows: \(structure)")
      XCTAssertFalse(structure.contains("· cursor-loop interpreter candidate"), "\(size.name): no interpreter claim: \(structure)")
      try await assertInert(ui, "\(size.name) vm dispatch")
      try await ui.revealVmHeading(dispatch, "Dispatch structure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm dispatch structure")
      let dispatchInset = try await ui.vmCardInsetOffenders(dispatch)
      XCTAssertEqual(dispatchInset, [], "\(size.name) vm dispatch structure: card content shares the 12px inset")
      try await ui.screenshot("vm-dispatch-structure-\(size.name)")

      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 311")
      let emptyInspector = try await ui.json("""
        (() => { const panel = document.querySelector('.vm-selection-inspector');
          const text = document.createRange(); text.selectNodeContents(panel.querySelector('.vm-selection-empty'));
          return {inset: text.getBoundingClientRect().left - panel.getBoundingClientRect().left - parseFloat(getComputedStyle(panel).borderLeftWidth)}; })()
        """)
      XCTAssertEqual(emptyInspector["inset"] as? Double ?? -1, 10, accuracy: 1,
        "\(size.name): empty selected-handler text keeps the inspector's content inset")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='dispatch']")
      try await ui.waitUntil("document.querySelector(\"\(dispatch)\").innerText.includes('parse-failed')", "parse failure omission did not render")
      let omitted = try await ui.value("document.querySelector(\"\(dispatch)\").innerText") as? String ?? ""
      XCTAssertTrue(omitted.contains("1 record omitted."), "\(size.name): parse failure remains counted: \(omitted)")
      try await assertInert(ui, "\(size.name) vm parse failure")
      try await ui.revealVmHeading(dispatch, "Dispatch structure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm parse failure")
      try await ui.screenshot("vm-parse-failed-\(size.name)")

      // Observed claims sit beside the static handlers. The owned two-level
      // interpreter keeps one contradiction and one inner interpreter.
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 401")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='runtime']")
      let runtime = "[data-vm-panel-content='runtime']"
      try await ui.waitUntil("!document.querySelector(\"\(runtime)\")?.hidden", "runtime claims panel did not open")
      let claims = try await ui.value("document.querySelector(\"\(runtime)\").innerText") as? String ?? ""
      XCTAssertTrue(claims.contains("of 5 observed claims"), "\(size.name): every observed claim is listed: \(claims)")
      XCTAssertTrue(claims.contains("Driven by outer f1"), "\(size.name): the nested guest names its outer site: \(claims)")
      let contradiction = "\(runtime) details[data-static-claim='disagrees']"
      try await ui.click("\(contradiction) summary")
      let opened = try await ui.value("document.querySelector(\"\(contradiction)\").open") as? Bool
      XCTAssertEqual(opened, true, "\(size.name): native input expands the contradicting claim")
      let comparison = try await ui.value("document.querySelector(\"\(contradiction) .vm-observed-static\").textContent") as? String ?? ""
      XCTAssertTrue(comparison.contains("labeled opcode 2, but guest opcode 6 ran here"), "\(size.name): disagreement is explicit: \(comparison)")
      try await assertInert(ui, "\(size.name) vm runtime claims")
      try await ui.revealVmHeading(runtime, "Observed dispatch claims")
      try await assertLayout(ui, "#screen-vm", "\(size.name) vm runtime claims")
      try await assertVmDock(ui, size.name)
      let runtimeInset = try await ui.vmCardInsetOffenders(runtime)
      XCTAssertEqual(runtimeInset, [], "\(size.name) vm runtime claims: card content shares the 12px inset")
      try await ui.screenshot("vm-runtime-claims-\(size.name)")
      try await revealAndAssertFullyVisible(ui, "\(contradiction) .vm-observed-static", "\(size.name) contradiction")
      try await ui.screenshot("vm-runtime-contradiction-\(size.name)")
      try await ui.revealVmHeading(runtime, "Nested guests")
      try await revealAndAssertFullyVisible(ui, "\(runtime) [data-vm-paged-rows='nested guests'] summary", "\(size.name) nested guest")
      try await ui.screenshot("vm-nested-guest-\(size.name)")
    }
  }

  @MainActor
  func test8VmHostLinksSpacing() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='host-links']")
      let spacing = try await ui.json("""
        (() => { const panel = document.querySelector('[data-vm-panel-content="host-links"]');
          const empty = getComputedStyle(panel.querySelector('.vm-workspace-empty'));
          const paragraph = getComputedStyle(panel.querySelector('p'));
          const text = document.createRange(); text.selectNodeContents(panel.querySelector('.vm-workspace-empty'));
          return {emptyTop: parseFloat(empty.paddingTop), emptyBottom: parseFloat(empty.paddingBottom),
            textInset: text.getBoundingClientRect().left - panel.getBoundingClientRect().left,
            paragraphTop: parseFloat(paragraph.paddingTop), paragraphBottom: parseFloat(paragraph.paddingBottom)}; })()
        """)
      XCTAssertEqual(spacing["emptyTop"] as? Double, spacing["paragraphTop"] as? Double,
        "\(size.name): empty paragraphs use the panel's paragraph spacing")
      XCTAssertEqual(spacing["emptyBottom"] as? Double, spacing["paragraphBottom"] as? Double,
        "\(size.name): empty paragraphs do not add a second vertical inset")
      XCTAssertEqual(spacing["textInset"] as? Double ?? -1, 12, accuracy: 1,
        "\(size.name): empty paragraph text shares the card's 12px content edge")
      try await revealAndAssertFullyVisible(ui, "[data-vm-panel-content='host-links'] details.vm-effect-row summary", "\(size.name) host link")
      try await assertVmDock(ui, size.name)
      try await assertLayout(ui, "#screen-vm", "\(size.name) host links")
      try await ui.screenshot("vm-host-links-\(size.name)")
    }
  }

  @MainActor
  func test9VmCompactTreesAndExample() async throws {
    // Exercise both sides of the responsive rule independently of the
    // minimum window, where width and height breakpoints apply together.
    let sizes: [(name: String, width: CGFloat, height: CGFloat)] = [
      ("short", 1180, 560), ("narrow-tall", 760, 790),
    ]
    for size in sizes {
      let ui = try await prepare(size)
      try await openVmFindings(ui)
      try await setVmAnalysisExpanded(ui, true)
      try await ui.click("#vm-list .vm-row", containing: "artifact 107")
      try await assertFullyVisible(ui, "#vm-symbol-list .vm-symbol-row", "\(size.name) symbol tree")
      let tree = try await ui.json("__rebUiProbe.box('.vm-list-pane')")
      XCTAssertLessThanOrEqual(tree["height"] as? Double ?? .infinity, 141,
        "\(size.name): trees stay in a compact band above the evidence")
      try await assertHandlerColumns(ui, size.name)
      try await assertCompleteCompactFindings(ui, size.name)
      try await ui.screenshot("vm-navigator-\(size.name)")
      try await ui.click("#vm-symbol-list .vm-symbol-row")
      try await ui.tab()
      let focus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(focus["inViewport"] as? Bool, true, "\(size.name): keyboard navigation reveals the next control")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): navigation has visible focus")

      try await setVmAnalysisExpanded(ui, false)
      try await ui.click("[data-vm-panel='host-links']")
      try await assertVmDock(ui, size.name)
      try await ui.click(".vm-program-example > summary")
      try await ui.waitUntil("document.querySelector('.vm-program-example').open", "example did not open")
      try await assertFullyVisible(ui, ".vm-program-example > summary", "\(size.name) expanded example")
      try await assertLayout(ui, ".vm-program-example", "\(size.name) expanded example")
      try await ui.screenshot("vm-example-expanded-\(size.name)")
      try await ui.key(49, " ")
      try await ui.waitUntil("!document.querySelector('.vm-program-example').open", "Space did not close the example")
      try await assertFullyVisible(ui, ".vm-program-example > summary", "\(size.name) collapsed example")
    }
  }

  @MainActor
  func test13WorkerFailureDetailsAndRetry() async throws {
    let environment = ProcessInfo.processInfo.environment
    let endpoint = try Harness.required(environment, "REB_RENDERED_UI_FAILURE_URL")
    let binary = try Harness.required(environment, "REB_RENDERED_UI_FAILURE_BINARY")
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let originalURL = ui.webView.url!
    try await ui.activate()
    defer {
      try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary)
      ui.webView.load(URLRequest(url: originalURL))
    }
    for size in windowSizes {
      try await ui.resize(width: size.width, height: size.height)
      ui.webView.load(URLRequest(url: URL(string: endpoint)!))
      try await ui.waitForInitialLoad()
      try await show(ui, "vm")
      try await ui.waitUntil("document.querySelector('#vm-notice').textContent.includes('analysis-worker-failed: spawn')", "Worker failure detail did not render")
      let notice = try await ui.value("document.querySelector('#vm-notice').textContent") as? String ?? ""
      XCTAssertTrue(notice.contains("1 omitted artifacts"), notice)
      XCTAssertTrue(notice.contains("retry the request"), notice)
      try await assertInert(ui, "\(size.name) worker failure")
      try await assertLayout(ui, "#screen-vm", "\(size.name) worker failure")
      try await ui.screenshot("vm-worker-failure-\(size.name)")
    }
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary)
    try await ui.reload(requireRequests: false)
    try await show(ui, "vm")
    try await ui.waitUntil("document.querySelectorAll('#vm-list .vm-row').length > 0", "Unchanged-input retry did not recover")
    let notice = try await ui.value("document.querySelector('#vm-notice').hidden") as? Bool ?? false
    XCTAssertTrue(notice, "Recovered analysis clears the failure banner")
    try await ui.screenshot("vm-worker-recovered")
  }

  // A live Wasm page exhausted two 16-observation budgets. Those named vm gaps
  // are sampling limits: the status bar's gap chip counts them as sampling
  // budgets, not queue drops, Traffic and Fingerprinting keep their coverage,
  // and VM Lab's chip opens both reasons with their raw tokens.
  @MainActor
  func test14NamedBudgetGapsStayInVmScope() async throws {
    let expected = try Expectations.load()
    let budgets = "\(expected.namedGapReasons.count) sampling budgets (vm)"
    // The fixture also holds one network gap (service_worker_end_lost), so
    // the status bar shows one mixed total and a row per class.
    let total = "\(expected.namedGapReasons.count + 1) gaps"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      let footer = try await ui.value("document.querySelector('#gap-status .ev-chip')?.textContent ?? ''") as? String ?? ""
      XCTAssertEqual(footer, total, "\(size.name): the status bar counts the vm budgets with the network loss, not queue drops")
      // Every chip label shows whole, and the count keeps its space before "requests".
      let bar = try await ui.json("""
        ({summary: document.querySelector('#request-summary').innerText,
          clipped: [...document.querySelectorAll('.statusbar .ev-chip-text')].filter(text => text.scrollWidth > text.clientWidth).map(text => text.textContent)})
        """)
      XCTAssertEqual(bar["clipped"] as? [String], [], "\(size.name): status bar chip labels are not cut off: \(bar)")
      XCTAssertNotNil((bar["summary"] as? String)?.range(of: #"^[0-9,]+ requests?\b"#, options: .regularExpression),
        "\(size.name): the request count reads as words: \(bar)")
      try await assertLayout(ui, ".statusbar", "\(size.name) status bar")
      try await ui.screenshot("status-bar-\(size.name)")
      // The gap chip opens from the keyboard, Tab enters its panel, and
      // Escape closes it and returns to the chip.
      let chip = "#gap-status .ev-chip"
      _ = try await ui.value("(document.querySelector('\(chip)').focus(), true)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('\(chip)').getAttribute('aria-expanded') === 'true'", "\(size.name): Enter did not open the gap chip")
      let breakdown = try await ui.value("document.querySelector('#gap-status .ev-panel').textContent") as? String ?? ""
      for reason in expected.namedGapReasons {
        XCTAssertTrue(breakdown.contains(reason), "\(size.name): the gap breakdown names \(reason): \(breakdown)")
      }
      XCTAssertFalse(breakdown.contains("Queue drops"), "\(size.name): \(breakdown)")
      let rows = try await ui.value("""
        [...document.querySelectorAll('#gap-status .ev-panel-line')].map(line => line.textContent).join(' | ')
        """) as? String ?? ""
      XCTAssertEqual(rows, "Reported lost · network1 | Sampling budgets · vm\(expected.namedGapReasons.count)",
        "\(size.name): one row per class, loss before limits")
      try await assertFullyVisible(ui, "#gap-status .ev-panel", "\(size.name) status gap breakdown")
      try await assertInert(ui, "\(size.name) status gap breakdown")
      try await ui.park()
      try await ui.waitUntil("document.querySelector('.ev-tip')?.hidden ?? true", "\(size.name): a hover tooltip stayed over the gap breakdown")
      try await ui.screenshot("status-gap-breakdown-\(size.name)")
      try await lightScreenshot(ui, "status-gap-breakdown", size.name, scope: "#gap-status .ev-panel")
      try await ui.tab()
      let inside = try await ui.value("document.querySelector('#gap-status .ev-panel').contains(document.activeElement)") as? Bool
      XCTAssertEqual(inside, true, "\(size.name): Tab moves from the chip into its panel")
      // Tab lands on a reason chip, whose focus tooltip takes the first
      // Escape; the second closes the panel and returns to the chip.
      try await ui.key(53, "\u{1b}")
      let layered = try await ui.json("({tip: document.querySelector('.ev-tip')?.hidden ?? true, expanded: document.querySelector('\(chip)').getAttribute('aria-expanded')})")
      XCTAssertEqual(layered["tip"] as? Bool, true, "\(size.name): the first Escape hides the reason tooltip: \(layered)")
      XCTAssertEqual(layered["expanded"] as? String, "true", "\(size.name): the first Escape leaves the panel open: \(layered)")
      try await ui.key(53, "\u{1b}")
      let closed = try await ui.json("({expanded: document.querySelector('\(chip)').getAttribute('aria-expanded'), focused: document.activeElement === document.querySelector('\(chip)')})")
      XCTAssertEqual(closed["expanded"] as? String, "false", "\(size.name): Escape closes the gap breakdown: \(closed)")
      XCTAssertEqual(closed["focused"] as? Bool, true, "\(size.name): Escape returns focus to the chip: \(closed)")
      let traffic = try await ui.value("(notice => notice.hidden ? '' : notice.textContent)(document.querySelector('#network-notice'))") as? String ?? ""
      XCTAssertFalse(traffic.contains("queue"), "\(size.name): Traffic reports no queue loss: \(traffic)")
      XCTAssertFalse(traffic.contains("native_"), "\(size.name): vm reasons stay out of Traffic: \(traffic)")
      // The network loss makes Traffic's line a loss line; its dot and wash say so.
      let trafficLine = try await ui.json("(notice => ({lead: notice.querySelector('.ev-notice-lead')?.textContent, tone: notice.dataset.tone}))(document.querySelector('#network-notice'))")
      XCTAssertEqual(trafficLine["lead"] as? String, "Incomplete capture", "\(size.name): \(trafficLine)")
      XCTAssertEqual(trafficLine["tone"] as? String, "loss", "\(size.name): \(trafficLine)")

      try await show(ui, "signals")
      let signal = try await ui.json("({kind: document.querySelector('#signal-notice').dataset.kind, text: document.querySelector('#signal-notice').textContent})")
      XCTAssertNotEqual(signal["kind"] as? String, "partial", "\(size.name): a vm budget leaves fingerprint coverage complete: \(signal)")
      XCTAssertFalse((signal["text"] as? String ?? "").contains("queue drop"), "\(size.name): \(signal)")

      try await show(ui, "vm")
      try await ui.waitUntil("!document.querySelector('#vm-notice').hidden", "VM capture limits did not render")
      let vm = try await ui.json("""
        ({kind: document.querySelector('#vm-notice').dataset.kind, tone: document.querySelector('#vm-notice').dataset.tone,
          lead: document.querySelector('#vm-notice .ev-notice-lead')?.textContent,
          chips: [...document.querySelectorAll('#vm-notice .ev-notice-chips .ev-chip')].map(chip => chip.textContent)})
        """)
      XCTAssertEqual(vm["kind"] as? String, "gap", "\(size.name): budgets mark VM coverage incomplete: \(vm)")
      XCTAssertEqual(vm["lead"] as? String, "Capture limits", "\(size.name): budgets are limits, not loss: \(vm)")
      XCTAssertEqual(vm["tone"] as? String, "limit", "\(size.name): \(vm)")
      XCTAssertEqual(vm["chips"] as? [String], [budgets], "\(size.name): one chip per class: \(vm)")
      try await assertFullyVisible(ui, "#vm-notice", "\(size.name) VM capture limits")
      // Never a fixed-height scroll box: the notice grows with its chips, so no line is cut off.
      let box = try await ui.json("""
        (notice => { const style = getComputedStyle(notice), rect = notice.getBoundingClientRect();
          const chips = notice.querySelector('.ev-notice-chips').getBoundingClientRect();
          return {maxHeight: style.maxHeight, overflow: style.overflowY, scrolls: notice.scrollHeight > notice.clientHeight + 1,
            inside: chips.top >= rect.top - 0.5 && chips.bottom <= rect.bottom + 0.5}; })(document.querySelector('#vm-notice'))
        """)
      XCTAssertEqual(box["maxHeight"] as? String, "none", "\(size.name): the VM notice has no height cap: \(box)")
      XCTAssertEqual(box["overflow"] as? String, "visible", "\(size.name): the VM notice is not a scroll box: \(box)")
      XCTAssertEqual(box["scrolls"] as? Bool, false, "\(size.name): nothing in the VM notice scrolls out of view: \(box)")
      XCTAssertEqual(box["inside"] as? Bool, true, "\(size.name): the chip row sits inside the VM notice: \(box)")
      try await assertInert(ui, "\(size.name) VM capture limits")
      try await assertLayout(ui, "#screen-vm", "\(size.name) VM capture limits")
      try await ui.screenshot("vm-capture-limits-\(size.name)")
      try await ui.click("#vm-notice .ev-notice-chips .ev-chip")
      try await ui.waitUntil("document.querySelector('#vm-notice .ev-chip').getAttribute('aria-expanded') === 'true'", "\(size.name): the VM budget chip did not open")
      let reasons = try await ui.value("[...document.querySelectorAll('#vm-notice .ev-panel .ev-reason')].map(reason => reason.dataset.reason).join(' ')") as? String ?? ""
      for reason in expected.namedGapReasons {
        XCTAssertTrue(reasons.contains(reason), "\(size.name): VM Lab names \(reason) as a reason chip: \(reasons)")
      }
      try await assertFullyVisible(ui, "#vm-notice .ev-panel", "\(size.name) VM budget breakdown")
      try await ui.screenshot("vm-capture-limits-open-\(size.name)")
      try await ui.key(53, "\u{1b}")
      // Dismissed, the line stays hidden across polls; the status bar keeps the count.
      try await ui.click("#vm-notice .ev-notice-dismiss")
      try await ui.waitUntil("document.querySelector('#vm-notice').hidden", "\(size.name): the VM notice was not dismissed")
      try await Task.sleep(nanoseconds: 2_500_000_000)
      let dismissed = try await ui.json("({hidden: document.querySelector('#vm-notice').hidden, footer: document.querySelector('#gap-status .ev-chip')?.textContent})")
      XCTAssertEqual(dismissed["hidden"] as? Bool, true, "\(size.name): a dismissed notice stays dismissed: \(dismissed)")
      XCTAssertEqual(dismissed["footer"] as? String, total, "\(size.name): \(dismissed)")
    }
  }

  // VM Lab names the Wasm sample policy the session context reports, and its
  // Reset posts reset_wasm_sample_budgets from the keyboard. This backend is
  // not live, so the page reads a stand-in context and action answer.
  @MainActor
  func test14bWasmSamplingStrip() async throws {
    let policy = "Wasm sampling: br_table and call_indirect · up to 1,024 full records per stream each second · "
      + "64 per function (browser default) · no per-call-site limit"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "vm")
      try await ui.waitUntil("!document.querySelector('#vm-notice').hidden", "\(size.name): VM Lab did not render")
      let unnamed = try await ui.value("document.querySelector('#vm-wasm-sampling').hidden") as? Bool
      XCTAssertEqual(unnamed, true, "\(size.name): a context without wasm_sampling hides the strip")
      // `reset` is the context's reset field; `answer` the action's status and body.
      let stand = { (reset: String, answer: String) in """
        (() => { window.__rebSamplingFetch ??= window.fetch;
          window.fetch = (input, init) => {
            const path = String(input);
            const json = (status, body) => Promise.resolve(new Response(JSON.stringify(body),
              {status, headers: {'Content-Type': 'application/json'}}));
            if (path.startsWith('/api/session/context')) return json(200, {capture_options: {wasm_sampling: {version: 1,
              streams: ['br_table', 'call_indirect'], window_ms: 1000, records_per_window: 1024, samples_per_function: null,
              samples_per_indirect_site: null, function_allow_count: 0, function_deny_count: 0, module_allowlist: false,
              reset: '\(reset)'}}});
            if (path.startsWith('/api/session/actions')) { const [status, body] = \(answer); return json(status, body); }
            return window.__rebSamplingFetch(input, init);
          };
          state.vmWasmSamplingReset = null; state.vmWasmSamplingRead = null; refreshSessionWasmSampling(); return true; })()
        """ }
      _ = try await ui.value(stand("available", "[200, {ok: true, action: 'reset_wasm_sample_budgets', generation: 3}]"))
      try await ui.waitUntil("!document.querySelector('#vm-wasm-sampling').hidden", "\(size.name): the strip did not show the context")
      let named = try await ui.value("document.querySelector('#vm-wasm-sampling-policy').textContent") as? String
      XCTAssertEqual(named, policy, "\(size.name): the strip names the policy")
      // Each part is one unbroken line; the strip wraps only between parts.
      let broken = try await ui.value("""
        [...document.querySelectorAll('#vm-wasm-sampling-policy .vm-wasm-sampling-part')]
          .filter(part => part.getBoundingClientRect().height > parseFloat(getComputedStyle(part).lineHeight) + 1)
          .map(part => part.textContent)
        """) as? [String]
      XCTAssertEqual(broken, [], "\(size.name): policy parts broken across lines")
      // Reset keeps its place whatever the strip says.
      let place = "(box => [Math.round(box.top), Math.round(box.right)])(document.querySelector('#vm-wasm-sampling-reset').getBoundingClientRect())"
      let idle = try await ui.value(place) as? [Int]
      try await assertFullyVisible(ui, "#vm-wasm-sampling", "\(size.name) Wasm sampling")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-reset", "\(size.name) Wasm sampling reset")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling")
      try await ui.screenshot("vm-wasm-sampling-\(size.name)")

      // Tab from the control before Reset, then Space, as a keyboard user would.
      _ = try await ui.value("""
        (() => { const all = [...document.querySelectorAll('button, a[href], input, select, textarea, [tabindex]')]
            .filter(element => !element.disabled && element.tabIndex >= 0 && element.getClientRects().length);
          const at = all.indexOf(document.querySelector('#vm-wasm-sampling-reset'));
          all[at - 1].focus(); return at; })()
        """)
      try await ui.tab()
      let focus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(focus["id"] as? String, "vm-wasm-sampling-reset", "\(size.name): Tab reaches Reset: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): Reset shows keyboard focus: \(focus)")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): Reset has a focus indicator: \(focus)")
      try await ui.screenshot("vm-wasm-sampling-focus-\(size.name)")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'done'", "\(size.name): Space did not reset")
      let done = try await ui.json("""
        ({text: document.querySelector('#vm-wasm-sampling-status').textContent, active: document.activeElement.id})
        """)
      XCTAssertEqual(done["text"] as? String,
        "New sample window requested (reset 3). Renderers open it within about 250 ms; sample indexes keep counting.",
        "\(size.name): the reset names its generation")
      XCTAssertEqual(done["active"] as? String, "vm-wasm-sampling-reset", "\(size.name): focus stays on Reset")
      let answered = try await ui.value(place) as? [Int]
      XCTAssertEqual(answered, idle, "\(size.name): Reset moved when the answer showed")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-status", "\(size.name) Wasm sampling reset answer")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling reset")
      try await ui.screenshot("vm-wasm-sampling-reset-\(size.name)")
      try await lightScreenshot(ui, "vm-wasm-sampling-reset", size.name, scope: "#screen-vm")

      // A refused reset says why in the strip.
      _ = try await ui.value(stand("available", "[409, {ok: false, error: 'No live session is running.'}]"))
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'idle'", "\(size.name): the strip did not reread")
      try await ui.click("#vm-wasm-sampling-reset")
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'failed'", "\(size.name): a refused reset did not show")
      let refusal = try await ui.value("document.querySelector('#vm-wasm-sampling-status').textContent") as? String
      XCTAssertEqual(refusal, "No live session is running.", "\(size.name): the refusal is the backend's")
      let refused = try await ui.value(place) as? [Int]
      XCTAssertEqual(refused, idle, "\(size.name): Reset moved when the refusal showed")
      try await assertFullyVisible(ui, "#vm-wasm-sampling-status", "\(size.name) Wasm sampling refusal")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling refusal")
      try await ui.screenshot("vm-wasm-sampling-failed-\(size.name)")

      // A session without a reset file disables Reset and says so.
      _ = try await ui.value(stand("unavailable", "[500, {}]"))
      try await ui.waitUntil("document.querySelector('#vm-wasm-sampling-status').dataset.kind === 'unavailable'", "\(size.name): no reset did not show")
      let disabled = try await ui.value("document.querySelector('#vm-wasm-sampling-reset').disabled") as? Bool
      XCTAssertEqual(disabled, true, "\(size.name): Reset is disabled without a reset file")
      try await assertFullyVisible(ui, "#vm-wasm-sampling", "\(size.name) Wasm sampling without reset")
      try await assertLayout(ui, "#screen-vm", "\(size.name) Wasm sampling without reset")
      try await assertInert(ui, "\(size.name) Wasm sampling")
      try await ui.screenshot("vm-wasm-sampling-unavailable-\(size.name)")
      _ = try await ui.value("(() => { window.fetch = window.__rebSamplingFetch; delete window.__rebSamplingFetch; return true; })()")
    }
  }

  // The dock follows the selection, lists recorded links only and is keyboard
  // reachable. Long values stay inert text and truncate with an ellipsis.
  @MainActor
  func test24CrossReferencesDock() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "adjacent.trace.test")
      try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "request detail did not open")
      try await ui.key(7, "x")
      try await ui.waitUntil("document.querySelector('#xrefs-counts').textContent.includes(' in')", "cross-references did not load")
      let loaded = try await ui.json("""
        ({counts: document.querySelector('#xrefs-counts').textContent, active: document.activeElement.id,
          open: document.querySelector('#workspace').dataset.xrefsOpen ?? '',
          rows: [...document.querySelectorAll('#xrefs-rows .xrefs-row')].map(row => row.innerText),
          selected: document.querySelector('#xrefs-rows .xrefs-row[aria-selected="true"]')?.innerText ?? ''})
        """)
      XCTAssertEqual(loaded["open"] as? String, "true", "\(size.name): X opens the dock")
      XCTAssertEqual(loaded["active"] as? String, "xrefs-rows", "\(size.name): X moves focus to the list")
      XCTAssertEqual(loaded["counts"] as? String, "1 in · 2 out", "\(size.name): the request's recorded links: \(loaded)")
      let firstRows = loaded["rows"] as? [String] ?? []
      XCTAssertTrue(firstRows.first?.contains("initiator") == true, "\(size.name): the renderer initiator is listed: \(firstRows)")
      try await assertLayout(ui, "#xrefs-dock", "\(size.name) dock")
      // The toggle lives in the title bar so the sidebar rail fits the minimum window.
      try await assertLayout(ui, ".titlebar", "\(size.name) title bar")
      try await assertLayout(ui, ".sidebar", "\(size.name) sidebar beside the dock")
      try await assertInert(ui, "\(size.name) dock")
      try await ui.screenshot("xrefs-dock-\(size.name)")

      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("document.querySelector('#xrefs-rows .xrefs-row[aria-selected=\"true\"]')?.innerText.includes('lifecycle')", "ArrowDown did not reach the next row")
      let identity = try await ui.value("document.querySelector('#xrefs-detail code').textContent") as? String ?? ""
      XCTAssertTrue(identity.contains("session") && identity.contains("seq"), "\(size.name): correlation identifiers stay reachable: \(identity)")

      try await ui.key(44, "/")
      try await ui.waitUntil("document.activeElement.id === 'xrefs-filter'", "/ did not focus the filter")
      try await ui.screenshot("xrefs-filter-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.activeElement.id === 'xrefs-rows'", "Escape did not return to the list")

      try await ui.click("#theme-toggle")
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "light theme did not apply")
      try await assertLayout(ui, "#xrefs-dock", "\(size.name) dock light")
      try await ui.screenshot("xrefs-dock-light-\(size.name)")
      try await ui.click("#theme-toggle")

      try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
      try await ui.waitUntil("document.querySelector('#xrefs-target').textContent.includes('scroll.test')", "the dock did not follow the selection")
      // The list beside the dock keeps its tab filters clear, also with the
      // dock at its widest, where its divider keeps the workspace 540 px. The
      // narrow window lays the dock over the list, so only the normal one
      // checks the list's controls for anything covering them.
      try await assertTrafficScopeClear(ui, "\(size.name) cross-references dock", layout: size.name == "normal")
      if size.name == "normal" {
        try await widestDock(ui, "cross-references dock", divider: "xrefs") { try await ui.screenshot("traffic-xrefs-dock-widest") }
      }

      try await ui.click("#xrefs-close")
      try await ui.waitUntil("document.querySelector('#xrefs-dock').hidden && !document.querySelector('#workspace').dataset.xrefsOpen", "the dock did not close")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) traffic after dock")
    }
  }

  // The Console, Cross-references and Agent dividers sit in the gap between
  // the workspace panels (#585). Each moves its pane by pointer and keyboard
  // and stops at the minimums, where every screen still lays out. A dock's
  // divider runs beside the open Console and moves it too. The smallest
  // window leaves the Console no room to move; a narrow window lays a dock
  // over the workspace edge, with no divider, above the Console's. Wider than
  // 1520 px, Traffic beside a dock at its widest stacks its inspector.
  @MainActor
  func test47WorkspaceDividers() async throws {
    for size in windowSizes + [("wide", 1600, 900)] {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("!document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not open")
      if size.name == "narrow" {
        // The default Console leaves the workspace its minimum already.
        try await ui.waitUntil("Math.abs(document.querySelector('#workspace > .main').getBoundingClientRect().height - 246) < 1 && document.querySelector('#pane-divider-native-console').hidden",
          "narrow: the Console's split has no room and no divider")
        try await assertScreensLayOut(ui, consoleScreens, "narrow beside the default Console")
        try await ui.resize(width: size.width, height: 640)
      }
      try await assertWorkspaceDivider(ui, "native-console", beside: "#native-console-panel", minimums: (246, 240),
        "\(size.name) Console divider", shot: "workspace-divider-console-\(size.name)")
      try await dragWorkspaceDivider(ui, "native-console", toWorkspace: true, "\(size.name) Console at its tallest")
      try await ui.waitUntil("Math.abs(document.querySelector('#workspace > .main').getBoundingClientRect().height - 246) < 1", "\(size.name): the Console did not take its tallest height")
      try await assertScreensLayOut(ui, consoleScreens, "\(size.name) beside the tallest Console")
      _ = try await ui.value("(document.querySelector('#pane-divider-native-console').focus(), 1)")
      try await ui.key(115, "\u{F729}")
      if size.name == "narrow" {
        try await ui.click("#xrefs-toggle")
        try await ui.waitUntil("!document.querySelector('#xrefs-dock').hidden", "narrow: the dock did not open")
        let overlay = try await ui.json("""
          (() => { const bar = document.querySelector('#pane-divider-native-console').getBoundingClientRect(), dock = document.querySelector('#xrefs-dock').getBoundingClientRect();
            const hit = document.elementFromPoint((dock.left + dock.right) / 2, bar.top + bar.height / 2);
            return {divider: document.querySelector('#pane-divider-xrefs').hidden, covered: Boolean(hit?.closest('#xrefs-dock'))}; })()
          """)
        XCTAssertEqual(overlay["divider"] as? Bool, true, "narrow: a dock laid over the workspace has no divider: \(overlay)")
        XCTAssertEqual(overlay["covered"] as? Bool, true, "narrow: the dock covers the Console divider under it: \(overlay)")
        try await ui.screenshot("workspace-divider-overlay-narrow")
        try await ui.click("#xrefs-toggle")
      } else {
        for (toggle, dock, divider, minimum) in [("#xrefs-toggle", "#xrefs-dock", "xrefs", 260.0), ("#agent-toggle", "#agent-dock", "agent", 300.0)] {
          try await ui.click(toggle)
          try await ui.waitUntil("!document.querySelector('\(dock)').hidden", "\(size.name): \(dock) did not open")
          try await assertWorkspaceDivider(ui, divider, beside: dock, minimums: (540, minimum),
            "\(size.name) \(divider) divider", shot: "workspace-divider-\(divider)-\(size.name)")
          // The dock's divider runs beside the Console, and a drag moves the
          // Console's divider with the workspace edge.
          try await dragWorkspaceDivider(ui, divider, toWorkspace: true, "\(size.name) \(divider) beside the Console")
          let beside = try await ui.json("""
            (() => { const d = document.querySelector('#pane-divider-\(divider)').getBoundingClientRect(), dock = document.querySelector('\(dock)').getBoundingClientRect();
              const bar = document.querySelector('#pane-divider-native-console').getBoundingClientRect(), main = document.querySelector('#workspace > .main').getBoundingClientRect();
              return {dividerBottom: d.bottom, dockBottom: dock.bottom, consoleRight: bar.right, mainRight: main.right}; })()
            """)
          XCTAssertEqual(beside["dividerBottom"] as? Double ?? 0, beside["dockBottom"] as? Double ?? 1, accuracy: 1, "\(size.name): the \(divider) divider runs beside the Console: \(beside)")
          XCTAssertEqual(beside["consoleRight"] as? Double ?? 0, beside["mainRight"] as? Double ?? 1, accuracy: 1, "\(size.name): the Console divider follows the dock: \(beside)")
          if divider == "xrefs" {
            try await ui.click("#native-console-toggle")
            try await ui.waitUntil("document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not close beside the dock")
            try await assertScreensLayOut(ui, dockScreens, "\(size.name) beside the widest dock")
            try await assertTrafficStackedBesideDock(ui, "\(size.name) beside the widest dock")
            try await ui.click("#native-console-toggle")
            try await ui.waitUntil("!document.querySelector('#native-console-panel').hidden", "\(size.name): the Console did not open again")
          }
          _ = try await ui.value("(document.querySelector('#pane-divider-\(divider)').focus(), 1)")
          try await ui.key(115, "\u{F729}")
          try await ui.click(toggle)
          try await ui.waitUntil("document.querySelector('\(dock)').hidden && document.querySelector('#pane-divider-\(divider)').hidden", "\(size.name): \(dock) did not close")
        }
      }
      try await ui.click("#native-console-toggle")
      try await ui.waitUntil("document.querySelector('#native-console-panel').hidden && document.querySelector('#pane-divider-native-console').hidden", "\(size.name): the Console did not close")
      let saved = try await ui.value("Object.keys(JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}')).filter(key => ['native-console', 'xrefs', 'agent'].includes(key)).join()") as? String ?? "?"
      XCTAssertEqual(saved, "", "\(size.name): no workspace split stays saved for later tests")
    }
  }

  // Screens checked at the workspace minimums. Beside the Console, VM and
  // Collection (#594), Flow and Evidence already clip at the default Console
  // height of a 1180x679 window, so they are left out there. Analyst with a
  // saved file, which earlier tests leave, clips its run cards in a 1180x679
  // window with neither open, so it is left out of both.
  private let consoleScreens = ["traffic", "sources", "signals", "backend", "tools"]
  private let dockScreens = ["traffic", "sources", "vm", "signals", "backtrace", "backend", "api-collection", "tools"]

  // Each screen lays out in the workspace as it stands, as assertLayout
  // judges it, then Traffic is shown again. The Flow graph's tools float over
  // its canvas by design (flow_graph.css), so meeting that canvas is no defect.
  @MainActor
  private func assertScreensLayOut(_ ui: Harness, _ screens: [String], _ context: String,
                                   file: StaticString = #filePath, line: UInt = #line) async throws {
    for screen in screens {
      try await show(ui, screen)
      try await ui.settle()
      let layout = try await ui.json("__rebUiProbe.layoutIssues('#workspace > .main')")
      let issues = (layout["issues"] as? [String] ?? ["probe failed"]).filter { issue in
        !(issue.contains("canvas \"Flow graph of every recorded stack\"") && (issue.hasPrefix("overlap: ") || issue.hasPrefix("covered: canvas ")))
      }
      XCTAssertGreaterThan(layout["inView"] as? Int ?? 0, 0, "\(context) \(screen): no visible controls", file: file, line: line)
      XCTAssertEqual(issues, [], "\(context) \(screen): layout defects in the workspace", file: file, line: line)
      let clipped = try await ui.value("__rebUiProbe.clippedText('#workspace > .main')") as? [String] ?? ["probe failed"]
      XCTAssertEqual(clipped, [], "\(context) \(screen): clipped text in the workspace", file: file, line: line)
    }
    try await show(ui, "traffic")
  }

  // Beside a dock at its widest, Traffic stacks the inspector under the list
  // at any window width: side by side, the inspector would get no width. The
  // screen's container query leaves overlays fixed to the window where they are.
  @MainActor
  private func assertTrafficStackedBesideDock(_ ui: Harness, _ context: String) async throws {
    try await ui.click("#screen-traffic .request-row", containing: "scroll.test")
    try await ui.waitUntil("!document.querySelector('#screen-traffic .detail-pane').hidden", "\(context): request detail did not open")
    try await ui.settle()
    let split = try await ui.json("""
      (() => { const grid = document.querySelector('#screen-traffic .traffic-grid'), list = grid.querySelector('.request-pane').getBoundingClientRect();
        const detail = grid.querySelector('.detail-pane').getBoundingClientRect(), probe = document.createElement('div');
        probe.style.cssText = 'position: fixed; left: 0; top: 0; width: 1px; height: 1px'; grid.querySelector('.request-pane').append(probe);
        const fixed = probe.getBoundingClientRect(); probe.remove();
        return {stacked: detail.top >= list.bottom - 1, listWidth: list.width, detailWidth: detail.width, fixed: [fixed.left, fixed.top],
          rows: !document.querySelector('#pane-divider-traffic').hidden, columns: !document.querySelector('#pane-divider-traffic-columns').hidden}; })()
      """)
    print("RENDERED_UI_TRAFFIC_BESIDE_DOCK \(context) \(split)")
    XCTAssertEqual(split["stacked"] as? Bool, true, "\(context): the inspector sits under the list: \(split)")
    XCTAssertEqual(split["detailWidth"] as? Double ?? 0, split["listWidth"] as? Double ?? 1, accuracy: 1, "\(context): the inspector takes the list's width: \(split)")
    XCTAssertEqual(split["rows"] as? Bool, true, "\(context): the stacked split has its row divider: \(split)")
    XCTAssertEqual(split["columns"] as? Bool, false, "\(context): no column divider is left: \(split)")
    XCTAssertEqual(split["fixed"] as? [Double] ?? [], [0, 0], "\(context): an overlay fixed to the window stays there: \(split)")
    try await assertLayout(ui, "#screen-traffic", "\(context) traffic detail")
    try await ui.screenshot("workspace-divider-traffic-\(context.replacingOccurrences(of: " ", with: "-"))")
  }

  @MainActor
  func test5KeyboardFocusOrder() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      // Start from the first sidebar entry so the order is deterministic.
      try await ui.click(".primary-nav .nav-button[data-screen='traffic']")
      var stops: [[String: Any]] = []
      for _ in 0..<30 {
        try await ui.tab()
        stops.append(try await ui.json("__rebUiProbe.focusState()"))
      }
      let names = stops.map { $0["element"] as? String ?? "?" }
      print("RENDERED_UI_FOCUS \(size.name) \(names)")
      XCTAssertTrue(names.first?.contains("Sources") == true, "\(size.name): Tab follows the sidebar order: \(names.prefix(6))")
      for (index, stop) in stops.enumerated() {
        let name = stop["element"] as? String ?? "?"
        XCTAssertNotEqual(name, "none", "\(size.name): Tab \(index + 1) lost focus")
        XCTAssertEqual(stop["focusVisible"] as? Bool, true, "\(size.name): \(name) matches :focus-visible")
        XCTAssertNotEqual(stop["indicator"] as? String, "none", "\(size.name): \(name) shows a focus indicator")
        XCTAssertEqual(stop["inViewport"] as? Bool, true, "\(size.name): \(name) is scrolled into view")
      }
      try await ui.screenshot("keyboard-focus-\(size.name)")
      let forward = names.last
      try await ui.tab(shift: true)
      let back = try await ui.json("__rebUiProbe.focusState()")["element"] as? String
      XCTAssertEqual(back, names[names.count - 2], "\(size.name): Shift+Tab reverses from \(forward ?? "?")")
    }
  }

  @MainActor
  func test6RemovedFeaturesAreAbsent() async throws {
    let ui = try await prepare(windowSizes[0])
    for screen in ["traffic", "api-collection", "sources", "vm", "signals"] {
      try await show(ui, screen)
      if screen == "sources" {
        // The debugger sidebar is open so its sections are read too.
        try await ui.click("#source-debugger-toggle")
        try await ui.waitUntil("Boolean(document.querySelector('#debugger-sidebar [data-debugger-native=\"availability\"]'))", "the debugger sidebar did not read its state")
      }
      // The pausing words have a native meaning only inside the debugger
      // sidebar: the statement of the availability get_native_debugger
      // reports, read here and compared, and sections registered as native
      // pausing ones. Inside those two markers only the paused-state words are
      // left out of the text; every other removed phrase still fails there, and
      // a marker anywhere else is a failure. While the backend reports the
      // debugger unsupported or the sidebar's last read is not ready, every
      // control in a native pausing section is a really disabled form control.
      let read = try await ui.json("""
        (async () => {
          const root = document.querySelector('#screen-\(screen)');
          const exempt = '#debugger-sidebar [data-debugger-native="availability"], #debugger-sidebar [data-debugger-native="pausing"]';
          const statement = root.querySelector('#debugger-sidebar [data-debugger-native="availability"]');
          const allowed = new Set(document.querySelectorAll(exempt));
          const stray = [...document.querySelectorAll('[data-debugger-native]')].filter(node => !allowed.has(node)).map(node => node.outerHTML.slice(0, 80));
          const native = [...root.querySelectorAll(exempt)];
          const pausedFree = text => text.replace(/breakpoint|paused frame|call stack|step over|step into|resume/gi, ' ');
          const nativeText = native.map(node => pausedFree(node.innerText)).join(' ');
          native.forEach(node => { node.hidden = true; });
          const text = `${root.innerText} ${nativeText}`;
          native.forEach(node => { node.hidden = false; });
          const reported = statement ? (await (await fetch('/api/native-debugger', {cache: 'no-store'})).json()).availability : null;
          const controls = 'button, input, select, textarea, a[href], details, summary, [tabindex], [role]:not([role="presentation"]):not([role="none"]), [contenteditable]:not([contenteditable="false"])';
          const disabled = control => ['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA'].includes(control.tagName) && control.matches(':disabled');
          const enabled = [...root.querySelectorAll('#debugger-sidebar .debugger-section[data-debugger-native="pausing"] > .debugger-section-body')]
            .flatMap(body => [...body.querySelectorAll(controls)]).filter(control => !disabled(control)).map(control => control.innerText || control.tagName);
          const ready = document.querySelector('#debugger-sidebar')?.dataset.state === 'ready';
          return {text, stray, statement: statement?.dataset.availability ?? null, reported, enabled, ready,
            controls: statement ? statement.querySelectorAll('button, input, select, textarea, a, summary, [tabindex]').length : 0};
        })()
        """)
      XCTAssertEqual(read["stray"] as? [String], [], "\(screen): native debugger markers appear only inside the sidebar, with a known value")
      let text = read["text"] as? String ?? ""
      for phrase in removedFeaturePhrases {
        XCTAssertFalse(text.contains(phrase), "\(screen) still offers removed CDP feature text: \(phrase)")
      }
      if screen == "sources" {
        XCTAssertEqual(read["statement"] as? String, read["reported"] as? String, "the pausing state is the reported availability: \(read)")
        XCTAssertEqual(read["controls"] as? Int, 0, "the pausing state offers no control")
        if read["reported"] as? String != "available" || read["ready"] as? Bool != true {
          XCTAssertEqual(read["enabled"] as? [String], [], "no pausing control is enabled while the debugger is unsupported or unread")
        }
        // Docked, the sidebar narrows the editor and Debugger may move into More.
        try await ui.click("#debugger-sidebar .debugger-sidebar-close")
      }
    }
    for id in ["websocket-inspector", "runtime-hook-traffic", "request-memory-pivot", "screen-memory", "screen-experiments",
      "open-api-catalog", "api-catalog", "passive-security", "traffic-capture-export", "request-search-scope",
      "inspector-tab-compare", "traffic-comparison",
      "screen-field-provenance", "decoder-field-origin"] {
      let count = try await ui.value("document.querySelectorAll('#\(id)').length") as? Int ?? -1
      XCTAssertEqual(count, 0, "#\(id) must be removed, not hidden")
    }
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
        document.querySelector('#debugger-sidebar .debugger-status-state')?.textContent === 'Live' &&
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
      let tabs = try await ui.value("[...document.querySelectorAll('#screen-traffic .inspector-tab')].map(tab => tab.innerText.trim()).join('|')") as? String ?? ""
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
      let hiddenTabs = try await ui.value("(() => { const box = document.querySelector('#screen-traffic .inspector-tabs').getBoundingClientRect(); return [...document.querySelectorAll('#screen-traffic .inspector-tab')].filter(tab => { const rect = tab.getBoundingClientRect(); return rect.left < box.left || rect.right > box.right + 1 || rect.bottom > box.bottom + 1; }).map(tab => tab.innerText.trim()).join('|'); })()") as? String ?? "unknown"
      XCTAssertEqual(hiddenTabs, "", "\(size.name): every inspector tab is inside the strip")
      try await assertLayout(ui, "#screen-traffic .detail-pane", "\(size.name) traffic general")
      try await ui.screenshot("traffic-general-\(size.name)")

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
      XCTAssertEqual((log?["_reb"] as? [String: Any])?["complete"] as? Bool, true, "\(size.name): \(String(describing: log?["_reb"]))")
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
      XCTAssertTrue((state["footer"] as? String ?? "").contains("2\u{00a0}service worker requests no page caused not recorded"),
                    "\(size.name): the footer names the counted no-page requests: \(state)")
      XCTAssertEqual(state["unresolvedHidden"] as? Bool, true, "\(size.name): the linked row is no capture error")
      try await assertLayout(ui, "#screen-traffic", "\(size.name) service worker registrant")
      try await ui.screenshot("traffic-registrant-\(size.name)")
    }
  }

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
      try await ui.click("#inspector-tab-general")
    }
  }

  // The Graph pane draws the session's stacks from paged answers and keeps
  // its words whole: the heading's title, count and state, and the footer's
  // stack count, are never cut. A card lights its stacks once they are read,
  // V draws their lineage alone, Fit reaches the whole session, and Details
  // lists every caller and callee. With REB_RENDERED_UI_FLOW_STORES the same
  // pane also opens that large session from its own backend.
  @MainActor
  func test45FlowGraphPane() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      // The worker's request is in the session that holds the stacks.
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: expected.workerStackHost)
      try await show(ui, "backtrace")
      try await flowGraphPane(ui, size.name, ready: 60)
    }
    guard let large = ProcessInfo.processInfo.environment["REB_RENDERED_UI_FLOW_URL"].flatMap(URL.init(string:)) else { return }
    let ui = try await prepare(windowSizes[0])
    let harnessPage = try XCTUnwrap(ui.webView.url)
    try await ui.load(large)
    try await ui.activate()
    // A lag monitor from the first frame: the longest the page went without
    // running a task while the pane read, folded and drew the session.
    _ = try await ui.value("""
      (() => { window.__rebFlowLag = {max: 0, started: performance.now()}; let last = performance.now();
        const tick = () => { const now = performance.now(); window.__rebFlowLag.max = Math.max(window.__rebFlowLag.max, now - last); last = now; window.__rebFlowLag.timer = setTimeout(tick, 16); };
        tick(); return true; })()
      """)
    // Flow takes its session from the captured requests, so the list is
    // read first.
    try await show(ui, "traffic")
    try await ui.waitUntil("document.querySelector('#screen-traffic .request-row') !== null", timeout: 600, "large: the session's requests were not listed")
    // Each state the pane passes through, timed from Flow being shown.
    _ = try await ui.value("""
      (() => { const host = document.querySelector('#flow-graph-host'), box = host.querySelector('.flow-graph-state'), started = performance.now();
        const phases = window.__rebFlowPhases = [];
        const note = () => { const phase = `${host.dataset.state}: ${box.hidden ? '' : box.querySelector('strong')?.textContent ?? ''}`;
          if (phases.at(-1)?.phase !== phase) phases.push({phase, at: Math.round(performance.now() - started) / 1000}); };
        new MutationObserver(note).observe(host, {attributes: true, attributeFilter: ['data-state'], subtree: false});
        new MutationObserver(note).observe(box, {childList: true, subtree: true, characterData: true, attributes: true});
        // WebKit slows a page whose window is hidden or in the background.
        const mark = phase => phases.push({phase, at: Math.round(performance.now() - started) / 1000});
        document.addEventListener('visibilitychange', () => mark(`page ${document.visibilityState}`));
        window.addEventListener('blur', () => mark('window blurred'));
        window.addEventListener('focus', () => mark('window focused'));
        note(); return true; })()
      """)
    let reportPhases: () async throws -> Void = {
      let phases = try await ui.value("window.__rebFlowPhases.map(item => `${item.phase} at ${item.at} s`).join(' → ')") as? String ?? ""
      print("RENDERED_UI_FLOW large phases: \(phases)")
    }
    try await show(ui, "backtrace")
    do { try await flowGraphPane(ui, "large", ready: 1800) } catch { try? await reportPhases(); throw error }
    try await reportPhases()
    let lag = try await ui.json("({max: Math.round(window.__rebFlowLag.max), seconds: Math.round(performance.now() - window.__rebFlowLag.started) / 1000})")
    print("RENDERED_UI_FLOW large session: longest task gap \(lag["max"] ?? "?") ms over \(lag["seconds"] ?? "?") s")
    // Triskel in the background: Cancel stops a run in progress and offers
    // the realms it left; asked, Triskel counts its seconds beside Cancel
    // over the layered drawing, and Cancel stops it and offers it again.
    let triskel = "document.querySelector('#flow-graph-host .flow-graph-triskel')"
    let elapsed = "document.querySelector('#flow-graph-host .flow-graph-engine-run')"
    let engine = "document.querySelector('#flow-graph-host .flow-graph-engine')"
    try await ui.waitUntil("!\(triskel).hidden || (\(elapsed).hidden && !/waiting/.test(\(engine).title))", timeout: 600, "large: Triskel's state was not shown")
    if try await ui.value("!\(triskel).hidden && \(triskel).textContent === 'Cancel'") as? Bool == true {
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("\(elapsed).hidden && !/waiting/.test(\(engine).title)", timeout: 60, "large: Cancel did not stop the unasked realms")
    }
    if try await ui.value("!\(triskel).hidden && \(triskel).textContent === 'Lay out with Triskel'") as? Bool == true {
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("\(triskel).textContent === 'Cancel' && /^Laying out with Triskel · \\d+ s$/.test(\(elapsed).textContent) && document.querySelector('#flow-graph-host .flow-graph-state').hidden",
        timeout: 60, "large: Lay out with Triskel did not run Triskel over the drawing")
      try await assertLayout(ui, "#flow-graph-host .flow-graph-status", "large Graph status while Triskel runs")
      try await ui.screenshot("flow-graph-triskel-large")
      try await ui.click("#flow-graph-host .flow-graph-triskel")
      try await ui.waitUntil("!\(triskel).hidden && \(triskel).textContent === 'Lay out with Triskel' && \(elapsed).hidden && /Triskel was stopped/.test(\(engine).title)",
        timeout: 60, "large: Cancel did not stop Triskel")
      print("RENDERED_UI_FLOW large: Lay out with Triskel ran over the drawing and Cancel stopped it")
    } else {
      print("RENDERED_UI_FLOW large: Triskel laid out every realm unasked")
    }
    // The narrow window shows one pane at a time; the heading keeps its
    // whole text with the large session's counts there too.
    try await ui.resize(width: windowSizes[1].width, height: windowSizes[1].height)
    if try await ui.value("document.querySelector('#flow-pane-graph').dataset.shown !== 'true'") as? Bool == true {
      try await ui.click("#flow-tab-graph")
    }
    try await ui.waitUntil("document.querySelector('#flow-graph-host').dataset.state === 'ready'", timeout: 60, "large narrow: the Graph pane did not draw")
    try await assertFlowHeading(ui, "large narrow")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-tools", "large narrow Graph tools")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-status", "large narrow Graph status")
    try await ui.screenshot("flow-graph-narrow-large")
    try await ui.load(harnessPage)
  }

  // Every part of the Flow graph heading shows its whole text, whatever the
  // tools and an open Details drawer take, and its counts are grouped; the
  // tools wrap left of the drawer rather than run under it.
  @MainActor
  private func assertFlowHeading(_ ui: Harness, _ name: String, file: StaticString = #filePath, line: UInt = #line) async throws {
    try await ui.settle()
    let heading = try await ui.json("""
      (() => { const graph = document.querySelector('#flow-graph-host'), parts = [...graph.querySelectorAll('.flow-graph-heading > *')];
        const tools = graph.querySelector('.flow-graph-tools').getBoundingClientRect(), box = graph.querySelector('.flow-graph-heading').getBoundingClientRect();
        const drawer = graph.querySelector('.flow-graph-inspector'), edge = drawer && !drawer.hidden ? drawer.getBoundingClientRect().left : Infinity;
        return {cut: parts.filter(part => part.textContent && part.scrollWidth > part.clientWidth + 0.5).map(part => part.textContent),
          text: parts.map(part => part.textContent).join(' '), overlap: !(tools.top >= box.bottom || tools.left >= box.right),
          underDrawer: box.right > edge + 0.5, toolsUnderDrawer: tools.right > edge + 0.5}; })()
      """)
    print("RENDERED_UI_FLOW \(name) heading: \(heading["text"] ?? "?")")
    XCTAssertEqual(heading["cut"] as? [String], [], "\(name): the heading is cut: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["overlap"] as? Bool, false, "\(name): the tools cover the heading: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["underDrawer"] as? Bool, false, "\(name): Details covers the heading: \(heading)", file: file, line: line)
    XCTAssertEqual(heading["toolsUnderDrawer"] as? Bool, false, "\(name): Details covers the tools: \(heading)", file: file, line: line)
    let text = heading["text"] as? String ?? ""
    XCTAssertTrue(text.contains("stack"), "\(name): the heading names the stacks: \(heading)", file: file, line: line)
    XCTAssertNil(text.range(of: #"\d{4}"#, options: .regularExpression), "\(name): a heading count is not grouped: \(heading)", file: file, line: line)
  }

  @MainActor
  private func flowGraphPane(_ ui: Harness, _ name: String, ready: TimeInterval) async throws {
    // One pane at a time in a narrow window: the Graph is the first.
    if try await ui.value("document.querySelector('#flow-pane-graph').dataset.shown !== 'true'") as? Bool == true {
      try await ui.click("#flow-tab-graph")
    }
    let started = Date()
    try await ui.waitUntil("['ready', 'empty', 'error', 'unavailable'].includes(document.querySelector('#flow-graph-host').dataset.state)",
      timeout: ready, "\(name): the Graph pane did not draw")
    let state = try await ui.json("({state: document.querySelector('#flow-graph-host').dataset.state, text: document.querySelector('#flow-graph-host .flow-graph-state').innerText})")
    XCTAssertEqual(state["state"] as? String, "ready", "\(name): the Graph pane did not draw: \(state)")
    guard state["state"] as? String == "ready" else { return }
    print(String(format: "RENDERED_UI_FLOW %@: drawn in %.1f s", name, Date().timeIntervalSince(started)))
    try await assertFlowHeading(ui, name)
    // An empty timeline is a strip, never a dock of empty space.
    let dock = try await ui.json("""
      ({state: document.querySelector('#flow-timeline').dataset.state ?? '', height: document.querySelector('#flow-pane-timeline').getBoundingClientRect().height,
        shown: document.querySelector('#flow-pane-timeline').dataset.shown})
      """)
    if ["idle", "empty"].contains(dock["state"] as? String ?? ""), dock["shown"] as? String == "true" {
      XCTAssertLessThanOrEqual(dock["height"] as? Double ?? 999, 34, "\(name): an empty timeline keeps only its head: \(dock)")
    }
    // The footer's count stays whole however long the line before it.
    let footerInside: () async throws -> [String: Any] = {
      try await ui.json("""
        (() => { const line = document.querySelector('#flow-graph-host .flow-graph-selection').getBoundingClientRect(),
          count = document.querySelector('#flow-graph-host .flow-graph-selection-count').getBoundingClientRect();
          return {inside: count.left >= line.left - 0.5 && count.right <= line.right + 0.5 && count.width > 0, title: document.querySelector('#flow-graph-host .flow-graph-selection').title}; })()
        """)
    }
    let count = "document.querySelector('#flow-graph-host .flow-graph-selection-count')?.textContent ?? ''"
    _ = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-canvas').focus({focusVisible: true})")
    // A chosen request lights the stacks its record named, read on demand.
    if try await ui.value("document.querySelector('#flow-graph-host .flow-graph-selection-what').textContent.startsWith('Selected request')") as? Bool == true {
      try await ui.waitUntil("/^[\\d,]+ stacks? · [\\d,]+ cards?$/.test(\(count))", timeout: 60, "\(name): the selected request's stacks were not read")
      let footer = try await footerInside()
      XCTAssertEqual(footer["inside"] as? Bool, true, "\(name): the request's counts are cut from the footer: \(footer)")
      try await ui.screenshot("flow-graph-request-\(name)")
      try await ui.key(53, "\u{1B}")
    }
    // A card from the keyboard: its stacks are read on demand.
    try await ui.key(124, "\u{F703}", modifiers: [.function, .numericPad])
    try await ui.waitUntil("/^[\\d,]+ stacks?$/.test(\(count))", timeout: 60, "\(name): the selected card's stacks were not read")
    let footer = try await footerInside()
    XCTAssertEqual(footer["inside"] as? Bool, true, "\(name): the stack count is cut from the footer: \(footer)")
    try await ui.screenshot("flow-graph-selected-\(name)")
    // V draws the lit stacks alone, left to right, and V again returns.
    try await ui.key(9, "v")
    try await ui.waitUntil("document.querySelector('#flow-graph-host').hasAttribute('data-lineage') && document.querySelector('#flow-graph-host .flow-graph-engine').textContent.startsWith('Lineage')",
      timeout: 60, "\(name): V did not draw the lineage")
    try await ui.screenshot("flow-graph-lineage-\(name)")
    try await ui.key(9, "v")
    try await ui.waitUntil("!document.querySelector('#flow-graph-host').hasAttribute('data-lineage')", "\(name): V again did not return to the session")
    // Details lists every caller and callee; nothing is counted as more.
    try await ui.key(34, "i")
    try await ui.waitUntil("!document.querySelector('#flow-graph-host .flow-graph-inspector').hidden", "\(name): I did not open Details")
    let details = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-inspector').innerText") as? String ?? ""
    XCTAssertNil(details.range(of: #"\b\d[\d,]* more\b"#, options: .regularExpression), "\(name): Details counts entries it does not list: \(details)")
    try await assertLayout(ui, "#flow-graph-host .flow-graph-inspector", "\(name) Graph details")
    try await assertFlowHeading(ui, "\(name) with Details")
    try await ui.screenshot("flow-graph-details-\(name)")
    _ = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-canvas').focus({focusVisible: true})")
    try await ui.key(53, "\u{1B}")
    try await ui.key(53, "\u{1B}")
    // Fit shows the whole session: below the box zoom, one block per realm.
    try await ui.key(29, "0")
    try await ui.settle()
    let zoom = try await ui.value("document.querySelector('#flow-graph-host .flow-graph-zoom').textContent") as? String ?? ""
    print("RENDERED_UI_FLOW \(name): Fit at \(zoom)")
    try await ui.screenshot("flow-graph-fit-\(name)")
    // The tools float over the canvas by design; the probe covers them alone.
    try await lightScreenshot(ui, "flow-graph-fit", name, scope: "#flow-graph-host .flow-graph-tools")
    try await assertInert(ui, "\(name) flow graph")
  }

  @MainActor
  func test15BacktraceTimeAdjacentRow() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "traffic")
      try await ui.click("#screen-traffic .request-row", containing: "adjacent.trace.test")
      try await ui.waitUntil(
        "(document.querySelector('#screen-traffic .request-row[aria-selected=\"true\"]')?.innerText ?? '').includes('adjacent.trace.test')",
        "\(size.name): adjacent.trace.test was not selected")
      try await show(ui, "backtrace")
      try await ui.waitUntil("document.querySelectorAll('#backtrace-steps .trace-row').length === 3",
        "\(size.name): the time-adjacent trace did not load")
      let rows = try await ui.value("""
        [...document.querySelectorAll('#backtrace-steps .trace-row')].map(row => ({
          gap: row.parentElement.classList.contains('gap'),
          title: row.querySelector('.step-title')?.textContent ?? '',
          kind: row.querySelector('.step-kind')?.textContent ?? '',
          label: row.querySelector('.trace-link-type')?.textContent ?? '',
          style: row.querySelector('.trace-link-type')?.className ?? ''}))
        """) as? [[String: Any]] ?? []
      XCTAssertEqual(rows.count, 3, "\(size.name): target, gap and adjacency rows: \(rows)")
      guard rows.count == 3 else { continue }
      XCTAssertEqual(rows[0]["kind"] as? String, "Selected request", "\(size.name): \(rows[0])")
      XCTAssertEqual(rows[1]["gap"] as? Bool, true, "\(size.name): the missing-predecessor gap stays in place: \(rows[1])")
      XCTAssertEqual(rows[2]["title"] as? String, "network · request_initiated", "\(size.name): \(rows[2])")
      XCTAssertEqual(rows[2]["kind"] as? String, "Time-adjacent record · no recorded link", "\(size.name): \(rows[2])")
      XCTAssertEqual(rows[2]["label"] as? String, "Time-adjacent only", "\(size.name): \(rows[2])")
      XCTAssertTrue((rows[2]["style"] as? String ?? "").contains("adjacency"), "\(size.name): weaker class styling: \(rows[2])")
      let coverage = try await ui.value("document.querySelector('#coverage-value').textContent") as? String ?? ""
      XCTAssertTrue(coverage.hasPrefix("0% trace coverage"), "\(size.name): proximity does not raise coverage: \(coverage)")
      XCTAssertTrue(coverage.contains("1 time-adjacent record, excluded from coverage"), "\(size.name): \(coverage)")

      // Arrow keys move from the selected request through the gap to the
      // adjacency row, which then owns visible focus and the inspector. WebKit
      // does not focus a button on click; enter the list the way a loaded
      // trace focuses its selected row, with focusVisible so ArrowDown keeps
      // the keyboard ring. Product focus scrolls the row into view.
      _ = try await ui.value("document.querySelector('#backtrace-steps .trace-row').focus({focusVisible:true})")
      for _ in 0..<2 { try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad]) }
      try await assertFullyVisible(ui, "#backtrace-steps .trace-step:last-child .trace-row", "\(size.name) arrow-focused row")
      let focus = try await ui.json("__rebUiProbe.focusState()")
      let selected = try await ui.value("document.activeElement?.closest('.trace-row')?.getAttribute('aria-pressed') ?? ''") as? String
      XCTAssertEqual(selected, "true", "\(size.name): ArrowDown selects the adjacency row: \(focus)")
      XCTAssertEqual(focus["focusVisible"] as? Bool, true, "\(size.name): adjacency row shows keyboard focus: \(focus)")
      XCTAssertNotEqual(focus["indicator"] as? String, "none", "\(size.name): \(focus)")
      let details = try await ui.value("document.querySelector('#trace-step-details').innerText") as? String ?? ""
      XCTAssertTrue(details.contains("Not a predecessor and not value flow"), "\(size.name): inspector names the class: \(details)")
      try await revealAndAssertFullyVisible(ui, "#backtrace-steps .trace-step:last-child .trace-row", "\(size.name) adjacency row")
      // Coverage lives above the steps scroller, so centering the last row
      // cannot scroll it away or cover earlier rows.
      try await assertFullyVisible(ui, "#coverage-value", "\(size.name) coverage line")
      try await assertInert(ui, "\(size.name) flow lineage")
      // The flow graph's tools float over its own canvas by design, so the
      // layout probe covers the Flow head, toolbar and Lineage, and the pane
      // switch where the narrow window shows one pane at a time.
      let scopes = ["#screen-backtrace > .flow-head", "#screen-backtrace > .flow-toolbar", "#flow-pane-lineage"] + (size.name == "narrow" ? ["#flow-tabs"] : [])
      for scope in scopes {
        try await assertLayout(ui, scope, "\(size.name) time-adjacent lineage \(scope)")
      }
      try await ui.screenshot("flow-lineage-time-adjacent-\(size.name)")
    }
  }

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
      let entries = Int((end["count"] as? String ?? "").split(separator: " ").first ?? "") ?? 0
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
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === '1 / \(entries) entries'",
        "\(size.name): search did not find the one undrawn match")
      _ = try await ui.value(frames)
      let found = try await ui.json(window)
      XCTAssertEqual(found["numbers"] as? Int, 1, "\(size.name): search draws only its match: \(found)")
      XCTAssertEqual(found["first"] as? Int, 4242, "\(size.name): search drew the matching message: \(found)")
      try await assertLayout(ui, "#native-console-panel", "\(size.name) Console transcript search")
      try await ui.screenshot("console-transcript-search-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('#native-console-output-count').textContent === '\(entries) entries'",
        "\(size.name): closing search did not restore every entry")
    }
  }
  @MainActor
  private func savedSiteCount(_ ui: Harness) async throws -> Int {
    try await ui.value("fetch('/api/js-invocation-sites', {cache: 'no-store'}).then(response => response.json()).then(set => set.count)") as? Int ?? -1
  }

  @MainActor
  private func clearSavedSites(_ ui: Harness) async throws {
    let status = try await ui.value(
      "fetch('/api/js-invocation-sites/actions', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({action: 'clear', confirm: true})}).then(response => response.status)")
    XCTAssertEqual(status as? Int, 200, "the saved set could not be cleared")
  }

  // Sources saves functions by position and by name, refuses what it cannot
  // name exactly, the capture follows the saved set, and the titlebar says
  // what it tracks.
  @MainActor
  func test18TrackCallsFromSources() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await clearSavedSites(ui)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(expected.invocationArtifactId)\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('Mk().then')", "\(size.name): glue.js did not render")
      try await ui.waitUntil("!document.querySelector('#source-track-calls').disabled", "\(size.name): Track calls stayed disabled on an original JavaScript artifact")
      // The default position is top-level code, which is refused with its reason.
      // Track calls and Go to line are in the toolbar's More menu.
      try await ui.click("#source-more > summary")
      try await ui.click("#source-track-calls")
      try await ui.waitUntil("!document.querySelector('#source-more').open", "\(size.name): the More menu stayed open after an action")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('top-level script code')",
        "\(size.name): top-level code was not refused")
      // A name typed and submitted with the keyboard; two definitions are refused.
      try await ui.click("#invocation-site-name")
      try await ui.type("o.dup")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('2 function definitions bind o.dup')",
        "\(size.name): an ambiguous name was not refused")
      let candidates = try await ui.json(
        "({count: document.querySelectorAll('.invocation-site-candidate').length, contexts: [...document.querySelectorAll('.invocation-site-context')].map(node => node.innerText)})")
      XCTAssertEqual(candidates["count"] as? Int, 2, "\(size.name): both definitions listed: \(candidates)")
      XCTAssertTrue((candidates["contexts"] as? [String] ?? []).contains { $0.contains("<img src=x onerror") }, "\(size.name): captured markup is a context line")
      try await assertInert(ui, "\(size.name) track calls candidates")
      try await assertLayout(ui, "#source-sidebar", "\(size.name) track calls candidates")
      try await revealAndAssertFullyVisible(ui, ".invocation-sites-candidates", "\(size.name) candidate list")
      try await ui.screenshot("sources-track-calls-candidates-\(size.name)")
      // The real binder is saved; the decoys in a string and a comment are not candidates.
      try await ui.click("#invocation-site-name")
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type("window.hsw")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('Saved window.hsw')",
        "\(size.name): window.hsw was not saved")
      let savedStatus = try await ui.value("document.querySelector('#invocation-site-status').innerText") as? String ?? ""
      XCTAssertTrue(savedStatus.contains("This capture tracks a saved function at once"), "\(size.name): saving says this capture tracks it: \(savedStatus)")
      // Line 2 at the awb( call names the then-callback around it.
      try await ui.click("#source-more > summary")
      try await ui.click("#source-goto")
      try await ui.waitUntil("document.activeElement?.id === 'source-window-line'", "\(size.name): Go to line did not focus its line field")
      _ = try await ui.script(
        """
        const line = document.querySelector('#source-window-line'), column = document.querySelector('#source-window-column');
        line.value = '2'; column.value = String(document.querySelector('.source-line[data-line="2"] .source-text').textContent.indexOf('awb') + 1);
        return true;
        """)
      try await ui.click("#source-window button[type=submit]")
      try await ui.waitUntil("document.querySelector('#source-window').hidden", "\(size.name): Go to line stayed open after Go")
      try await ui.click("#source-more > summary")
      try await ui.click("#source-track-calls")
      try await ui.waitUntil("(document.querySelector('#invocation-site-status')?.innerText ?? '').includes('Saved the function at line 2')",
        "\(size.name): the function at the position was not saved")
      let savedCount = try await savedSiteCount(ui)
      XCTAssertEqual(savedCount, 2, "\(size.name): two sites saved")
      try await ui.waitUntil("!document.querySelector('#invocation-tracking').hidden", "\(size.name): the titlebar did not show the saved functions")
      let chip = try await ui.json(
        """
        (() => {
          const chip = document.querySelector('#invocation-tracking'), rect = chip.getBoundingClientRect(), bar = document.querySelector('.titlebar').getBoundingClientRect();
          const others = ['#session-mode', '#session-content', '.brand-name'].map(selector => document.querySelector(selector)).filter(node => node && node.getBoundingClientRect().width > 0);
          const overlaps = others.filter(node => { const other = node.getBoundingClientRect();
            return rect.left < other.right - 1 && other.left < rect.right - 1 && rect.top < other.bottom - 1 && other.top < rect.bottom - 1; }).map(node => __rebUiProbe.describe(node));
          return {text: chip.innerText, inside: rect.left >= bar.left && rect.right <= bar.right && rect.top >= bar.top && rect.bottom <= bar.bottom,
            complete: chip.scrollWidth <= chip.clientWidth + 1, overlaps};
        })()
        """)
      XCTAssertEqual(chip["text"] as? String, "Tracking 2 functions", "\(size.name): chip text: \(chip)")
      // The backend published both sites to the running capture's slot table.
      let session = try await ui.json(
        "fetch('/api/js-invocation-sites', {cache: 'no-store'}).then(response => response.json()).then(set => ({live: set.session.live, count: set.session.count, armed: set.sites.map(site => site.armed_in_capture)}))")
      XCTAssertEqual(session["live"] as? Bool, true, "\(size.name): the capture follows the saved set: \(session)")
      XCTAssertEqual(session["count"] as? Int, 2, "\(size.name): both sites armed: \(session)")
      XCTAssertEqual(session["armed"] as? [Bool], [true, true], "\(size.name): each saved site armed in this capture: \(session)")
      XCTAssertEqual(chip["inside"] as? Bool, true, "\(size.name): the chip leaves the titlebar: \(chip)")
      XCTAssertEqual(chip["complete"] as? Bool, true, "\(size.name): the chip text is truncated: \(chip)")
      XCTAssertEqual(chip["overlaps"] as? [String], [], "\(size.name): the chip overlaps the titlebar")
      try await assertInert(ui, "\(size.name) track calls saved")
      try await assertLayout(ui, "#source-sidebar", "\(size.name) track calls saved")
      try await revealAndAssertFullyVisible(ui, ".invocation-sites-list", "\(size.name) saved list")
      try await ui.screenshot("sources-track-calls-saved-\(size.name)")
    }
  }

  // A one-line source map opens pretty-printed: the gutter numbers formatted
  // lines, a later window keeps its colors, Cmd+F and Ctrl+G reach Find and
  // Go to line, and the status-bar toggle shows the captured line (#433).
  @MainActor
  func test18bMinifiedSourceOpensPrettyPrinted() async throws {
    let expected = try Expectations.load()
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(expected.minifiedArtifactId)\"]")
      let settled = "!/Formatting|coloring/.test(document.querySelector('#source-pretty').innerText + document.querySelector('#source-language').innerText)"
      // A narrow status bar shows only "{ }", so read the toggle's pressed state.
      try await ui.waitUntil("document.querySelector('#source-pretty').getAttribute('aria-pressed') === 'true' && \(settled)", timeout: 30,
        "\(size.name): the one-line source map did not open pretty-printed")
      let first = try await ui.json(
        """
        ({gutters: [...document.querySelectorAll('.source-gutter')].slice(0, 3).map(node => node.textContent),
          title: document.querySelectorAll('.source-gutter')[1].title, keys: document.querySelectorAll('#source-code .syntax-key').length,
          pressed: document.querySelector('#source-pretty').getAttribute('aria-pressed')})
        """)
      XCTAssertEqual(first["gutters"] as? [String], ["1", "2", "3"], "\(size.name): the gutter numbers formatted lines: \(first)")
      XCTAssertTrue((first["title"] as? String ?? "").hasPrefix("Original 1:"), "\(size.name): the gutter tooltip names the original location: \(first)")
      XCTAssertGreaterThan(first["keys"] as? Int ?? 0, 0, "\(size.name): JSON keys are colored: \(first)")
      XCTAssertEqual(first["pressed"] as? String, "true")
      try await assertInert(ui, "\(size.name) pretty-printed source map")
      try await assertLayout(ui, "#screen-sources", "\(size.name) pretty-printed source map")
      try await ui.screenshot("sources-pretty-printed-\(size.name)")
      // Sources reads every byte of a file, so no preview limit is stated above the code.
      let whole = try await ui.json("""
        (() => { const source = state.artifacts.find(item => item.artifact_id === state.selectedArtifactId);
          return {noticeHidden: document.querySelector('#source-limit-notice').hidden, truncated: Boolean(source?.contentTruncated)}; })()
        """)
      XCTAssertEqual(whole["noticeHidden"] as? Bool, true, "\(size.name): a whole source states no preview limit: \(whole)")
      XCTAssertEqual(whole["truncated"] as? Bool, false, "\(size.name): the source is read whole: \(whole)")
      try await ui.click("#source-window-next")
      try await ui.waitUntil("document.querySelector('.source-line[data-line=\"1001\"]') && \(settled) && document.querySelectorAll('#source-code .syntax-string').length > 0",
        "\(size.name): the window after line 1,000 lost its colors")
      let rowHeight = (try await ui.value("document.querySelector('#source-code .source-line').getBoundingClientRect().height") as? NSNumber)?.doubleValue ?? 0
      XCTAssertEqual(rowHeight, 18, "\(size.name): Sources rows use the editor's 18 px line height")
      try await assertLayout(ui, "#screen-sources", "\(size.name) pretty-printed later window")
      try await ui.screenshot("sources-pretty-printed-later-\(size.name)")
      try await ui.key(3, "f", modifiers: [.command])
      try await ui.waitUntil("document.activeElement?.id === 'source-search'", "\(size.name): Cmd+F did not focus Find")
      try await ui.key(5, "g", modifiers: [.control])
      try await ui.waitUntil("!document.querySelector('#source-window').hidden && document.activeElement?.id === 'source-window-line'",
        "\(size.name): Ctrl+G did not open Go to line")
      try await ui.screenshot("sources-go-to-line-\(size.name)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-window').hidden", "\(size.name): Escape did not close Go to line")
      try await ui.click("#source-pretty")
      try await ui.waitUntil("document.querySelector('#source-pretty').getAttribute('aria-pressed') === 'false' && document.querySelectorAll('.source-line').length === 1 && \(settled)",
        "\(size.name): Show original did not show the captured line")
      try await assertLayout(ui, "#screen-sources", "\(size.name) original one-line source map")
      try await ui.screenshot("sources-original-line-\(size.name)")
    }
  }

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

  private func views(_ root: NSView) -> [NSView] { [root] + root.subviews.flatMap(views) }

  private func texts(_ panel: NSWindow) -> [String] {
    views(panel.contentView!).compactMap { ($0 as? NSTextField)?.stringValue }
  }

  private func button(_ panel: NSWindow, _ title: String) -> NSButton? {
    views(panel.contentView!).compactMap { $0 as? NSButton }.first { $0.title == title }
  }

  // Runs an app menu action from the run loop, as AppKit runs a chosen item, so
  // a modal it opens does not block this main-actor test. A backstop ends any
  // modal the test leaves open.
  @MainActor
  private func chooseMenuItem(_ action: String) throws -> Timer {
    let item = NSApp.mainMenu?.items.compactMap(\.submenu).flatMap(\.items).first { $0.action == Selector((action)) }
    let menu = try XCTUnwrap(item?.menu, "the \(action) menu item")
    let index = menu.index(of: try XCTUnwrap(item))
    RunLoop.main.add(Timer(timeInterval: 0, repeats: false) { _ in menu.performActionForItem(at: index) }, forMode: .default)
    let backstop = Timer(timeInterval: 60, repeats: false) { _ in if NSApp.modalWindow != nil { NSApp.abortModal() } }
    RunLoop.main.add(backstop, forMode: .modalPanel)
    return backstop
  }

  @MainActor
  private func waitFor(_ label: String, timeout: TimeInterval = 20, _ condition: () -> Bool) async throws {
    let deadline = Date().addingTimeInterval(timeout)
    while !condition() {
      guard Date() < deadline else { throw HarnessError("Timed out: \(label)") }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
  }

  @MainActor
  private func returnToHarness(_ ui: Harness, _ url: URL) async throws {
    if let sheet = ui.window.attachedSheet { ui.window.endSheet(sheet, returnCode: .abort) }
    if ui.webView.url != url {
      ui.webView.load(URLRequest(url: url))
      try await ui.waitForInitialLoad()
    }
    try await ui.reload(activating: false)
  }

  // The bundled reb:// workspace answers its requests natively. A request the
  // page no longer owns, because the page reloaded while a run that never
  // ends held it, must not be answered: WebKit raises on a reply to a stopped
  // request, which ended the app. A run has no deadline, so stopping its
  // request must terminate the runner and free its slot, and the next run
  // gets its own answer instead of 409.
  @MainActor
  func test21StoppedRequestIsNotAnswered() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let arguments = ProcessInfo.processInfo.arguments
    let store = arguments.firstIndex(of: "--local-analyst").flatMap { arguments.indices.contains($0 + 1) ? arguments[$0 + 1] : nil }
    guard let store, store.contains("reb-rendered-ui-") else {
      throw HarnessError("The bundled workspace must use the harness Analyst store, not Application Support: \(arguments)")
    }
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object' && state.localAnalystLoaded",
      timeout: 30, "the bundled workspace did not load")
    let runner = "fetch('/api/local-analyst/runner', {cache: 'no-store'}).then(response => response.json())"
    let post = "{method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)}"
    // Save a script that never returns, then run it without awaiting its answer.
    let saved = try await ui.json(
      """
      (async () => {
        const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json());
        const files = current.files.map(({content_bytes, created_at_ms, updated_at_ms, ...file}) => file);
        const id = Math.max(0, ...files.map(file => file.id)) + 1, source = 'for (;;) {}';
        let body = {action: 'replace_local_analyst_workspace', expected_generation: current.generation, folders: current.folders,
          files: [...files, {id, folder_id: 1, name: '__stopped-request.js', kind: 'analyst-script', language: 'javascript', content: source},
            {id: id + 1, folder_id: 1, name: '__next-run.js', kind: 'analyst-script', language: 'javascript', content: 'return 1;'}]};
        const library = await fetch('/api/local-analyst/actions', \(post)).then(response => response.json());
        window.__rebRun = {action: 'run_local_analyst_script', protocol_version: 2, run_id: 1, script_id: id,
          library_generation: library.generation, source, variables: {}, evidence: {events: [], artifacts: [], trace_edges: [],
          signal_profiles: [], vm_analysis: null, selected_artifact: null, summary: {}}, confirmed: true, confirmed_sensitive: false};
        body = window.__rebRun;
        fetch('/api/local-analyst/actions', \(post)).catch(() => {});
        return {run: JSON.stringify(window.__rebRun), files: JSON.stringify(files), generation: library.generation};
      })()
      """)
    let run = try XCTUnwrap(saved["run"] as? String)
    try await ui.waitUntil("\(runner).then(state => state.active_run_id === 1)", timeout: 10, "the analyst runner did not start")
    _ = try await ui.script("window.__rebOutgoingDocument = true; return true;")
    ui.webView.reload()
    try await ui.waitUntil("window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not reload")
    // The reload stops the request, which terminates the runner at once.
    try await ui.waitUntil("\(runner).then(state => state.active_run_id === null)", timeout: 10, "stopping the request did not end its run")
    let second = try await ui.json(
      "(async () => { const run = JSON.parse(\(String(reflecting: run))); " +
      "const body = {...run, run_id: 2, script_id: run.script_id + 1, source: 'return 1;'}; " +
      "const response = await fetch('/api/local-analyst/actions', \(post)); return {status: response.status, outcome: (await response.json()).outcome}; })()")
    XCTAssertEqual(second["status"] as? Int, 200, "the next run gets its own answer: \(second)")
    XCTAssertEqual(second["outcome"] as? String, "completed", "the next run reaches the runner: \(second)")
    let files = try XCTUnwrap(saved["files"] as? String)
    let generation = try XCTUnwrap(saved["generation"] as? Int)
    _ = try await ui.value(
      "(async () => { const body = {action: 'replace_local_analyst_workspace', expected_generation: \(generation), " +
      "folders: (await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => response.json())).folders, files: JSON.parse(\(String(reflecting: files)))}; " +
      "return (await fetch('/api/local-analyst/actions', \(post))).status; })()")
    try await returnToHarness(ui, harnessURL)
  }

  // The packaged decoder runs one request at a time with no deadline. A queue
  // that lasts seconds, longer than the two a request once had, is answered
  // in full, and requests the page abandons leave the queue at once.
  @MainActor
  func test21bDecoderQueueHasNoDeadline() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not load")
    let result = try await ui.json(
      """
      (async () => {
        const bytes = new Uint8Array(768 * 1024);
        for (let offset = 0; offset < bytes.length; offset += 65536) crypto.getRandomValues(bytes.subarray(offset, offset + 65536));
        let binary = '';
        for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
        const input = btoa(binary);
        const send = (id, signal) => fetch('/api/decoder/actions', {method: 'POST', cache: 'no-store', signal,
          headers: {'Content-Type': 'application/json'},
          body: JSON.stringify({protocol_version: 1, action: 'transform', operation_id: id, operation: 'gzip-compress', input_base64: input})})
          .then(response => response.status, () => 'aborted');
        let started = performance.now();
        const queued = await Promise.all(Array.from({length: 160}, (_, index) => send(index + 1)));
        const queuedMs = Math.round(performance.now() - started);
        const controller = new AbortController();
        const abandoned = Array.from({length: 150}, (_, index) => send(index + 1, controller.signal));
        await new Promise(resolve => setTimeout(resolve, 300));
        controller.abort();
        const stopped = await Promise.all(abandoned);
        started = performance.now();
        const next = await send(1);
        const nextMs = Math.round(performance.now() - started);
        return {answered: queued.filter(status => status === 200).length, statuses: [...new Set(queued)].join(','), queuedMs,
          aborted: stopped.filter(status => status === 'aborted').length, next, nextMs};
      })()
      """)
    print("decoder queue in the packaged app: \(result)")
    XCTAssertEqual(result["answered"] as? Int, 160, "every queued request is answered: \(result)")
    XCTAssertGreaterThan(result["aborted"] as? Int ?? 0, 0, "the page abandoned queued requests: \(result)")
    XCTAssertEqual(result["next"] as? Int, 200, "the next request is answered: \(result)")
    // The abandoned queue would take seconds to drain if it still ran.
    XCTAssertLessThan(result["nextMs"] as? Int ?? .max, 1_500, "abandoned requests left the queue: \(result)")
    try await returnToHarness(ui, harnessURL)
  }

  // A decode has no CPU-time, size or step limit. A Base36 conversion of
  // two million digits runs for seconds while the notice counts them, and
  // Cancel stops it, frees the engine and roots no chain; then 3 MiB of other
  // input runs through Run transformation whole, and its 4 MiB result passes
  // the page's Base64 check in WebKit.
  @MainActor
  func test21cDecoderRunsUntilCancelledAndHoldsLargeInput() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not load")
    try await ui.click("[data-screen=\"tools\"]")
    try await ui.waitUntil("!document.querySelector('#screen-tools').hidden && state.decoderEngine.available",
      timeout: 30, "the packaged decoder engine did not become ready")
    _ = try await ui.value(
      """
      (() => {
        toolsElements.inputEncoding.value = 'text';
        toolsElements.input.value = '7'.repeat(2000000);
        toolsElements.input.dispatchEvent(new Event('input'));
        toolsElements.operation.value = 'base36-encode';
        toolsElements.operation.dispatchEvent(new Event('change'));
        return true;
      })()
      """)
    try await ui.click("#decoder-append")
    try await ui.waitUntil("state.decoderPending && /… (?:[2-9]|[1-9]\\d+) s\\. Cancel stops the native decoder\\./.test(toolsElements.notice.textContent)",
      timeout: 30, "the decode did not keep running past two seconds")
    let running = try await ui.json(
      "({cancel: !toolsElements.cancel.disabled, run: toolsElements.append.disabled, badge: toolsElements.engineBadge.textContent, busy: (await fetch('/api/decoder', {cache: 'no-store'}).then(response => response.json())).busy})")
    XCTAssertEqual(running["cancel"] as? Bool, true, "Cancel is enabled while the decode runs: \(running)")
    XCTAssertEqual(running["run"] as? Bool, true, "Run waits for the running decode: \(running)")
    XCTAssertEqual(running["busy"] as? Bool, true, "the engine reports the running decode: \(running)")
    XCTAssertEqual(running["badge"] as? String, "Engine busy", "the header names the running decode: \(running)")
    try await ui.screenshot("decoder-running")
    try await ui.click("#decoder-cancel")
    try await ui.waitUntil("!state.decoderPending && /was cancelled\\. The chain is unchanged\\./.test(toolsElements.notice.textContent)",
      "Cancel did not end the decode")
    try await ui.waitUntil("fetch('/api/decoder', {cache: 'no-store'}).then(response => response.json()).then(engine => !engine.busy)",
      timeout: 2, "the cancelled decoder kept the engine busy")
    let steps = try await ui.value("state.decoderSteps.length") as? Int
    XCTAssertEqual(steps, 0, "a cancelled decode adds no step")
    _ = try await ui.value(
      """
      (() => {
        toolsElements.input.value = 'a'.repeat(3 * 1024 * 1024);
        toolsElements.input.dispatchEvent(new Event('input'));
        toolsElements.operation.value = 'base64-encode';
        toolsElements.operation.dispatchEvent(new Event('change'));
        return true;
      })()
      """)
    try await ui.click("#decoder-append")
    try await ui.waitUntil("!state.decoderPending && (state.decoderSteps.length === 1 || state.decoderStatus === 'error')", timeout: 60,
      "3 MiB of input did not finish")
    let result = try await ui.json(
      "({input: state.decoderSteps[0]?.input_bytes, output: state.decoderSteps[0]?.output_bytes, steps: toolsElements.pipelineBadge.textContent, retained: toolsElements.retainedBytes.textContent, notice: toolsElements.notice.textContent})")
    print("decoder in the packaged app: \(result)")
    XCTAssertEqual(result["input"] as? Int, 3 * 1024 * 1024, "\(result)")
    XCTAssertEqual(result["output"] as? Int, 4 * 1024 * 1024, "\(result)")
    XCTAssertEqual(result["steps"] as? String, "1 step", "\(result)")
    XCTAssertFalse((result["retained"] as? String ?? "/").contains("/"), "retained bytes name no cap: \(result)")
    try await ui.screenshot("decoder-large-input")
    try await returnToHarness(ui, harnessURL)
  }

  @MainActor
  private func panelText(_ ui: Harness) async throws -> String {
    try await ui.value("document.querySelector('#session-panel')?.innerText ?? ''") as? String ?? ""
  }

  // Chooses New Live Session, as a researcher does, and waits for the start
  // panel in the bundled workspace. The close guard trusts only a document
  // the app loaded itself; earlier tests return to the harness page directly,
  // which then cannot answer, so that question is answered deliberately.
  @MainActor
  private func openStartPanel(_ ui: Harness) async throws {
    // New Live Session always loads the bundled workspace again, so wait for
    // a document other than this one.
    _ = try? await ui.script("window.__rebOutgoingDocument = true; return true;")
    let backstop = try chooseMenuItem("newLiveSession:")
    defer { backstop.invalidate() }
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

  // Ends the page's web content process with SIGKILL, as a crash would. Its
  // process ID comes from WebKit's testing interface; WebKit's own kill request
  // is not reported to the app as a stop. Page JavaScript cannot run until
  // something reloads the page, so whether a reload starts is observed natively.
  @MainActor
  private func stopContentProcess(_ ui: Harness) async throws -> NSKeyValueObservation {
    guard ui.webView.responds(to: Selector(("_webProcessIdentifier"))),
      let pid = (ui.webView.value(forKey: "_webProcessIdentifier") as? NSNumber)?.int32Value, pid > 0
    else { throw XCTSkip("This WebKit does not name its content process") }
    _ = try await ui.script("window.__rebOutgoingDocument = true; return true;")
    reloadStarted = false
    let observation = ui.webView.observe(\.isLoading, options: [.new]) { [weak self] view, _ in
      if view.isLoading { self?.reloadStarted = true }
    }
    guard kill(pid, SIGKILL) == 0 else { throw HarnessError("Could not stop web content process \(pid): errno \(errno)") }
    return observation
  }

  private var reloadStarted = false

  // A captured dispatcher draws as a block graph with its limits on screen, and
  // the keyboard moves through blocks and reveals the linear view.
  @MainActor
  func test25BlockGraphInSources() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"340\"]")
      try await ui.waitUntil("!document.querySelector('#source-graph').hidden", "Graph is offered for a captured WASM artifact")
      try await ui.click("#source-graph")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('blocks')", timeout: 30, "the block graph did not finish laying out")
      // The stage's ResizeObserver sizes the canvas in the next rendering
      // update, before it paints, so layout is measured as it is first shown.
      try await ui.settle()
      let evidence = try await ui.value("document.querySelector('#source-graph-host .block-graph-evidence').textContent") as? String ?? ""
      XCTAssertEqual(evidence, "declared", "\(size.name): the header says declared")
      let limits = try await ui.value("(() => { const box = document.querySelector('#source-graph-host .block-graph-limits'); const rect = box.getBoundingClientRect(); return {text: box.textContent, w: rect.width, right: rect.right, windowWidth: innerWidth}; })()") as? [String: Any] ?? [:]
      XCTAssertTrue((limits["text"] as? String ?? "").contains("not a proof"), "\(size.name): the limit stays on screen: \(limits)")
      XCTAssertGreaterThan(limits["w"] as? Double ?? 0, 40, "\(size.name): limits are not clipped away: \(limits)")
      XCTAssertLessThanOrEqual(limits["right"] as? Double ?? 0, limits["windowWidth"] as? Double ?? 0, "\(size.name): limits stay on screen: \(limits)")
      let view = try await ui.value("(() => { const q = s => document.querySelector(s), box = e => e.getBoundingClientRect(); const stage = box(q('#source-graph-host .block-graph-stage')), mini = box(q('#source-graph-host .block-graph-minimap')), foot = box(q('#source-graph-host .block-graph-foot')); return {zoom: parseInt(q('#source-graph-host .block-graph-zoom').textContent, 10), stageHeight: stage.height, miniInside: mini.width > 0 && mini.left >= stage.left && mini.right <= stage.right + 1 && mini.bottom <= stage.bottom + 1, footHeight: foot.height, textWindow: getComputedStyle(q('#source-window')).display}; })()") as? [String: Any] ?? [:]
      XCTAssertGreaterThanOrEqual(view["zoom"] as? Int ?? 0, 90, "\(size.name): the graph opens at a readable zoom: \(view)")
      XCTAssertEqual(view["miniInside"] as? Bool, true, "\(size.name): the minimap is visible inside the stage: \(view)")
      XCTAssertLessThanOrEqual(view["footHeight"] as? Double ?? 99, 30, "\(size.name): the limits footer is one line: \(view)")
      XCTAssertEqual(view["textWindow"] as? String, "none", "\(size.name): text-window rows are hidden in Graph mode: \(view)")
      XCTAssertGreaterThanOrEqual(view["stageHeight"] as? Double ?? 0, 200, "\(size.name): the graph gets most of the height: \(view)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) block graph")
      try await assertInert(ui, "\(size.name) block graph")
      try await ui.screenshot("block-graph-\(size.name)")
      try await ui.click("#source-graph-host .block-graph-canvas")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-selection')?.textContent ?? '').includes('loc_')", "arrow keys select a block")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "Enter reveals the block offset in the linear view")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("block-graph-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      try await ui.click("#source-graph")
    }
  }

  // The block graph shapes of artifacts 341 to 345, cold at each size: the
  // time from the native click on Graph to the frame after the first drawing
  // (decode, transfer, layout and draw), and frames while Shift+Arrow pans at
  // the opening zoom and fitted whole. Each pan frame counts the edges the
  // graph strokes: segments, length and dash periods, and the length beyond
  // the view grown by its own size on each side. A canvas dashes a whole path
  // before it clips, so the graph adds only an edge's runs near the view, and
  // a frame that strokes more than a pixel beyond the grown view fails. The
  // counts follow the drawing, not the machine. The interval between frames
  // and the time a frame spent before this test's callback, which is the
  // graph's draw, are printed with the counts as RENDERED_UI_GRAPH lines and
  // never fail: on a display without a GPU, as on a CI host, raster stalls set
  // them and change from one second to the next. Then Shift+Arrow pushes the
  // fitted view far past the bottom right, where it must stop on the drawing.
  @MainActor
  func test25bBlockGraphShapes() async throws {
    let shapes = [("341", "ladder"), ("342", "dispatch256"), ("343", "loops"), ("344", "exceptions"), ("345", "large")]
    for size in windowSizes + [("wide", 1440, 900)] {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      for (id, name) in shapes {
        let context = "\(size.name) \(name)"
        try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"\(id)\"]")
        try await ui.waitUntil("!document.querySelector('#source-graph').hidden && document.querySelector('#source-graph').getAttribute('aria-pressed') !== 'true'", "\(context): Graph is offered and closed")
        _ = try await ui.value("""
          (() => { const host = document.querySelector('#source-graph-host'); window.__rebGraphPaint = null;
            document.querySelector('#source-graph').addEventListener('click', () => {
              const started = performance.now();
              const ready = () => host.querySelector('.block-graph-state').hidden && (host.querySelector('.block-graph-stats')?.textContent ?? '').includes('blocks');
              const poll = () => requestAnimationFrame(() => {
                if (!ready()) { if (performance.now() - started < 60000) poll(); return; }
                requestAnimationFrame(() => { window.__rebGraphPaint = performance.now() - started; });
              });
              poll();
            }, {capture: true, once: true});
            return true; })()
          """)
        try await ui.click("#source-graph")
        try await ui.waitUntil("typeof window.__rebGraphPaint === 'number'", timeout: 60, "\(context): the graph did not draw")
        let paint = try await ui.value("window.__rebGraphPaint") as? Double ?? -1
        let stats = try await ui.value("document.querySelector('#source-graph-host .block-graph-stats').textContent") as? String ?? ""
        let error = try await ui.value("document.querySelector('#source-graph-host .block-graph-state').dataset.kind") as? String ?? ""
        XCTAssertNotEqual(error, "error", "\(context): the graph drew without an error")
        if name == "exceptions" {
          let key = try await ui.value("document.querySelector('#source-graph-host .block-graph-legend').textContent") as? String ?? ""
          XCTAssertTrue(key.contains("exception") && key.contains("unresolved"), "\(context): the key names exception and unresolved edges: \(key)")
        }
        try await assertLayout(ui, "#screen-sources", context)
        try await assertInert(ui, context)
        try await ui.screenshot("block-graph-\(name)-\(size.name)")
        var frames: [String: Any] = [:]
        for view in ["open", "fit"] {
          if view == "fit" {
            _ = try await ui.value("document.querySelector('#source-graph-host .block-graph-canvas').dispatchEvent(new KeyboardEvent('keydown', {key: '0', bubbles: true, cancelable: true}))")
            try await ui.settle()
            // Fit leaves the overlays clear: under the overview cue and the
            // minimap the graph's canvas holds only its background. The CSS
            // pixel at each side is skipped, where a card that ends on the
            // clear area's edge may antialias.
            let covered = try await ui.json("""
              (() => { const host = document.querySelector('#source-graph-host'), canvas = host.querySelector('.block-graph-canvas'), box = canvas.getBoundingClientRect();
                const sx = canvas.width / box.width, sy = canvas.height / box.height, context = canvas.getContext('2d');
                const drawn = selector => { const element = host.querySelector(selector); if (!element || element.hidden) return -1;
                  const r = element.getBoundingClientRect(), x = Math.max(0, Math.ceil((r.left - box.left + 1) * sx)), y = Math.max(0, Math.ceil((r.top - box.top + 1) * sy));
                  const w = Math.min(canvas.width, Math.floor((r.right - box.left - 1) * sx)) - x, h = Math.min(canvas.height, Math.floor((r.bottom - box.top - 1) * sy)) - y;
                  if (w <= 0 || h <= 0) return -1;
                  const data = context.getImageData(x, y, w, h).data; let other = 0;
                  for (let i = 4; i < data.length; i += 4) if (data[i] !== data[0] || data[i + 1] !== data[1] || data[i + 2] !== data[2]) other += 1;
                  return other; };
                return {cue: drawn('.block-graph-lod'), minimap: drawn('.block-graph-minimap')}; })()
              """)
            XCTAssertLessThanOrEqual(covered["cue"] as? Int ?? 1, 0, "\(context): Fit draws nothing under the overview cue: \(covered)")
            XCTAssertLessThanOrEqual(covered["minimap"] as? Int ?? 1, 0, "\(context): Fit draws nothing under the minimap: \(covered)")
            try await assertLayout(ui, "#screen-sources", "\(context) fitted")
            try await ui.screenshot("block-graph-\(name)-fit-\(size.name)")
          }
          // Shift+Arrow is dispatched once a frame, after this callback asks
          // for the next one, so the graph draws each pan first in the next
          // frame. It steps right, down, left and up in turn, so every frame
          // draws a new view and none reaches the edge a pan stops at. Each
          // Path2D keeps the points it is given, and a stroke of one on the
          // graph's canvas is measured in device pixels under the transform
          // and dash it is laid with, then reported in CSS pixels. An arcTo
          // is counted as a line to its corner. A frame's work is what was
          // stroked since the callback before it.
          let result = try await ui.json("""
            (async () => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas'), context = canvas.getContext('2d');
              const press = key => canvas.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey: true, bubbles: true, cancelable: true}));
              const zoom = document.querySelector('#source-graph-host .block-graph-zoom').textContent, intervals = [], draws = [], works = [];
              const path = Path2D.prototype, own = {moveTo: path.moveTo, lineTo: path.lineTo, arcTo: path.arcTo}, points = new WeakMap();
              const keep = (name, line) => function (...args) { let list = points.get(this); if (!list) points.set(this, list = []); list.push(line, args[0], args[1]); return own[name].apply(this, args); };
              let work = null;
              const w = canvas.width, h = canvas.height, ratio = w / canvas.getBoundingClientRect().width;
              const measure = (list, {a, d, e, f}, dash) => {
                const period = dash.reduce((sum, part) => sum + part, 0) * (dash.length % 2 ? 2 : 1) * Math.abs(a);
                let x = 0, y = 0;
                for (let i = 0; i < list.length; i += 3) {
                  const nx = a * list[i + 1] + e, ny = d * list[i + 2] + f;
                  if (list[i]) {
                    // The part inside the grown view, from -w to 2w and -h to 2h.
                    const dx = nx - x, dy = ny - y, length = Math.hypot(dx, dy);
                    let t0 = 0, t1 = 1;
                    for (const [p, q] of [[-dx, x + w], [dx, 2 * w - x], [-dy, y + h], [dy, 2 * h - y]]) {
                      if (p === 0) { if (q < 0) t1 = -1; } else if (p < 0) t0 = Math.max(t0, q / p); else t1 = Math.min(t1, q / p);
                    }
                    work.segments += 1; work.length += length / ratio; work.beyond += length * (1 - Math.max(0, t1 - t0)) / ratio;
                    if (period) work.periods += length / period;
                  }
                  x = nx; y = ny;
                }
              };
              path.moveTo = keep('moveTo', 0); path.lineTo = keep('lineTo', 1); path.arcTo = keep('arcTo', 1);
              context.stroke = function (shape) {
                if (work && shape instanceof Path2D) measure(points.get(shape) ?? [], this.getTransform(), this.getLineDash());
                return CanvasRenderingContext2D.prototype.stroke.apply(this, arguments);
              };
              try {
                await new Promise(done => { let last = 0, count = 0;
                  const tick = now => { if (last) { intervals.push(now - last); draws.push(performance.now() - now); works.push(work); } last = now;
                    work = {segments: 0, length: 0, periods: 0, beyond: 0};
                    if (count++ === 90) { done(); return; } press(['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp'][count % 4]); requestAnimationFrame(tick); };
                  requestAnimationFrame(tick); });
              } finally { work = null; Object.assign(path, own); delete context.stroke; }
              const stats = list => { list.sort((a, b) => a - b); return {p50: Math.round(list[list.length >> 1]), p95: Math.round(list[Math.floor(list.length * 0.95)]), max: Math.round(list[list.length - 1])}; };
              const median = key => stats(works.map(item => item[key])).p50;
              return {zoom, interval: stats(intervals), draw: stats(draws),
                strokes: {segments: median('segments'), lengthPx: median('length'), dashPeriods: median('periods'), beyondPx: Math.ceil(Math.max(...works.map(item => item.beyond)))}}; })()
            """)
          frames[view] = result
          let strokes = result["strokes"] as? [String: Any] ?? [:]
          XCTAssertGreaterThan(strokes["segments"] as? Double ?? 0, 0, "\(context) \(view): the pan frames stroked edges, so their work was counted: \(result)")
          XCTAssertLessThanOrEqual(strokes["beyondPx"] as? Double ?? .infinity, 1, "\(context) \(view): a pan frame stroked edges beyond the view grown by its own size, work a canvas dashes before it clips: \(result)")
        }
        print("RENDERED_UI_GRAPH \(size.name) \(name) firstPaintMs=\(Int(paint)) stats=\(String(reflecting: stats)) frames=\(frames)")
        // Fitted whole, Shift+Arrow far past the bottom right stops on the
        // drawing: the canvas holds more than its background.
        _ = try await ui.value("""
          (() => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas');
            for (const key of ['ArrowRight', 'ArrowDown']) for (let i = 0; i < 400; i += 1) canvas.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey: true, bubbles: true, cancelable: true}));
            return true; })()
          """)
        try await ui.settle()
        let colors = try await ui.value("""
          (() => { const canvas = document.querySelector('#source-graph-host .block-graph-canvas'), data = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data, seen = new Set();
            for (let i = 0; i < data.length && seen.size < 2; i += 4) seen.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
            return seen.size; })()
          """) as? Int ?? 0
        XCTAssertGreaterThan(colors, 1, "\(context): a pan far past the drawing left the canvas blank")
        if name == "dispatch256" { try await assertEdgeKey(ui, context) }
        try await ui.click("#source-graph")
      }
    }
  }

  // The footer's key names the edge kinds drawn, here the loop's table edges,
  // beside the graph and linear divider. Where the footer is too narrow to
  // show it inline, Space on Key opens it whole and Escape returns a visible
  // focus ring to Key, clear of the divider. A short window opens the graph
  // without Linear; it is shown for the check and hidden again, so the
  // shapes after this one draw as before.
  @MainActor
  private func assertEdgeKey(_ ui: Harness, _ context: String) async throws {
    let linearHidden = try await ui.value("document.querySelector('.sources-editor').hasAttribute('data-graph-linear-hidden')") as? Bool == true
    if linearHidden { try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear") }
    try await ui.waitUntil("!document.querySelector('#pane-divider-source-graph').hidden", "\(context): the graph and linear split has no divider")
    let kinds = try await ui.value("document.querySelector('#source-graph-host .block-graph-legend').textContent") as? String ?? ""
    XCTAssertTrue(kinds.contains("table"), "\(context): the key names table edges: \(kinds)")
    let key = "#source-graph-host .block-graph-key-toggle"
    if try await ui.value("getComputedStyle(document.querySelector('\(key)')).display === 'none'") as? Bool == true {
      try await assertFullyVisible(ui, "#source-graph-host .block-graph-legend", "\(context) inline edge key")
    } else {
      _ = try await ui.value("(document.querySelector('\(key)').focus(), 1)")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('\(key)').getAttribute('aria-expanded') === 'true'", "\(context): Space did not open the edge key")
      try await assertFullyVisible(ui, "#source-graph-host .block-graph-foot[data-key-open] > .block-graph-legend", "\(context) edge key")
      try await ui.screenshot("block-graph-edge-key-\(context.replacingOccurrences(of: " ", with: "-"))")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('\(key)').getAttribute('aria-expanded') === 'false' && document.activeElement === document.querySelector('\(key)')",
        "\(context): Escape did not close the edge key onto Key")
      let keyFocus = try await ui.json("__rebUiProbe.focusState()")
      XCTAssertEqual(keyFocus["focusVisible"] as? Bool, true, "\(context): Key shows keyboard focus: \(keyFocus)")
      XCTAssertNotEqual(keyFocus["indicator"] as? String, "none", "\(context): Key draws a focus ring: \(keyFocus)")
    }
    try await assertGraphDividerClear(ui, "\(context) Key beside the divider")
    if linearHidden { try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear") }
  }

  // Run offline: the dialog names the local sandbox above every field, sends
  // nothing before the confirmation, and shows a stubbed import's trap, then a
  // return, with captured export names kept as text.
  @MainActor
  func test42RunOfflineInSources() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "offline-runner.wasm")
      try await ui.waitUntil("document.querySelector('#source-run-offline')?.hidden === false", "Run offline is offered for a captured WASM artifact")
      try await ui.click("#source-more > summary")
      try await ui.click("#source-run-offline")
      try await ui.waitUntil("document.querySelector('.wasm-run-dialog')?.open === true && document.querySelectorAll('.wasm-run-dialog option').length === 2", "the dialog lists the module's two functions")
      let opened = try await ui.json("""
        (() => { const d = document.querySelector('.wasm-run-dialog'), run = [...d.querySelectorAll('button')].find(b => b.textContent === 'Run');
          return {banner: d.querySelector('.wasm-run-banner').textContent, first: d.querySelector('.wasm-run-banner') === d.querySelector('form').children[1],
            options: [...d.querySelectorAll('option')].map(o => o.textContent), runDisabled: run.disabled}; })()
        """)
      XCTAssertTrue((opened["banner"] as? String ?? "").contains("local sandbox"), "\(size.name): the sandbox is named: \(opened)")
      XCTAssertEqual(opened["first"] as? Bool, true, "\(size.name): the banner sits above every field")
      XCTAssertEqual(opened["options"] as? [String], ["add (func 1)", "stamp<b> (func 2)"], "\(size.name): export names stay text")
      XCTAssertEqual(opened["runDisabled"] as? Bool, true, "\(size.name): Run waits for the confirmation")
      try await assertLayout(ui, ".wasm-run-dialog", "\(size.name) run offline dialog")
      try await ui.screenshot("run-offline-dialog-\(size.name)")
      try await runOfflineLightScreenshot(ui, "run-offline-dialog-light-\(size.name)")
      _ = try await ui.value("""
        (() => { const d = document.querySelector('.wasm-run-dialog'); d.querySelector('select').value = '2';
          const args = [...d.querySelectorAll('.wasm-run-field')].find(f => f.querySelector('.wasm-run-label').textContent === 'Arguments').querySelector('input');
          args.value = 'i32 1, i32 2'; return true; })()
        """)
      try await ui.click(".wasm-run-confirm input")
      try await ui.click(".wasm-run-actions button", containing: "Run")
      try await ui.waitUntil("(document.querySelector('.wasm-run-outcome')?.textContent ?? '').includes('Import trapped')", timeout: 30, "an unstubbed import traps")
      let trapped = try await ui.value("document.querySelector('.wasm-run-output').textContent") as? String ?? ""
      XCTAssertTrue(trapped.contains("env.now (func 0)") && trapped.contains("trapped (no stub value)"), "\(size.name): the import call is recorded: \(trapped)")
      try await assertRunResultVisible(ui, "\(size.name) import trap")
      _ = try await ui.value("""
        (() => { const d = document.querySelector('.wasm-run-dialog');
          const field = label => [...d.querySelectorAll('.wasm-run-field')].find(node => node.querySelector('.wasm-run-label')?.textContent === label).querySelector('input');
          d.querySelector('textarea').value = '[{"module":"env","field":"now","results":[{"type":"f64","value":"1000"}]}]';
          field('Memory writes before the call').value = '16:6869';
          field('Memory reads after the call').value = '16:2'; return true; })()
        """)
      try await ui.click(".wasm-run-actions button", containing: "Run")
      try await ui.waitUntil("(document.querySelector('.wasm-run-outcome')?.textContent ?? '').startsWith('Returned')", timeout: 30, "the stubbed run returns")
      // The read's bytes come from the run's stored memory, after the record.
      try await ui.waitUntil("(document.querySelector('.wasm-run-reads')?.textContent ?? '').includes('16:2 · read · 6869')", timeout: 30, "the read shows its stored bytes")
      let returned = try await ui.value("document.querySelector('.wasm-run-output').textContent") as? String ?? ""
      XCTAssertTrue(returned.contains("i32 1001"), "\(size.name): the result is shown: \(returned)")
      try await assertLayout(ui, ".wasm-run-dialog", "\(size.name) run offline result")
      try await assertInert(ui, "\(size.name) run offline result")
      try await assertRunResultVisible(ui, "\(size.name) stubbed return")
      try await ui.screenshot("run-offline-result-\(size.name)")
      try await runOfflineLightScreenshot(ui, "run-offline-result-light-\(size.name)")
      try await ui.key(53, "\u{1B}")
      try await ui.waitUntil("document.querySelector('.wasm-run-dialog')?.open === false", "Escape closes the dialog")
    }
  }

  // The outcome line after Run is inside the dialog's visible frame and is the
  // topmost element at its own position: the result follows the fields, so it
  // starts below the visible area until the dialog scrolls it into view.
  @MainActor
  private func assertRunResultVisible(_ ui: Harness, _ context: String,
                                      file: StaticString = #filePath, line: UInt = #line) async throws {
    let seen = try await ui.json("""
      (() => { const d = document.querySelector('.wasm-run-dialog'), o = d.querySelector('.wasm-run-outcome');
        const box = o.getBoundingClientRect(), frame = d.getBoundingClientRect();
        const hit = document.elementFromPoint(box.left + Math.min(box.width / 2, 40), box.top + box.height / 2);
        return {inside: box.height > 0 && box.top >= frame.top && box.bottom <= frame.bottom
            && box.left >= frame.left && box.right <= frame.right,
          hit: Boolean(hit && o.contains(hit)), top: box.top, bottom: box.bottom, frameTop: frame.top, frameBottom: frame.bottom}; })()
      """)
    XCTAssertEqual(seen["inside"] as? Bool, true, "\(context): the outcome is inside the dialog's visible frame: \(seen)", file: file, line: line)
    XCTAssertEqual(seen["hit"] as? Bool, true, "\(context): the outcome is not covered: \(seen)", file: file, line: line)
  }

  // The same dialog in the light theme, set the way the theme toggle sets it.
  @MainActor
  private func runOfflineLightScreenshot(_ ui: Harness, _ name: String) async throws {
    _ = try await ui.value("""
      (async () => { window.__rebDarkTheme = document.documentElement.dataset.theme ?? null;
        document.documentElement.dataset.theme = 'light';
        await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 500); }); return true; })()
      """)
    try await ui.screenshot(name)
    _ = try await ui.value("""
      (() => { if (window.__rebDarkTheme === null) delete document.documentElement.dataset.theme;
        else document.documentElement.dataset.theme = window.__rebDarkTheme; delete window.__rebDarkTheme; return true; })()
      """)
  }

  // Library identification in Inspect: the toolchain line, constant matches
  // and the labeled count of the synthetic Rust and wasm-bindgen module (410),
  // Details by keyboard, a constant chip revealing its data segment row, and
  // the badges in the Graph's Functions menu.
  @MainActor
  func test38WasmLibraryIdentification() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "identified-module")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the identified module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(document.querySelector('#wasm-identification')?.innerText ?? '').includes('wasm-bindgen')", timeout: 30, "the identification summary did not load")
      let summary = try await ui.value("document.querySelector('#wasm-identification').innerText") as? String ?? ""
      for expected in ["Rust · high", "SHA-256 round constants 64/64", "Base64 alphabet 64/64", "8 of 9 functions labeled"] {
        XCTAssertTrue(summary.contains(expected), "\(size.name): the summary names \(expected): \(summary)")
      }
      let placement = try await ui.json("(() => { const panel = document.querySelector('#wasm-identification').getBoundingClientRect(), code = document.querySelector('#source-code-wrap').getBoundingClientRect(); return {above: panel.bottom <= code.top + 1, height: panel.height, codeHeight: code.height}; })()")
      XCTAssertEqual(placement["above"] as? Bool, true, "\(size.name): the summary sits above the listing: \(placement)")
      XCTAssertLessThanOrEqual(placement["height"] as? Double ?? 999, 140, "\(size.name): the summary stays compact: \(placement)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification")
      try await assertInert(ui, "\(size.name) wasm identification")
      try await ui.screenshot("wasm-identification-\(size.name)")
      _ = try await ui.value("(document.querySelector('#wasm-identification .wasm-id-toggle').focus(), 1)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#wasm-identification .wasm-id-details') !== null", "Enter did not open the identification details")
      let details = try await ui.value("document.querySelector('#wasm-identification .wasm-id-details').innerText") as? String ?? ""
      XCTAssertTrue(details.contains("JS glue: fetch"), "\(size.name): the fetch glue import is labeled: \(details)")
      XCTAssertTrue(details.contains("named by func 2"), "\(size.name): the table names the function that reads it: \(details)")
      let focused = try await ui.value("document.activeElement?.classList.contains('wasm-id-toggle')") as? Bool
      XCTAssertEqual(focused, true, "\(size.name): focus stays on the Details toggle")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification details")
      try await ui.screenshot("wasm-identification-details-\(size.name)")
      try await ui.click("#wasm-identification .wasm-id-chip[data-byte-offset=\"332\"]")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('hex 982f8a42')", "the constant chip did not reveal its data segment")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("wasm-identification-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      try await ui.click("#source-graph")
      // The largest function in this module is one block: "1 block".
      try await ui.waitUntil("/\\d+ blocks?\\b/.test(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '')", timeout: 30, "the block graph did not finish laying out")
      // The stage's resize observer fits the canvas to the stage in the next
      // frame, so a layout read in between finds the canvas cut off.
      try await ui.settle()
      let hidden = try await ui.value("getComputedStyle(document.querySelector('#wasm-identification')).display") as? String
      XCTAssertEqual(hidden, "none", "\(size.name): the graph keeps the height")
      try await assertLayout(ui, "#screen-sources", "\(size.name) wasm identification graph")
      try await ui.click("#source-graph-host .block-graph-tool", containing: "Functions")
      try await ui.waitUntil("document.querySelector('.block-graph-fn-badge') !== null", "the Functions menu shows no identification badge")
      let badges = try await ui.value("[...document.querySelectorAll('.block-graph-fn-row')].map(row => row.innerText).join(' | ')") as? String ?? ""
      XCTAssertTrue(badges.contains("alloc"), "\(size.name): the allocator export carries a badge: \(badges)")
      // The menu is a popup over the graph by design, so its own layout is
      // checked: rows, badges and sizes whole and inside the window.
      try await assertLayout(ui, ".block-graph-fn-menu", "\(size.name) wasm identification badges")
      try await assertFullyVisible(ui, ".block-graph-fn-menu", "\(size.name) functions menu")
      try await ui.screenshot("wasm-identification-badges-\(size.name)")
      try await ui.key(53, "\u{1B}")
      // A short window opens the graph without Linear; show it as a researcher
      // would, so the graph and linear split exists at both sizes.
      if try await ui.value("document.querySelector('.sources-editor').hasAttribute('data-graph-linear-hidden')") as? Bool == true {
        try await ui.click("#source-graph-host .block-graph-tool", containing: "Linear")
      }
      try await ui.waitUntil("!document.querySelector('#pane-divider-source-graph').hidden", "\(size.name): the graph and linear split has no divider")
      try await assertGraphDividerClear(ui, "\(size.name) wasm identification divider")
      try await ui.screenshot("wasm-identification-divider-\(size.name)")
      // The key names the edge kinds a drawing has. This module's functions
      // are single blocks, so with no edge drawn the footer offers no Key
      // (test25b opens it on the interpreter loop's table edges).
      let footer = try await ui.json("(() => { const host = document.querySelector('#source-graph-host'); return {key: host.querySelector('.block-graph-key-toggle').hidden, kinds: host.querySelectorAll('.block-graph-legend .block-graph-key').length}; })()")
      XCTAssertEqual(footer["key"] as? Bool, true, "\(size.name): a drawing without edges offers no Key: \(footer)")
      XCTAssertEqual(footer["kinds"] as? Int, 0, "\(size.name): a drawing without edges names no edge kind: \(footer)")
      // Drag the divider with the pointer to the graph's minimum, where the
      // Functions menu must still open whole, and then to the linear view's
      // minimum. Home on the divider restores the default split and forgets
      // the drag, so the saved layout does not reach later tests.
      let limits = "(() => { const d = document.querySelector('#pane-divider-source-graph'); return {now: Number(d.getAttribute('aria-valuenow')), min: Number(d.getAttribute('aria-valuemin')), max: Number(d.getAttribute('aria-valuemax'))}; })()"
      for (edge, target) in [("graph", "split.top - 40"), ("linear", "Math.min(innerHeight - 2, split.bottom + 40)")] {
        let points = try await ui.json("""
          (() => { const d = document.querySelector('#pane-divider-source-graph').getBoundingClientRect(), split = document.querySelector('#source-view-split').getBoundingClientRect();
            return {x: d.left + d.width / 2, y: d.top + d.height / 2, to: \(target)}; })()
          """)
        let x = points["x"] as? Double ?? 0
        try await ui.drag(from: NSPoint(x: x, y: points["y"] as? Double ?? 0), to: NSPoint(x: x, y: points["to"] as? Double ?? 0))
        let state = try await ui.json(limits)
        // aria-valuenow is rounded and aria-valuemax floored.
        XCTAssertEqual(state["now"] as? Double ?? -10, state[edge == "graph" ? "min" : "max"] as? Double ?? 10, accuracy: 1,
          "\(size.name): the drag reached the \(edge) minimum: \(state)")
        try await assertGraphDividerClear(ui, "\(size.name) divider at the \(edge) minimum")
        try await ui.screenshot("wasm-identification-divider-\(edge)-minimum-\(size.name)")
        if edge == "graph" {
          try await ui.click("#source-graph-host .block-graph-tool", containing: "Functions")
          try await ui.waitUntil("document.querySelector('.block-graph-fn-row') !== null", "\(size.name): the Functions menu did not open at the graph minimum")
          try await assertLayout(ui, ".block-graph-fn-menu", "\(size.name) Functions menu at the graph minimum")
          try await assertFullyVisible(ui, ".block-graph-fn-menu", "\(size.name) Functions menu at the graph minimum")
          try await ui.key(53, "\u{1B}")
        }
      }
      _ = try await ui.value("(document.querySelector('#pane-divider-source-graph').focus(), 1)")
      try await ui.key(115, "\u{F729}")
      try await ui.waitUntil("!('source-graph' in JSON.parse(localStorage.getItem('origin-trace.layout.v1') || '{}'))", "\(size.name): Home did not forget the dragged split")
      try await ui.click("#source-graph")
    }
  }

  // The Readable view of a captured Wasm function: folded lines with their
  // byte offsets, a counted raw line, a markup-shaped module name inserted as
  // text, and line selection by pointer and keyboard revealing the bytes.
  @MainActor
  func test37WasmReadableView() async throws {
    // Markup the inertness probe counts (img[src="x"]) if it became DOM.
    let researcherName = "decode_frame<img src=x>"
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"400\"]")
      // A researcher name for readable_run (func 1), saved as test39 saves
      // one: the pencil on its Inspect header row, then Enter. Inspect then
      // closes so Readable opens beside the view it opened beside before.
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "\(size.name): Inspect is offered for the module")
      try await clickSourceTool(ui, "#source-wasm")
      let header = ".source-line[data-wasm-function='1']:not([data-wasm-target]):not([data-wasm-body])"
      try await ui.waitUntil("document.querySelector(\"\(header) .wasm-function-rename\") !== null", timeout: 30, "\(size.name): readable_run's header row has a rename control")
      try await ui.click("\(header) .wasm-function-rename")
      try await ui.waitUntil("document.activeElement === document.querySelector('#source-name-host input')", "\(size.name): the editor took focus")
      // Select-all then type: the name may already exist from the other size.
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type(researcherName)
      try await ui.key(36, "\r")
      try await ui.waitUntil("""
        (document.querySelector("\(header) .wasm-function-name")?.textContent === \(String(reflecting: researcherName))) &&
          document.querySelector('#source-name-host form') === null
        """, timeout: 15, "\(size.name): the header did not show the saved name")
      try await clickSourceTool(ui, "#source-wasm")
      try await ui.waitUntil("document.querySelector('#source-wasm').getAttribute('aria-pressed') === 'false'", "\(size.name): Inspect did not close")
      try await ui.waitUntil("!document.querySelector('#source-readable').hidden", "Readable is offered for a captured WASM artifact")
      try await clickSourceTool(ui, "#source-readable")
      try await ui.waitUntil("(document.querySelector('#source-readable-host .wasm-readable-lines')?.textContent ?? '').includes('loop L1 {')", timeout: 30, "the readable lines did not load")
      let view = try await ui.json("""
        (() => { const host = document.querySelector('#source-readable-host'), rows = [...host.querySelectorAll('.wasm-readable-line')];
          const text = rows.map(row => row.querySelector('.wasm-readable-text').textContent.trim());
          const title = host.querySelector('.wasm-readable-title'), analyst = host.querySelector('.wasm-readable-analyst');
          return {title: title.textContent, stats: host.querySelector('.wasm-readable-stats').textContent,
            text, raw: host.querySelectorAll('.wasm-readable-raw').length, offsets: rows.map(row => row.querySelector('.wasm-readable-offset').textContent),
            analyst: analyst && !analyst.hidden && analyst.getClientRects().length > 0 ? analyst.textContent : null,
            analystElements: analyst?.childElementCount ?? -1, besideTitle: title.nextElementSibling === analyst,
            height: host.getBoundingClientRect().height, pressed: document.querySelector('#source-readable').getAttribute('aria-pressed')}; })()
        """)
      let text = view["text"] as? [String] ?? []
      let title = view["title"] as? String ?? ""
      XCTAssertTrue(title.contains("readable_run"), "\(size.name): the export names the function: \(view)")
      XCTAssertFalse(title.contains("decode_frame"), "\(size.name): the researcher name never replaces the module's: \(view)")
      XCTAssertEqual(view["analyst"] as? String, researcherName, "\(size.name): the researcher name shows, as text: \(view)")
      XCTAssertEqual(view["analystElements"] as? Int, 0, "\(size.name): the researcher name's markup stays text: \(view)")
      XCTAssertEqual(view["besideTitle"] as? Bool, true, "\(size.name): the researcher name sits beside the module's: \(view)")
      XCTAssertFalse(text.contains { $0.contains("decode_frame") }, "\(size.name): the listing keeps the module's names: \(text)")
      XCTAssertTrue(text.contains("l1 = i32.load(p0, offset 8) + 1"), "\(size.name): the load folds into one line: \(text)")
      XCTAssertTrue(text.contains("br_if L1 (l1 < p0)"), "\(size.name): the loop branch reads with its condition: \(text)")
      XCTAssertTrue(text.contains("\"<img src=x onerror=alert(1)>\"(l1)"), "\(size.name): the module's name is quoted text: \(text)")
      XCTAssertEqual(view["raw"] as? Int, 1, "\(size.name): the code after return is one raw line: \(view)")
      XCTAssertTrue((view["stats"] as? String ?? "").contains("1 raw"), "\(size.name): the header counts the raw line: \(view)")
      XCTAssertFalse((view["offsets"] as? [String] ?? []).isEmpty, "\(size.name): lines show their byte offsets")
      XCTAssertEqual(view["pressed"] as? String, "true", "\(size.name): the Readable control shows it is on")
      XCTAssertGreaterThanOrEqual(view["height"] as? Double ?? 0, 160, "\(size.name): the readable view gets most of the height: \(view)")
      try await assertLayout(ui, "#screen-sources", "\(size.name) readable view")
      try await assertInert(ui, "\(size.name) readable view")
      try await ui.screenshot("wasm-readable-\(size.name)")
      // Choosing a line reveals its first byte in the linear view.
      try await ui.click("#source-readable-host .wasm-readable-line", containing: "br_if L1")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "choosing a line reveals its bytes")
      let chosen = try await ui.value("document.querySelector('#source-readable-host [aria-selected=true] .wasm-readable-text').textContent.trim()") as? String
      XCTAssertEqual(chosen, "br_if L1 (l1 < p0)", "\(size.name): the chosen line is selected")
      _ = try await ui.value("(document.querySelectorAll('#source-code [data-graph-reveal]').forEach(row => row.removeAttribute('data-graph-reveal')), document.querySelector('#source-readable-host .wasm-readable-lines').focus(), 1)")
      try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      try await ui.waitUntil("(document.querySelector('#source-readable-host [aria-selected=true]')?.textContent ?? '').includes('}')", "the down arrow moves the selection")
      try await ui.key(36, "\r")
      try await ui.waitUntil("document.querySelector('#source-code [data-graph-reveal]') !== null", "Enter reveals the selected line's bytes")
      let focus = try await ui.value("getComputedStyle(document.activeElement).outlineStyle") as? String
      XCTAssertNotEqual(focus, "none", "\(size.name): the focused list shows its focus")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("wasm-readable-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      // Graph replaces Readable in the same split.
      try await clickSourceTool(ui, "#source-graph")
      try await ui.waitUntil("document.querySelector('#source-readable-host').hidden", "opening Graph closes Readable")
      try await clickSourceTool(ui, "#source-graph")
    }
  }

  // Compare with: two synthetic builds (artifacts 430 and 431) match in a
  // table with each status, the tied stubs stay ambiguous, and a function on
  // either side opens Graph on its own module.
  @MainActor
  func test40WasmModuleDiff() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"430\"]")
      try await ui.waitUntil("!document.querySelector('#source-wasm-diff').hidden", "Compare with is offered for a captured WASM artifact")
      try await ui.click("#source-more summary")
      try await ui.click("#source-wasm-diff", containing: "Compare with")
      try await ui.waitUntil("!document.querySelector('#source-diff-view').hidden && document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", timeout: 30, "the module comparison did not load")
      let table = try await ui.json("""
        (() => { const view = document.querySelector('#source-diff-view');
          return {picker: view.querySelector('.wasm-diff-picker').selectedOptions[0]?.textContent ?? '',
            summary: view.querySelector('.wasm-diff-summary').textContent,
            statuses: [...view.querySelectorAll('.wasm-diff-row')].map(row => row.dataset.status),
            ambiguous: [...view.querySelectorAll('.wasm-diff-row[data-status="ambiguous"] .wasm-diff-tie')].map(cell => cell.textContent),
            methods: [...view.querySelectorAll('.wasm-diff-method')].map(cell => cell.textContent),
            split: document.querySelector('#source-view-split').hidden}; })()
        """)
      XCTAssertTrue((table["picker"] as? String ?? "").hasPrefix("#431 "), "\(size.name): B is chosen for its similar URL: \(table)")
      XCTAssertEqual(table["statuses"] as? [String] ?? [],
        ["changed", "changed", "added", "added", "removed", "ambiguous", "ambiguous", "ambiguous", "ambiguous", "renumbered", "renumbered", "identical", "identical"], "\(size.name): \(table)")
      XCTAssertEqual(table["ambiguous"] as? [String] ?? [], ["tie 1 · 2 in B", "tie 1 · 2 in B", "tie 1 · 2 in A", "tie 1 · 2 in A"], "\(size.name): each tied stub is a row of the one tie: \(table)")
      XCTAssertTrue((table["methods"] as? [String] ?? []).contains("structure"), "\(size.name): \(table)")
      XCTAssertTrue((table["summary"] as? String ?? "").contains("2 changed"), "\(size.name): \(table)")
      XCTAssertEqual(table["split"] as? Bool, true, "\(size.name): the table replaces the code view")
      try await assertLayout(ui, "#source-diff-view", "\(size.name) module diff")
      try await assertInert(ui, "\(size.name) module diff")
      try await ui.screenshot("wasm-module-diff-\(size.name)")
      try await diffLightScreenshot(ui, "wasm-module-diff", size.name, layout: "#source-diff-view")

      try await ui.click("#source-diff-view .wasm-diff-filter", containing: "Changed")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 2", "the Changed filter did not narrow the rows")
      try await ui.click("#source-diff-view .wasm-diff-filter", containing: "All")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", "All did not restore the rows")

      // A's run export opens in Graph on A; B's digest opens in Graph on B.
      // Each target must be the element a click at its center reaches: the
      // sticky header once covered a row scrolled to the top edge.
      try await assertHitTestable(ui, "#source-diff-view .wasm-diff-fn", "run · func 4", "\(size.name) A jump")
      try await ui.click("#source-diff-view .wasm-diff-fn", containing: "run · func 4")
      try await ui.waitUntil("document.querySelector('#source-diff-view').hidden && (document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '').includes('run')", timeout: 30, "A's function did not open in Graph")
      let first = try await ui.value("document.querySelector('#source-location').textContent") as? String ?? ""
      XCTAssertTrue(first.contains("diff-build-a"), "\(size.name): A's function opens on A: \(first)")
      try await ui.click("#source-more summary")
      try await ui.click("#source-wasm-diff", containing: "Compare with")
      try await ui.waitUntil("document.querySelectorAll('#source-diff-view .wasm-diff-row').length === 13", timeout: 30, "the comparison did not reopen")
      let top = try await ui.value("document.querySelector('#source-diff-view .wasm-diff-body').scrollTop") as? Double
      XCTAssertEqual(top, 0, "\(size.name): the reopened table starts at the top")
      try await assertHitTestable(ui, "#source-diff-view .wasm-diff-fn", "digest · func 8", "\(size.name) B jump")
      try await ui.click("#source-diff-view .wasm-diff-fn", containing: "digest · func 8")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '').includes('digest')", timeout: 30, "B's function did not open in Graph")
      let second = try await ui.value("document.querySelector('#source-location').textContent") as? String ?? ""
      XCTAssertTrue(second.contains("diff-build-b"), "\(size.name): B's function opens on B: \(second)")
      try await ui.screenshot("wasm-module-diff-jump-\(size.name)")
      try await diffLightScreenshot(ui, "wasm-module-diff-jump", size.name, layout: nil)
      try await ui.click("#source-graph")
    }
  }

  /// Reveals the first `selector` element containing `text` the way a click
  /// does, then checks that the point at its center hits it, not something
  /// drawn over it.
  @MainActor
  private func assertHitTestable(_ ui: Harness, _ selector: String, _ text: String, _ context: String,
                                 file: StaticString = #filePath, line: UInt = #line) async throws {
    _ = try await ui.reveal(selector, containing: text)
    let probe = try await ui.json("""
      (() => { const target = [...document.querySelectorAll(\(String(reflecting: selector)))].find(node => node.textContent.includes(\(String(reflecting: text))));
        const box = target.getBoundingClientRect();
        const hit = document.elementFromPoint((box.left + box.right) / 2, (box.top + box.bottom) / 2);
        return {hit: !!hit && (hit === target || target.contains(hit)), at: hit ? (hit.className || hit.tagName) : null}; })()
      """)
    XCTAssertEqual(probe["hit"] as? Bool, true, "\(context): the click target is covered: \(probe)", file: file, line: line)
  }

  /// The same state in the light theme, set the way the theme toggle sets it.
  @MainActor
  private func diffLightScreenshot(_ ui: Harness, _ name: String, _ size: String, layout: String?) async throws {
    _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
    try await Task.sleep(nanoseconds: 600_000_000)
    if let layout { try await assertLayout(ui, layout, "\(size) \(name) light") }
    try await ui.screenshot("\(name)-light-\(size)")
    _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
    try await Task.sleep(nanoseconds: 300_000_000)
  }

  // Trace value on the value-flow fixture (artifact 440): select the import
  // call row in Inspect, trace it, read the tree (seed, then sources and sinks
  // grouped by kind with exact counts), open a source's path to the seed,
  // reveal a load by keyboard, and see the slice marked in the listing.
  // Captured text stays inert.
  @MainActor
  func test41TraceValueInInspect() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"440\"]", containing: "webassembly compile")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the value-flow module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(state.sourceEditorView?.view?.wasm?.rows ?? []).some(row => row.byte_offset === 0xd0)", timeout: 30, "the inspection rows did not load")
      try await ui.waitUntil("!document.querySelector('#value-flow').hidden", "the Trace value panel follows Inspect")
      let idle = try await ui.value("document.querySelector('#value-flow-run').disabled") as? Bool
      XCTAssertEqual(idle, true, "\(size.name): nothing to trace before a row is chosen")
      // Bring the import call row into view, then pick it with the pointer.
      _ = try await ui.value("""
        (() => { const page = state.sourceEditorView.view.wasm, line = page.lineBase + page.rows.findIndex(row => row.kind === 'instruction' && row.byte_offset === 0xd0);
          moveSourceWindow(line, 0, {focus: false});
          const row = document.querySelector(`#source-code [data-local-line="${line}"]`); row.scrollIntoView({block: 'center'}); row.dataset.testTarget = '1'; return line; })()
        """)
      try await ui.click("#source-code [data-test-target] .source-text")
      try await ui.waitUntil("document.querySelector('#value-flow-target').textContent.includes('0xd0')", "the selected row became the trace target")
      try await ui.click("#value-flow-run")
      try await ui.waitUntil("document.querySelectorAll('#value-flow-list .value-flow-row').length > 10", timeout: 30, "the slice did not load")
      let status = try await ui.value("document.querySelector('#value-flow-status').textContent") as? String ?? ""
      XCTAssertTrue(status.range(of: #"\d+ joins"#, options: .regularExpression) != nil && status.contains("not observed"), "\(size.name): the status names joins and static evidence: \(status)")
      let slice = try await ui.json("""
        (() => { const rows = [...document.querySelectorAll('#value-flow-list .value-flow-row')];
          const kind = rows[0]?.querySelector('.value-flow-kind');
          const sections = rows.filter(row => row.classList.contains('is-section')).map(row => row.textContent);
          return {seed: rows[0]?.innerText ?? '', seedKindWhole: Boolean(kind) && kind.getBoundingClientRect().width > 0 && kind.scrollWidth <= kind.clientWidth + 1,
            sections, groups: rows.filter(row => row.classList.contains('is-group')).length,
            sources: rows.filter(row => row.classList.contains('is-source')).length,
            marked: document.querySelectorAll('#source-code .source-line[data-value-flow]').length,
            seedMarked: document.querySelectorAll('#source-code .source-line[data-value-flow="seed"]').length}; })()
        """)
      XCTAssertTrue((slice["seed"] as? String ?? "").contains("env.send"), "\(size.name): the seed is the JavaScript crossing: \(slice)")
      XCTAssertEqual(slice["seedKindWhole"] as? Bool, true, "\(size.name): the import name is visible, not cut, at this window size: \(slice)")
      // The seed is an import call with no result: every value flows into
      // it and none out, which the status says exactly.
      let sections = slice["sections"] as? [String] ?? []
      XCTAssertTrue(sections.contains(where: { $0.contains("Comes from") }), "\(size.name): the sources section leads: \(sections)")
      XCTAssertTrue(status.range(of: #"\d+ sources · 0 sinks"#, options: .regularExpression) != nil, "\(size.name): the status counts both directions: \(status)")
      XCTAssertGreaterThanOrEqual(slice["groups"] as? Int ?? 0, 3, "\(size.name): sources are grouped by kind: \(slice)")
      XCTAssertGreaterThanOrEqual(slice["sources"] as? Int ?? 0, 5, "\(size.name): sources are listed: \(slice)")
      XCTAssertGreaterThan(slice["marked"] as? Int ?? 0, 3, "\(size.name): the slice is marked in the listing: \(slice)")
      XCTAssertEqual(slice["seedMarked"] as? Int, 1, "\(size.name): the seed row is marked: \(slice)")
      // A source's path to the seed opens in place, with its connectors named.
      try await ui.click("#value-flow-list .value-flow-row.is-source .value-flow-path")
      try await ui.waitUntil("document.querySelectorAll('#value-flow-list .value-flow-row.is-step').length > 0", timeout: 30, "the path did not load")
      let path = try await ui.json("""
        (() => { const steps = [...document.querySelectorAll('#value-flow-list .value-flow-row.is-step')];
          return {steps: steps.length, edges: steps.map(step => step.querySelector('.value-flow-edge')?.textContent ?? ''),
            last: steps.at(-1)?.querySelector('.value-flow-role')?.textContent ?? ''}; })()
        """)
      XCTAssertGreaterThan(path["steps"] as? Int ?? 0, 0, "\(size.name): a path has steps: \(path)")
      XCTAssertTrue((path["edges"] as? [String] ?? []).allSatisfy { !$0.isEmpty }, "\(size.name): every step names its edge: \(path)")
      XCTAssertEqual(path["last"] as? String, "seed", "\(size.name): the path ends at the seed: \(path)")
      let panel = try await ui.json("""
        (() => { const panel = document.querySelector('#value-flow').getBoundingClientRect(), wrap = document.querySelector('#source-code-wrap').getBoundingClientRect();
          return {panel: panel.height, listing: wrap.height, below: panel.top >= wrap.bottom - 1, divider: !document.querySelector('#pane-divider-value-flow').hidden}; })()
        """)
      XCTAssertGreaterThanOrEqual(panel["listing"] as? Double ?? 0, 72, "\(size.name): the listing keeps its rows beside the panel: \(panel)")
      XCTAssertEqual(panel["below"] as? Bool, true, "\(size.name): the panel sits under the listing: \(panel)")
      XCTAssertEqual(panel["divider"] as? Bool, true, "\(size.name): the split between listing and panel is resizable: \(panel)")
      try await assertLayout(ui, "#value-flow", "\(size.name) trace value")
      try await assertInert(ui, "\(size.name) trace value")
      try await ui.screenshot("trace-value-\(size.name)")
      // Keyboard: the first link, arrows through the tree, Enter reveals a load row.
      // Every key the tree receives is recorded, so a walk that stalls says
      // whether the keys arrived and where focus and the scroller were.
      _ = try await ui.value("""
        (() => { window.__rebTraceKeys = []; const list = document.querySelector('#value-flow-list'), scroll = document.querySelector('#value-flow-scroll');
          const where = () => `${document.activeElement?.closest('.value-flow-row')?.dataset.index ?? '-'}/${scroll.scrollTop}/${scroll.scrollHeight}`;
          list.addEventListener('keydown', event => window.__rebTraceKeys.push(`${event.key}@${where()}`), true);
          list.addEventListener('focusin', () => window.__rebTraceKeys.push(`in@${where()}`), true);
          list.addEventListener('focusout', () => window.__rebTraceKeys.push(`out@${where()}`), true);
          scroll.addEventListener('scroll', () => window.__rebTraceKeys.push(`scroll@${where()}`));
          list.querySelector('.value-flow-link').focus(); return document.activeElement?.className; })()
        """)
      for _ in 0..<60 {
        let focused = try await ui.value("document.activeElement?.textContent ?? ''") as? String ?? ""
        if focused.hasPrefix("0x7e") { break }
        try await ui.key(125, "\u{F701}", modifiers: [.function, .numericPad])
      }
      let reached = try await ui.value("document.activeElement?.textContent ?? ''") as? String ?? ""
      let walk = try await ui.json("""
        (() => { const scroll = document.querySelector('#value-flow-scroll'), split = document.querySelector('#source-view-split');
          return {keys: window.__rebTraceKeys.slice(-40).join(' '), keyCount: window.__rebTraceKeys.length, focus: __rebUiProbe.describe(document.activeElement), documentFocused: document.hasFocus(),
            scrollTop: scroll.scrollTop, scrollClient: scroll.clientHeight, splitScrollTop: split.scrollTop, splitClient: split.clientHeight, splitScrollHeight: split.scrollHeight,
            rows: document.querySelectorAll('#value-flow-list .value-flow-row').length}; })()
        """)
      XCTAssertTrue(reached.hasPrefix("0x7e"), "\(size.name): arrow keys reach the load: \(reached) \(walk)")
      try await ui.key(36, "\r")
      try await ui.waitUntil("(() => { const line = document.activeElement?.closest?.('.source-line'); return line && state.sourceEditorView.view.wasm.row(Number(line.dataset.localLine))?.byte_offset === 0x7e; })()", "Enter reveals the load in Inspect")
      try await ui.waitUntil("document.activeElement.closest('.source-line').dataset.valueFlow === 'source'", "the revealed load is marked as a source")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'light', 1)")
      try await Task.sleep(nanoseconds: 600_000_000)
      try await ui.screenshot("trace-value-light-\(size.name)")
      _ = try await ui.value("(document.documentElement.dataset.theme = 'dark', 1)")
      // Graph owns the pane while it is open: the panel hides and the graph
      // keeps its height; closing it brings back the same trace.
      try await ui.click("#source-graph")
      try await ui.waitUntil("document.querySelector('#value-flow').hidden && document.querySelector('#source-graph-host').getBoundingClientRect().height > 120", timeout: 30, "Graph hides the panel and keeps its height")
      try await ui.click("#source-graph")
      try await ui.waitUntil("!document.querySelector('#value-flow').hidden && document.querySelectorAll('#value-flow-list .value-flow-row').length > 10", "closing Graph restores the trace")
      try await ui.click("#value-flow-clear")
      try await ui.waitUntil("document.querySelectorAll('#source-code .source-line[data-value-flow]').length === 0", "Clear removes the marks")
      // A store row offers its two operands before any trace.
      _ = try await ui.value("""
        (() => { const page = state.sourceEditorView.view.wasm, line = page.lineBase + page.rows.findIndex(row => row.kind === 'instruction' && row.byte_offset === 0x89);
          moveSourceWindow(line, 0, {focus: false});
          const row = document.querySelector(`#source-code [data-local-line="${line}"]`); row.scrollIntoView({block: 'center'}); row.dataset.testStore = '1'; return line; })()
        """)
      try await ui.click("#source-code [data-test-store] .source-text")
      try await ui.waitUntil("document.querySelector('#value-flow-operand').options.length === 3", "the store row offers operands 0 and 1")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("document.querySelector('#value-flow').hidden", "Hex hides the Trace value panel")
    }
  }

  // Real-size sources in the packaged app: a 24 MB bundle and a 57 MB module
  // (artifacts 950 and 951, present only when REB_RENDERED_UI_LARGE_SOURCES
  // names their directory). Prints how long each view takes to show its first
  // answer, and resident memory after it.
  @MainActor
  func test43LargeSourcesOpenWhole() async throws {
    let ui = try await prepare(windowSizes[0])
    try await show(ui, "sources")
    // The catalog loads after the screen opens; decide only once it has.
    try await ui.waitUntil("state.artifacts.length > 0", "the artifact catalog did not load")
    guard try await ui.value("state.artifacts.some(artifact => artifact.artifact_id === '951')") as? Bool == true else {
      throw XCTSkip("Set REB_RENDERED_UI_LARGE_SOURCES to a directory with bundle.js and module.wasm")
    }
    var timings: [String] = []
    func timed(_ label: String, _ step: () async throws -> Void) async throws {
      let start = Date()
      try await step()
      let seconds = Date().timeIntervalSince(start)
      let rss = try memorySample(ui, label)
      timings.append(String(format: "%@ %.2f s web=%d MiB backend=%d MiB", label, seconds, (rss["web"] ?? 0) / 1024, (rss["backend"] ?? 0) / 1024))
    }
    let artifact = { (id: String) in "state.artifacts.find(artifact => artifact.artifact_id === '\(id)')" }
    try await timed("open 24 MB bundle") {
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"950\"]", containing: "bundle")
      try await ui.waitUntil("\(artifact("950"))?.contentVerified === true && document.querySelectorAll('#source-code .source-line').length > 0",
        timeout: 300, "the bundle did not open whole")
    }
    let bytes = try await ui.value("\(artifact("950")).byte_size") as? Int ?? 0
    XCTAssertGreaterThan(bytes, 20 << 20, "the bundle is real-size: \(bytes) bytes")
    try await ui.screenshot("large-sources-bundle")
    try await timed("find every function in the bundle") {
      _ = try await ui.value("(() => { const input = document.querySelector('#source-search'); input.value = 'function'; input.dispatchEvent(new Event('input', {bubbles: true})); return true; })()")
      try await ui.waitUntil("/^[0-9,]+ of [0-9,]+ matches/.test(document.querySelector('#source-position').textContent) && !/[+]|finding/.test(document.querySelector('#source-position').textContent)",
        timeout: 300, "Find did not count the whole bundle")
    }
    let found = try await ui.value("document.querySelector('#source-position').textContent") as? String ?? ""
    try await ui.screenshot("large-sources-bundle-find")
    try await timed("open 57 MB module as hex") {
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"951\"]", containing: "module")
      try await ui.waitUntil("\(artifact("951"))?.contentVerified === true && document.querySelectorAll('#source-code .source-line').length > 0",
        timeout: 300, "the module did not open whole")
    }
    try await ui.screenshot("large-sources-module-hex")
    try await timed("first Inspect window of the module") {
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "Inspect is offered for the module")
      try await ui.click("#source-wasm")
      try await ui.waitUntil("(state.sourceEditorView?.view?.wasm?.rows ?? []).length > 0", timeout: 300, "the first Inspect window did not load")
    }
    try await ui.screenshot("large-sources-module-inspect")
    print("RENDERED_UI_LARGE_SOURCES find=\(found)\n" + timings.map { "RENDERED_UI_LARGE_SOURCES \($0)" }.joined(separator: "\n"))
  }

  // One resident-size sample from `ps`: the app, its web content process, the
  // backend and the agent's tool server. Values are KiB.
  @MainActor
  private func memorySample(_ ui: Harness, _ label: String) throws -> [String: Int] {
    guard let web = (ui.webView.value(forKey: "_webProcessIdentifier") as? NSNumber)?.int32Value else {
      throw HarnessError("WebKit did not name its web content process")
    }
    let app = ProcessInfo.processInfo.processIdentifier
    let backend = Int32(try Harness.required(ProcessInfo.processInfo.environment, "REB_RENDERED_UI_BACKEND_PID")) ?? 0
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/ps")
    process.arguments = ["-axo", "pid=,ppid=,rss=,comm="]
    let pipe = Pipe()
    process.standardOutput = pipe
    try process.run()
    let text = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    process.waitUntilExit()
    var rss: [String: Int] = [:]
    for line in text.split(separator: "\n") {
      let fields = line.split(separator: " ", maxSplits: 3, omittingEmptySubsequences: true)
      guard fields.count == 4, let pid = Int32(fields[0]), let parent = Int32(fields[1]), let value = Int(fields[2]) else { continue }
      if pid == app { rss["app"] = value }
      if pid == web { rss["web"] = value }
      if pid == backend { rss["backend"] = value }
      if parent == app && fields[3].hasSuffix("OriginTraceAPI") { rss["tool_server", default: 0] += value }
    }
    print("RENDERED_UI_AGENT_MEMORY \(label) app=\(rss["app"] ?? 0) web=\(rss["web"] ?? 0) backend=\(rss["backend"] ?? 0) tool_server=\(rss["tool_server"] ?? 0)")
    return rss
  }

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

  @MainActor
  private func restoreDarkTheme(_ ui: Harness) async throws {
    _ = try await ui.script(
      "if (document.documentElement.dataset.theme === 'light') document.querySelector('#theme-toggle').click(); return true;")
    try await ui.waitUntil("document.documentElement.dataset.theme === 'dark'", "the dark theme did not come back")
  }

  // A web content process that stops leaves an empty window. The app reloads
  // its workspace once; if it stops again soon after, it asks before reloading.
  @MainActor
  func test23WorkspaceReloadsAfterContentProcessStops() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    try await ui.resize(width: windowSizes[0].width, height: windowSizes[0].height)
    try await ui.reload(activating: false)
    let harnessURL = try XCTUnwrap(ui.webView.url)
    let reloaded = "window.__rebOutgoingDocument === undefined && document.readyState === 'complete' && typeof state === 'object' && state.requests.length > 0"
    var observation = try await stopContentProcess(ui)
    try await waitFor("the workspace to reload after its content process stopped", timeout: 10) { reloadStarted }
    observation.invalidate()
    try await ui.waitUntil(reloaded, timeout: 30, "the reloaded workspace did not show its evidence")
    XCTAssertEqual(ui.webView.url, harnessURL, "the same workspace reloads")
    try await ui.screenshot("content-process-reloaded")
    let backstop = Timer(timeInterval: 60, repeats: false) { _ in if NSApp.modalWindow != nil { NSApp.abortModal() } }
    RunLoop.main.add(backstop, forMode: .modalPanel)
    defer { backstop.invalidate() }
    observation = try await stopContentProcess(ui)
    defer { observation.invalidate() }
    do {
      try await waitFor("the repeated-stop decision") { NSApp.modalWindow != nil || reloadStarted }
      XCTAssertFalse(reloadStarted, "a second stop within 30 seconds must ask before reloading")
      let panel = try XCTUnwrap(NSApp.modalWindow)
      XCTAssertTrue(texts(panel).contains("The workspace stopped again"), "\(texts(panel))")
      try await Task.sleep(nanoseconds: 1_500_000_000)
      try ui.screenshot(window: panel, "content-process-stopped-again")
      try XCTUnwrap(button(panel, "Reload")).performClick(nil)
    } catch {
      if NSApp.modalWindow != nil { NSApp.abortModal() }
      throw error
    }
    try await waitFor("Reload to start", timeout: 10) { reloadStarted }
    try await ui.waitUntil(reloaded, timeout: 30, "Reload did not restore the workspace")
    XCTAssertEqual(ui.webView.url, harnessURL)
  }

  // Resident size of this view's WebContent process, from ps. It is a noisy
  // whole-process figure, reported beside the bounded allocations it contains.
  @MainActor
  private func webContentResidentKilobytes(_ ui: Harness) -> Int {
    guard let pid = ui.webView.value(forKey: "_webProcessIdentifier") as? Int32, pid > 0 else { return -1 }
    let process = Process()
    let pipe = Pipe()
    process.executableURL = URL(fileURLWithPath: "/bin/ps")
    process.arguments = ["-o", "rss=", "-p", String(pid)]
    process.standardOutput = pipe
    guard (try? process.run()) != nil else { return -1 }
    process.waitUntilExit()
    let text = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    return Int(text.trimmingCharacters(in: .whitespacesAndNewlines)) ?? -1
  }

  // The Sources Map paints one canvas for a whole artifact: a segmented mode
  // control, hover and keyboard cells, a thin summary, and the hex row it opens.
  @MainActor
  func test24SourcesMap() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem]", containing: "map-module")
      try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('00000000')", "the fixture module did not open as hex")
      let idleRSS = webContentResidentKilobytes(ui)
      try await clickSourceTool(ui, "#source-map")
      try await ui.waitUntil("!document.querySelector('.map-body').hidden && document.querySelector('.map-canvas').width > 0", timeout: 90, "the map did not load")
      let side = try await ui.value("document.querySelector('.map-canvas').width") as? Int ?? 0
      let openRSS = webContentResidentKilobytes(ui)
      let pressed = try await ui.value("document.querySelector('#source-map').getAttribute('aria-pressed')") as? String
      XCTAssertEqual(pressed, "true")
      let codeHidden = try await ui.value("document.querySelector('#source-code-wrap').hidden") as? Bool
      XCTAssertEqual(codeHidden, true, "\(size.name): the map replaces the code view")
      let stats = try await ui.value("document.querySelector('.map-stats').innerText") as? String ?? ""
      XCTAssertTrue(stats.contains("Hilbert \(side)×\(side)"), "\(size.name): the header states the grid: \(stats)")
      XCTAssertTrue(stats.contains("per cell"), "\(size.name): the header states the cell size: \(stats)")
      let summary = try await ui.value("document.querySelector('.map-summary').textContent") as? String ?? ""
      XCTAssertTrue(summary.contains("≥ 7.0"), "\(size.name): the threshold is stated: \(summary)")
      XCTAssertTrue(summary.contains("Segments"), "\(size.name): data segments are counted: \(summary)")
      let body = try await ui.value("document.querySelector('#source-map-view').innerText") as? String ?? ""
      for word in ["packed", "Packed", "encrypted", "Encrypted"] {
        XCTAssertFalse(body.contains(word), "\(size.name): the map draws no conclusion about \(word)")
      }
      let square = try await ui.json("(() => { const box = document.querySelector('.map-canvas').getBoundingClientRect(); return {width: box.width, height: box.height}; })()")
      XCTAssertEqual(square["width"] as? Double ?? 0, square["height"] as? Double ?? -1, accuracy: 1, "\(size.name): the map is square: \(square)")
      XCTAssertGreaterThan(square["width"] as? Double ?? 0, 150, "\(size.name): the map stays readable: \(square)")
      // The square and its legend sit inside the view, not clipped by it.
      try await assertFullyVisible(ui, ".map-frame", "\(size.name) map square")
      try await assertFullyVisible(ui, ".map-ramp", "\(size.name) map legend")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map")
      try await assertInert(ui, "\(size.name) sources map")
      try await ui.screenshot("sources-map-entropy-\(size.name)")

      try await ui.click(".map-modes [data-map-mode='kind']")
      try await ui.waitUntil("document.querySelector(\".map-modes [data-map-mode='kind']\").getAttribute('aria-pressed') === 'true' && !document.querySelector('.map-kind-legend').hidden", "kind mode did not apply")
      let legend = try await ui.value("document.querySelector('.map-kind-legend').textContent") as? String ?? ""
      XCTAssertTrue(legend.contains("data"), "\(size.name): the legend names present kinds: \(legend)")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map kind")
      try await ui.screenshot("sources-map-kind-\(size.name)")
      try await ui.click(".map-modes [data-map-mode='entropy']")

      _ = try await ui.value("document.documentElement.dataset.theme = 'light'")
      try await ui.waitUntil("document.documentElement.dataset.theme === 'light'", "light theme did not apply")
      try await ui.screenshot("sources-map-light-\(size.name)")
      try await assertLayout(ui, "#source-map-view", "\(size.name) sources map light")
      _ = try await ui.value("document.documentElement.dataset.theme = 'dark'")

      _ = try await ui.value("document.querySelector('.map-canvas').focus()")
      let before = try await ui.value("document.querySelector('.map-cell-focus').hidden") as? Bool
      try await ui.key(124, "\u{F703}") // Right arrow moves the visible focused cell.
      try await ui.waitUntil("!document.querySelector('.map-cell-focus').hidden", "the keyboard cell did not appear (was hidden: \(String(describing: before)))")
      let announced = try await ui.value("document.querySelector('#source-map-view .map-announce').textContent") as? String ?? ""
      XCTAssertTrue(announced.contains("entropy"), "\(size.name): the focused cell is announced: \(announced)")
      try await ui.screenshot("sources-map-focus-\(size.name)")
      try await ui.key(36, "\r") // Enter opens the bytes.
      try await ui.waitUntil("document.querySelector('#source-map-view').hidden && !document.querySelector('#source-code-wrap').hidden", "Enter did not open the bytes")
      let position = try await ui.value("document.querySelector('#source-position').innerText") as? String ?? ""
      XCTAssertTrue(position.contains("hex row"), "\(size.name): Sources lands at the byte: \(position)")
      let releasedWidth = try await ui.value("document.querySelector('.map-canvas').width") as? Int
      XCTAssertEqual(releasedWidth, 0, "\(size.name): the bitmap is released")
      print("RENDERED_UI_MAP_RSS \(size.name) idle_kb=\(idleRSS) open_kb=\(openRSS) released_kb=\(webContentResidentKilobytes(ui)) side=\(side)")
    }
  }

  // Narrowing the window with a Wasm module open keeps Inspect, Graph, Map and
  // More on one toolbar row that the code view never covers; widening it back
  // leaves no blank band. The toolbar's grid row once kept its old height after
  // a width change, so a wrapped second row slid under the code.
  @MainActor
  func test24bSourcesToolbarAfterResize() async throws {
    let ui = try await prepare(windowSizes[0])
    try await show(ui, "sources")
    try await ui.click("#source-tree [role=treeitem]", containing: "map-module")
    try await ui.waitUntil("(document.querySelector('#source-code')?.innerText ?? '').includes('00000000')", "the fixture module did not open as hex")
    let measure = """
      (() => {
        const bar = document.querySelector('.source-editor-toolbar'), menu = document.querySelector('.source-more-menu');
        const top = bar.getBoundingClientRect().top;
        const rows = [...bar.querySelectorAll(':scope > *')].filter(c => c.getClientRects().length && getComputedStyle(c).position !== 'absolute');
        const tools = ['#source-wasm', '#source-graph', '#source-map', '#source-more'].map(s => document.querySelector(s)).filter(t => !menu.contains(t));
        return {height: bar.getBoundingClientRect().height, content: Math.max(...rows.map(c => c.getBoundingClientRect().bottom)) - top,
          rowTops: new Set(tools.map(t => Math.round(t.getBoundingClientRect().top))).size};
      })()
      """
    for (step, size) in [("narrowed", windowSizes[1]), ("widened", windowSizes[0])] {
      try await ui.resize(width: size.width, height: size.height)
      let toolbar = try await ui.json(measure)
      XCTAssertEqual(toolbar["rowTops"] as? Int, 1, "\(step): the toolbar commands share one row: \(toolbar)")
      // The row holds its content and 4 px of padding plus the 1 px border, nothing more.
      let spare = (toolbar["height"] as? Double ?? 0) - (toolbar["content"] as? Double ?? 0)
      XCTAssertEqual(spare, 5, accuracy: 2, "\(step): the toolbar row matches its content: \(toolbar)")
      try await assertLayout(ui, "#screen-sources", "\(step) sources toolbar with a Wasm module")
      try await ui.screenshot("sources-toolbar-wasm-\(step)")
    }
  }

  // The panel sits inside the workspace beside the sidebar and under the
  // titlebar, with nothing clipped, its actions in view and its focus shown.
  @MainActor
  private func assertStartPanelFits(_ ui: Harness, _ context: String) async throws {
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
    let advancedKeys = ["request-stacks", "promise-stacks", "wasm-dispatch", "wasm-every-record", "ignore-debugger-statements", "native-debugger",
                        "document-start", "canvas-images", "browser-internal", "extension-traffic"]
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
        XCTAssertEqual(defaults as? [String: Bool], ["fresh-profile": false, "request-stacks": true, "promise-stacks": false, "wasm-dispatch": true,
          "wasm-every-record": false,
          "ignore-debugger-statements": true, "native-debugger": false, "document-start": true, "canvas-images": true, "browser-internal": false,
          "extension-traffic": false],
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

      // Choose: Promise stacks brings request stacks with it, and loses them
      // with them; Wasm off, browser-internal traffic on, Fresh profile, and
      // the pausing debugger experiment, which says what pausing does.
      try await openStartPanel(ui)
      try await ui.click("#session-panel-advanced")
      try await ui.click("#session-panel-option-request-stacks")
      try await ui.click("#session-panel-option-promise-stacks")
      var chosen = try await ui.json(checked)
      XCTAssertEqual(chosen["request-stacks"] as? Bool, true, "Promise stacks turns request stacks on: \(chosen)")
      try await ui.click("#session-panel-option-request-stacks")
      chosen = try await ui.json(checked)
      XCTAssertEqual(chosen["promise-stacks"] as? Bool, false, "request stacks off takes Promise stacks with them: \(chosen)")
      for key in ["request-stacks", "promise-stacks", "wasm-dispatch", "browser-internal", "native-debugger", "fresh-profile"] {
        try await ui.click("#session-panel-option-\(key)")
      }
      let count = try await ui.value("document.querySelector('#session-panel-advanced').innerText") as? String ?? ""
      XCTAssertTrue(count.contains("4 changed"), "the toggle counts the changed options: \(count)")
      let fresh = try await panelText(ui)
      XCTAssertTrue(fresh.contains("The research profile is left as it is"), "Fresh profile says what it leaves: \(fresh)")
      XCTAssertTrue(fresh.contains("Pausing debugger (experiment)") && fresh.contains("the page can detect it")
        && fresh.contains("never for passive observation"), "the experiment says what pausing does: \(fresh)")
      try await assertStartPanelFits(ui, "start panel chosen options")
      try await ui.screenshot("start-panel-options-chosen")
      try await ui.click("#session-panel .session-panel-mode[data-mode='metadata']")
      try await startFails("chosen")

      // Saved for the next app run as chosen, except Fresh profile, which is
      // for this run only: a later run's automatic session keeps the sign-ins.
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

      // The defaults again, saved, for the tests that follow.
      try await ui.click("#session-panel .session-panel-mode[data-mode='content']")
      for key in ["promise-stacks", "wasm-dispatch", "browser-internal", "fresh-profile"] {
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
      }
    } catch {
      try? await returnToHarness(ui, harnessURL)
      throw error
    }
    try await returnToHarness(ui, harnessURL)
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
        // Beside the footer's header gaps item: its breakdown opens in the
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
      for id in order.dropFirst() + [order[0]] {
        try nativeKey(settings, 48, "\t")
        let focused = settings.firstResponder as? NSButton
        XCTAssertEqual(focused?.identifier?.rawValue, id, "Tab order")
        XCTAssertEqual(focused?.cell?.showsFirstResponder, true, "\(id) draws its focus ring")
      }
      try nativeKey(settings, 48, "\u{19}", modifiers: .shift)
      XCTAssertEqual((settings.firstResponder as? NSButton)?.identifier?.rawValue, "settings-data-sharing", "Shift-Tab goes back")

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
  private func settingsWindow() async throws -> NSWindow {
    let find = { NSApp.windows.first { $0.identifier?.rawValue == "origin-trace-settings" } }
    try await waitFor("Settings did not open") { find()?.isVisible == true }
    return try XCTUnwrap(find())
  }

  @MainActor
  private func settingsView<View: NSView>(_ window: NSWindow, _ id: String) throws -> View {
    let found = views(try XCTUnwrap(window.contentView)).first { $0.identifier?.rawValue == id || $0.accessibilityIdentifier() == id }
    return try XCTUnwrap(found as? View, "Settings has no \(id)")
  }

  // Window captures read what the window server last composited: a window
  // still ordering in has nothing to capture yet, and a scrolled position
  // shows only once it is drawn and flushed. So the control a screenshot is
  // about is scrolled into view and drawn, and the capture is retried
  // briefly.
  @MainActor
  private func settingsScreenshot(_ ui: Harness, _ window: NSWindow, _ name: String, showing view: NSView? = nil) async throws {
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
  private func nativeKey(_ window: NSWindow, _ code: UInt16, _ characters: String, modifiers: NSEvent.ModifierFlags = []) throws {
    for type in [NSEvent.EventType.keyDown, .keyUp] {
      guard let event = NSEvent.keyEvent(
        with: type, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, characters: characters,
        charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)
      else { throw HarnessError("Could not create a key event") }
      window.sendEvent(event)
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

  // A Wasm function renamed once shows everywhere it appears: the Inspect
  // header and the call row that targets it, the Graph function list and
  // title. The captured identity stays visible beside it.
  @MainActor
  func test39WasmFunctionNames() async throws {
    for size in windowSizes {
      let ui = try await prepare(size)
      try await show(ui, "sources")
      try await ui.click("#source-tree [role=treeitem][data-artifact-id=\"420\"]")
      try await ui.waitUntil("!document.querySelector('#source-wasm').hidden", "\(size.name): Inspect is offered for the module")
      try await ui.click("#source-wasm")
      let header = ".source-line[data-wasm-function='1']:not([data-wasm-target]):not([data-wasm-body])"
      try await ui.waitUntil("document.querySelector(\"\(header) .wasm-function-rename\") !== null", "\(size.name): the helper's header row has a rename control")
      try await ui.click("\(header) .wasm-function-rename")
      try await ui.waitUntil("document.activeElement === document.querySelector('#source-name-host input')", "\(size.name): the editor took focus")
      // Select-all then type: the name may already exist from the other size.
      try await ui.key(0, "a", modifiers: [.command])
      try await ui.type("encode_payload")
      try await ui.key(36, "\r")
      try await ui.waitUntil("""
        (document.querySelector("\(header) .wasm-function-name")?.textContent === 'encode_payload') &&
          document.querySelector('#source-name-host form') === null
        """, timeout: 15, "\(size.name): the header did not show the saved name")
      let listing = try await ui.json("""
        (() => { const call = document.querySelector(".source-line[data-wasm-target][data-wasm-function='1']");
          const row = document.querySelector("\(header)");
          return {captured: row.querySelector('.source-text').textContent, call: call?.querySelector('.wasm-function-target')?.textContent ?? null,
            italic: getComputedStyle(row.querySelector('.wasm-function-name')).fontStyle, focus: document.activeElement?.className ?? ''}; })()
        """)
      XCTAssertTrue((listing["captured"] as? String ?? "").contains("func 1"), "\(size.name): the captured header stays: \(listing)")
      XCTAssertEqual(listing["call"] as? String, "encode_payload", "\(size.name): the call row names its callee: \(listing)")
      XCTAssertEqual(listing["italic"] as? String, "italic", "\(size.name): a name reads as a researcher name: \(listing)")
      // F2 after a click on the call row names its callee: rows take no
      // focus, so the code view resolves the row under the cursor.
      try await ui.click(".source-line[data-wasm-target][data-wasm-function='1'] .source-text")
      try await ui.key(120, "\u{F705}", modifiers: [.function])
      try await ui.waitUntil("document.querySelector('#source-name-host input')?.getAttribute('aria-label') === 'Researcher name for func 1'",
        "\(size.name): F2 on the call row did not open the callee's editor")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-name-host form') === null", "\(size.name): Escape did not close the editor")
      try await assertLayout(ui, "#screen-sources", "\(size.name) Wasm names in Inspect")
      try await assertInert(ui, "\(size.name) Wasm names in Inspect")
      try await ui.screenshot("wasm-names-inspect-\(size.name)")
      // The Graph opens the largest body (func 2); the list shows both names.
      try await ui.click("#source-graph")
      try await ui.waitUntil("(document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('block')", timeout: 30, "\(size.name): the graph did not lay out")
      try await ui.click("#source-graph-host .block-graph-fn-wrap button[aria-haspopup]")
      try await ui.waitUntil("document.querySelectorAll('#source-graph-host .block-graph-fn-row').length === 2", "\(size.name): the function list did not open")
      let list = try await ui.json("""
        ({rows: [...document.querySelectorAll('#source-graph-host .block-graph-fn-row')].map(row => ({name: row.querySelector('.block-graph-fn-name').textContent,
          analyst: row.querySelector('.block-graph-fn-analyst')?.textContent ?? null}))})
        """)
      let rows = list["rows"] as? [[String: Any]] ?? []
      XCTAssertEqual(rows.first?["analyst"] as? String, "encode_payload", "\(size.name): the list shows the name beside func 1: \(rows)")
      XCTAssertEqual(rows.first?["name"] as? String, "func 1", "\(size.name): the captured identity stays: \(rows)")
      // The open popover covers the graph by design, so only the popover
      // itself is checked while it is open; the host is checked once it closes.
      try await assertLayout(ui, "#source-graph-host .block-graph-fn-menu", "\(size.name) Wasm names in the function list")
      let menu = try await ui.json("""
        (() => { const box = document.querySelector('#source-graph-host .block-graph-fn-menu').getBoundingClientRect();
          return {inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight}; })()
        """)
      XCTAssertEqual(menu["inside"] as? Bool, true, "\(size.name): the function list stays in the window: \(menu)")
      try await ui.screenshot("wasm-names-function-list-\(size.name)")
      try await ui.click("#source-graph-host .block-graph-fn-row", containing: "func 1")
      try await ui.waitUntil("""
        document.querySelector('#source-graph-host .block-graph-analyst-name')?.textContent === 'encode_payload' &&
          document.querySelector('#source-graph-host .block-graph-fn-menu') === null
        """, "\(size.name): the Graph title did not show the name")
      try await assertLayout(ui, "#source-graph-host", "\(size.name) Wasm names in the Graph")
      // The Graph moves to func 2 while the last clicked Inspect row is the
      // call into func 1: F2 on the graph names the function it draws,
      // wherever the click left focus inside the editor; Escape closes it.
      try await ui.click("#source-graph-host button[aria-label='Next function']")
      try await ui.waitUntil("""
        (document.querySelector('#source-graph-host .block-graph-title')?.textContent ?? '') === 'run' &&
          (document.querySelector('#source-graph-host .block-graph-stats')?.textContent ?? '').includes('block')
        """, timeout: 30, "\(size.name): the Graph did not move to func 2")
      try await ui.click("#source-graph-host .block-graph-canvas")
      // Where focus sits when F2 is pressed, so a failure names the element
      // that took the key.
      let focusAtF2 = try await ui.json("""
        (() => { const a = document.activeElement, box = document.querySelector('#source-graph-host .block-graph-canvas').getBoundingClientRect();
          const at = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
          const name = e => e ? `${e.tagName.toLowerCase()}#${e.id}.${String(e.className)}` : null;
          return {active: name(a), label: a?.getAttribute?.('aria-label') ?? null, function: a?.dataset?.wasmFunction ?? null,
            rects: a?.getClientRects?.().length ?? 0, insideHidden: Boolean(a?.closest?.('[hidden]')), atClickPoint: name(at),
            graphFunction: document.querySelector('#source-graph-host').dataset.wasmFunction ?? null}; })()
        """)
      try await ui.key(120, "\u{F705}", modifiers: [.function])
      try await ui.waitUntil("""
        document.querySelector('#source-name-host input')?.getAttribute('aria-label') === 'Researcher name for run (func 2)' &&
          document.querySelector('#source-name-host input')?.value === ''
        """, "\(size.name): F2 did not open the editor for the Graph's function; focus at F2: \(focusAtF2)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("document.querySelector('#source-name-host form') === null", "\(size.name): Escape did not close the editor")
      try await assertLayout(ui, "#screen-sources", "\(size.name) Wasm names in the Graph")
      try await ui.screenshot("wasm-names-graph-\(size.name)")
      try await lightScreenshot(ui, "wasm-names-graph", size.name, scope: "#screen-sources")
      try await ui.click("#source-graph")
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
        "\(size.name): the footer did not show its header gaps")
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
      XCTAssertEqual(footer["label"] as? String, "2 header gaps", "\(size.name): \(footer)")
      XCTAssertEqual((footer["grows"] as? NSNumber)?.doubleValue ?? -1, 0,
        "\(size.name): the gaps item adds no footer line: \(footer)")
      XCTAssertEqual(footer["cut"] as? Bool, false, "\(size.name): the footer is not cut off: \(footer)")
      XCTAssertFalse((footer["status"] as? String ?? "").contains("not retained"),
        "\(size.name): the reasons are in the breakdown, not the status: \(footer)")
      try await assertLayout(ui, "#screen-traffic .request-window", "\(size.name) header gaps item")
      _ = try await ui.value("document.querySelector('#request-header-gaps').focus()")
      try await ui.key(49, " ")
      try await ui.waitUntil("document.querySelector('#request-header-gaps-detail')?.hidden === false",
        "\(size.name): Space did not open the header gaps")
      let breakdown = try await ui.json("""
        ({expanded: document.querySelector('#request-header-gaps').getAttribute('aria-expanded'),
          items: [...document.querySelectorAll('#request-header-gaps-detail li')].map(item => item.textContent)})
        """)
      XCTAssertEqual(breakdown["expanded"] as? String, "true", "\(size.name): \(breakdown)")
      XCTAssertEqual(breakdown["items"] as? [String] ?? [],
        ["1 header block not retained (older header budget)", "1 request without final headers (HTTP cache)"],
        "\(size.name): the breakdown names each gap and why: \(breakdown)")
      try await ui.screenshot("traffic-header-gaps-\(size.name)")
      try await ui.key(53, "\u{1b}")
      try await ui.waitUntil("""
        document.querySelector('#request-header-gaps-detail')?.hidden === true &&
          document.activeElement === document.querySelector('#request-header-gaps')
        """, "\(size.name): Escape did not close the header gaps and return focus")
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

  // Backend opens from the sidebar at both sizes, reads the session's map once,
  // and lays out its tabs, lists and detail without clipping. Arrow keys move
  // between the tabs and between hosts, and the selection follows; captured
  // host names stay text. The rail keeps every workspace and action inside the
  // minimum window.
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
