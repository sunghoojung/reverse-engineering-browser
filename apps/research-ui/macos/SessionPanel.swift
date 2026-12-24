import Cocoa
import WebKit

// The native half of the in-window live session panel. The page draws the
// choices; this side decides what the panel shows, accepts a choice only while
// that decision is open, validates the capture mode, and keeps the saved
// invocation sites the next capture arms. As with the agent bridge, only the
// exact main document the app loaded can ask. The page has no Keychain
// choice: a session it starts or retries always uses the mock Keychain. A
// start names its mode, and nothing more about content: a Content session
// keeps every body whole. Every start names its session options
// (LiveSessionOptions): the browser profile and the native switches that were
// otherwise only environment variables.
//
// Site labels and source URLs reach the page only to be drawn as text, as the
// backend's saved-site route already serves them to the live workspace. The
// page sends back an index, never a URL, and nothing here logs or stores them.
@MainActor
final class NativeSessionPanel: NSObject, WKScriptMessageHandlerWithReply {
  static let handlerName = "rebSession"

  // What the panel shows. Choose and Failed are open decisions: until one is
  // answered nothing starts a session behind it. Starting and Failed carry the
  // session's resolved content switches and name its mode; a Retry starts from
  // that same value.
  enum Content: Equatable {
    case hidden
    case choose(mode: LiveCaptureMode)
    case starting(LiveCaptureContent)
    case failed(LiveSessionCoordinator.Failure, LiveCaptureContent)
  }

  enum Choice {
    case start(LiveCaptureMode, LiveSessionOptions)
    case retry
    case offline
    // The page's Start a session: what New Live Session in the menu does.
    case new
    // Open an ended session's folder in the offline workspace.
    case review(URL)
  }

  var content = Content.hidden {
    didSet {
      guard content != oldValue else { return }
      answered = false
      if case .choose = content, !isChoosing(oldValue) { reloadSites() }
      publish()
    }
  }

  // One short line beside the mode control saying why it is preselected, or
  // nil. Drawn as text.
  var modeNote: String? {
    didSet { if modeNote != oldValue, isChoosing(content) { publish() } }
  }

  // The session options a start offers, and those of the session starting or
  // ended: set before the content that shows them.
  var options = LiveSessionOptions.defaults {
    didSet { if options != oldValue, content != .hidden { publish() } }
  }

  // The options and the mode an environment variable holds for this app run
  // (Preferences.swift, Precedence). The page shows them held, without naming
  // the switch, and a start cannot change them.
  var held: Set<String> = [] {
    didSet { if held != oldValue, content != .hidden { publish() } }
  }
  var modeHeld = false {
    didSet { if modeHeld != oldValue, isChoosing(content) { publish() } }
  }

  // Data sharing for the session on screen, which the page names in the
  // titlebar while it is on, as it names the saved invocation sites
  // (Preferences.swift, SessionSharing). It rides on every state, the hidden
  // one included, because this page always keeps a request waiting.
  struct Sharing: Equatable {
    var on = false
    var saved = false
  }
  var sharing = Sharing() {
    didSet { if sharing != oldValue { publish() } }
  }
  // No session runs, so the page may offer to start one. Rides on every state,
  // as sharing does.
  var canStart = false {
    didSet { if canStart != oldValue { publish() } }
  }
  // The titlebar label opens Settings.
  var openSettings: (() -> Void)?

  // The persistent research profile the next session opens unless Fresh
  // profile is chosen, shown so the researcher knows where logins live.
  var researchProfile: URL?

  var decisionOpen: Bool {
    switch content {
    case .choose, .failed: return true
    case .hidden, .starting: return false
    }
  }

  // Called after the reply, so a choice that replaces the document never
  // answers a page that is already leaving.
  var decide: ((Choice) -> Void)?

  // Settings saved new capture defaults. An open start choice takes only the
  // defaults that changed, keeping every other choice made in it and its
  // per-session choices (Fresh profile, the pausing debugger, complete
  // recording: `saved` false in the options state), and names what it took
  // (session_panel.js adoptChangedDefaults). A Start sent before the page saw
  // them is refused.
  // Starting and failed panels keep the session they name: Retry repeats it.
  func adoptSavedDefaults(mode: LiveCaptureMode, options: LiveSessionOptions) {
    guard case .choose = content, !answered else { return }
    self.options = options
    content = .choose(mode: mode)
    defaultsRevision += 1
    publish()
  }

  private weak var webView: WKWebView?
  private let siteStoreURL: URL
  private var trustedURL: URL?
  private var documentReady = false
  private let outbox = NativePageOutbox()
  private var sites = InvocationSiteSet.State.empty
  // Counts reads of the site file, so a Remove names the list the page saw.
  private var siteGeneration = 0
  private var siteNotice: String?
  // A choice was accepted for the decision on screen; a second click or a
  // second page cannot answer it again before the app acts on the first.
  private var answered = false
  // Counts the capture defaults Settings sent to an open start choice. The
  // page adopts them when it changes and sends it back with Start, so a
  // Start made with values Settings has since replaced is refused.
  private var defaultsRevision = 0

