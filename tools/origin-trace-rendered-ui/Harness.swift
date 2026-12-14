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