  init(webView: WKWebView, siteStoreURL: URL) {
    self.webView = webView
    self.siteStoreURL = siteStoreURL
    super.init()
  }

  func prepareForLoad(_ url: URL) {
    navigationWillStart()
    trustedURL = url
  }

  func navigationWillStart() {
    documentReady = false
    outbox.reset()
  }

  func navigationDidFinish(_ view: WKWebView) {
    documentReady = view === webView && trustedURL != nil && view.url == trustedURL
    publish()
  }

  func userContentController(
    _ userContentController: WKUserContentController, didReceive message: WKScriptMessage,
    replyHandler: @escaping (Any?, String?) -> Void
  ) {
    guard message.name == Self.handlerName,
      message.webView === webView, message.frameInfo.isMainFrame,
      let trustedURL, webView?.url == trustedURL,
      message.frameInfo.request.url == trustedURL, originMatches(message, trustedURL),
      let body = message.body as? [String: Any], let op = body["op"] as? String,
      // The page asks for states as it loads; the first is posted once the
      // load finishes.
      documentReady || op == "events"
    else {
      replyHandler(nil, "The live session panel is unavailable outside the application document.")
      return
    }
    if op == "events" {
      guard let page = body["page"] as? String, (1...64).contains(page.count) else {
        replyHandler(nil, "Malformed request for states.")
        return
      }
      outbox.wait(page: page, replyHandler)
      return
    }
    do {
      let (reply, choice) = try handle(op, body)
      outbox.answer(replyHandler, reply, nil)
      if let choice { Task { @MainActor [weak self] in self?.decide?(choice) } }
    } catch let failure as SessionPanelRefusal {
      outbox.answer(replyHandler, nil, failure.message)
      publish()
    } catch {
      outbox.answer(replyHandler, nil, error.localizedDescription)
    }
  }

  // The custom app scheme is already scoped by the exact URL above.
  private func originMatches(_ message: WKScriptMessage, _ trusted: URL) -> Bool {
    guard trusted.scheme == "http" else { return true }
    let origin = message.frameInfo.securityOrigin
    let brackets = CharacterSet(charactersIn: "[]")
    return origin.protocol == "http"
      && origin.host.trimmingCharacters(in: brackets) == trusted.host?.trimmingCharacters(in: brackets)
      && origin.port == trusted.port
  }

  private func handle(_ op: String, _ body: [String: Any]) throws -> (Any?, Choice?) {
    // Review opens a recorded folder and starts nothing. The unsaved-work
    // guard can decline it or an alert can refuse it, so it leaves the ended
    // panel open to ask again instead of answering the decision.
    if ["start", "retry", "offline"].contains(op) {
      guard !answered else { throw SessionPanelRefusal("This choice is already being handled.") }
    }
    let accept = { (choice: Choice) -> (Any?, Choice?) in
      self.answered = true
      return (["ok": true], choice)
    }
    switch op {
    case "state":
      return (state(), nil)
    case "openSettings":
      openSettings?()
      return (["ok": true], nil)
    case "new":
      // Opens the choices and starts nothing. The unsaved-work guard can
      // decline it, so it answers no decision.
      guard content == .hidden, canStart else { throw SessionPanelRefusal("A session is already open or starting.") }
      return (["ok": true], .new)
    case "start":
      guard case .choose = content else { throw SessionPanelRefusal("This start choice is no longer open.") }
      // The session options, then the mode alone (LivePanelStart.parse).
      var start = body
      let chosen: LiveSessionOptions
      switch LiveSessionOptions.parse(start.removeValue(forKey: "options")) {
      case .success(let options): chosen = options
      case .failure(let refusal): throw SessionPanelRefusal(refusal.message)
      }
      let seenDefaults = start.removeValue(forKey: "defaults")
      switch LivePanelStart.parse(start) {
      case .success(let start):
        guard !(modeHeld && start.mode == .content) else {
          throw SessionPanelRefusal("Metadata only is held for this app run; Settings says why.")
        }
        // A recording keeps request content, which only Content capture has.
        guard !((chosen.completeRecording || chosen.lightRecording) && start.mode != .content) else {
          throw SessionPanelRefusal("\(chosen.lightRecording ? "Light" : "Complete") recording keeps request content, so it needs Content capture.")
        }
        guard (seenDefaults as? NSNumber)?.intValue == defaultsRevision else {
          throw SessionPanelRefusal("Settings changed the capture defaults, and the panel shows them now. Check them, then start again.")
        }
        return accept(.start(start.mode, chosen))
      case .failure(let refusal): throw SessionPanelRefusal(refusal.message)
      }
    case "retry":
      guard case .failed = content else { throw SessionPanelRefusal("There is no failed session to retry.") }
      return accept(.retry)
    case "offline":
      guard decisionOpen else { throw SessionPanelRefusal("There is no session choice open.") }
      return accept(.offline)
    case "review":
      guard case .failed(let failure, _) = content, failure.afterStartup, let folder = failure.sessionDirectory else {
        throw SessionPanelRefusal("There is no ended session to review.")
      }
      return (["ok": true], .review(folder))
    case "removeSite", "clearSites":
      guard isChoosing(content) else { throw SessionPanelRefusal("Saved functions change only before a session starts.") }
      guard (body["generation"] as? NSNumber)?.intValue == siteGeneration else {
        throw SessionPanelRefusal("The saved functions changed; review the list again.")
      }
      // Sources or another app run may have rewritten the file since it was
      // read; never write over a list the page did not see.
      guard InvocationSiteSet.load(siteStoreURL) == sites else {
        reloadSites()
        throw SessionPanelRefusal("The saved functions changed; review the list again.")
      }
      guard case .saved(var saved) = sites else {
        if op == "clearSites", case .unreadable = sites {
          save([])
          return (state(), nil)
        }
        throw SessionPanelRefusal("There are no saved functions to change.")
      }
      if op == "removeSite" {
        guard let number = body["index"] as? NSNumber, number.doubleValue == Double(number.intValue),
          case let index = number.intValue, saved.indices.contains(index)
        else {
          throw SessionPanelRefusal("That saved function is no longer listed.")
        }
        saved.remove(at: index)
      } else {
        saved = []
      }
      save(saved)
      return (state(), nil)
    default:
      throw SessionPanelRefusal("Unknown live session request.")
    }
  }

  private func isChoosing(_ value: Content) -> Bool {
    if case .choose = value { return true }
    return false
  }

  private func reloadSites() {
    sites = InvocationSiteSet.load(siteStoreURL)
    siteGeneration += 1
  }

  private func save(_ saved: [InvocationSiteSet.Site]) {
    do {
      try InvocationSiteSet.write(saved, to: siteStoreURL)
      siteNotice = nil
    } catch {
      siteNotice = "The saved functions could not be changed: \(error.localizedDescription)"
    }
    reloadSites()
    publish()
  }

  private func state() -> [String: Any] {
    var value = panelState()
    value["sharing"] = ["on": sharing.on, "saved": sharing.saved]
    value["canStart"] = canStart && content == .hidden
    return value
  }

  private func panelState() -> [String: Any] {
    let modes = [LiveCaptureMode.content, .metadata].map { ["id": $0.rawValue, "title": $0.title] }
    switch content {
    case .hidden:
      return ["panel": "hidden"]
    case .starting(let session):
      return ["panel": "starting", "mode": session.mode.rawValue, "modes": modes, "options": options.panelState(held: held)]
    case .choose(let mode):
      var value: [String: Any] = [
        "panel": "choose", "mode": mode.rawValue, "modes": modes, "sites": siteState(), "defaults": defaultsRevision,
      ]
      if let modeNote { value["modeNote"] = modeNote }
      if modeHeld { value["modeHeld"] = true }
      value["options"] = options.panelState(held: held)
      if let researchProfile { value["researchProfile"] = (researchProfile.path as NSString).abbreviatingWithTildeInPath }
      return value
    case .failed(let failure, let session):
      return [
        "panel": "failed", "mode": session.mode.rawValue, "modes": modes,
        "failure": [
          "title": failure.afterStartup ? "Live session ended" : "Live session unavailable",
          "message": failure.message, "afterStartup": failure.afterStartup,
          "reviewable": failure.afterStartup && failure.sessionDirectory != nil,
          "endedNormally": failure.endedNormally,
        ],
        "options": options.panelState(held: held),
      ]
    }
  }

  private func siteState() -> [String: Any] {
    var result: [String: Any] = ["generation": siteGeneration, "limit": InvocationSiteSet.limit]
    if let siteNotice { result["notice"] = siteNotice }
    switch sites {
    case .empty:
      result["state"] = "empty"
      result["items"] = []
    case .unreadable:
      result["state"] = "unreadable"
      result["items"] = []
    case .saved(let saved):
      result["state"] = "saved"
      result["items"] = saved.map { site -> [String: Any] in
        ["label": site.label, "sourceURL": site.sourceURL ?? NSNull()]
      }
    }
    return result
  }

  // State reaches the page as data in the answer to its request for states
  // (NativePageOutbox), never as script.
  private func publish() {
    let value = state()
    guard documentReady, JSONSerialization.isValidJSONObject(value) else { return }
    outbox.post(value)
  }
}

struct SessionPanelRefusal: Error {
  let message: String
  init(_ message: String) { self.message = message }
}
