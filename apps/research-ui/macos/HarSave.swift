import Foundation

enum RequestHarSaveError: LocalizedError {
  case invalidPayload

  var errorDescription: String? { "Invalid HAR save request." }
}

// The page's request to save the backend's HAR of Traffic rows. The page names
// only which rows: the path is fixed, and every query key is one that
// export_requests_har reads (protocol/openapi.json).
struct RequestHarSave {
  static let format = "reb-request-har-save-v1"
  static let path = "/api/requests/har"
  static let keys: Set<String> = [
    "rows", "credential_values", "through", "sort", "order", "q", "tab_id", "domain", "type", "named",
    "failed", "invert", "hide_internal", "third_party", "from_ns", "to_ns",
  ]

  let query: String
  let filename: String
  let credentialValues: Bool

  static func decode(_ body: Any) throws -> RequestHarSave {
    guard let payload = body as? [String: Any],
      Set(payload.keys) == Set(["format", "query", "filename"]),
      payload["format"] as? String == format,
      let query = payload["query"] as? String, let filename = payload["filename"] as? String,
      // A query the parser had to re-encode is not one the page built with URLSearchParams.
      let components = URLComponents(string: "http://127.0.0.1/?" + query), components.percentEncodedQuery == query,
      let items = components.queryItems, !items.isEmpty,
      items.allSatisfy({ keys.contains($0.name) }), Set(items.map(\.name)).count == items.count
    else { throw RequestHarSaveError.invalidPayload }
    // A suggested name only; the panel's choice is the destination.
    let suggested = filename.range(of: #"^[a-z][a-z.-]{0,63}\.har$"#, options: .regularExpression) != nil
    return RequestHarSave(query: query, filename: suggested ? filename : "requests.har",
      credentialValues: items.contains { $0.name == "credential_values" && $0.value == "1" })
  }
}

// The archive's closing _reb object, its last member: whether nothing is
// missing, how many entries it holds, how many of them lack something, and why
// an export stopped early.
struct RequestHarSummary {
  let complete: Bool
  let entries: Int
  let incompleteEntries: Int
  let error: String?

  static func read(_ file: URL) -> RequestHarSummary? {
    guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
    defer { try? handle.close() }
    guard let size = try? handle.seekToEnd() else { return nil }
    // The object holds counts, one per missing part and reason, the index position and one message.
    let tail = min(size, 1 << 20)
    guard (try? handle.seek(toOffset: size - tail)) != nil, let data = try? handle.readToEnd(),
      let marker = data.range(of: Data(#"],"_reb":"#.utf8), options: .backwards),
      data.suffix(2).elementsEqual("}}".utf8), marker.upperBound <= data.endIndex - 2,
      let object = (try? JSONSerialization.jsonObject(with: Data(data[marker.upperBound..<(data.endIndex - 2)]))) as? [String: Any],
      object["format"] as? String == "reb-request-har-v1",
      let complete = object["complete"] as? Bool, let entries = object["entries"] as? Int
    else { return nil }
    return RequestHarSummary(complete: complete, entries: entries,
      incompleteEntries: object["incomplete_entries"] as? Int ?? 0, error: object["error"] as? String)
  }
}

#if canImport(Cocoa) && canImport(WebKit)
import Cocoa
import UniformTypeIdentifiers
import WebKit

// A page cannot select a path. Only the owned, fully loaded main document may
// request a panel, and only a current panel approval may write the Traffic HAR
// the backend streams to it.
final class NativeHarSave: NSObject, WKScriptMessageHandlerWithReply {
  static let handlerName = "rebRequestExport"
  private struct Request {
    let id: UUID
    let generation: UInt64
    let save: RequestHarSave
    let panel: NSSavePanel
    let reply: (Any?, String?) -> Void
  }

  // Streams the backend's answer for the trusted document's path and query to
  // a file; nil on success, else a message without paths. Set by the app.
  var download: ((_ document: URL, _ path: String, _ query: String, _ destination: URL,
    _ done: @escaping (String?) -> Void) -> Void)?

  private weak var webView: WKWebView?
  private weak var window: NSWindow?
  private var trustedURL: URL?
  private var documentReady = false
  private var generation: UInt64 = 0
  private var pending: Request?
  private var downloading = false
  private var closeObserver: NSObjectProtocol?
  private var smokePanelObserver: ((NSSavePanel) -> Void)?
  private var smokeWriteObserver: ((URL) -> Void)?
  private var smokeReplyObserver: ((String) -> Void)?

  init(webView: WKWebView, window: NSWindow) {
    self.webView = webView
    self.window = window
    super.init()
    closeObserver = NotificationCenter.default.addObserver(
      forName: NSWindow.willCloseNotification, object: window, queue: .main
    ) { [weak self] _ in self?.navigationWillStart() }
  }

  deinit {
    if let closeObserver { NotificationCenter.default.removeObserver(closeObserver) }
  }

  // Native-only test observers. They are never populated outside the explicit
  // packaged smoke mode, and do not add any JavaScript operation or destination.
  func installSmokeObservers(panel: @escaping (NSSavePanel) -> Void,
                             willWrite: @escaping (URL) -> Void,
                             reply: @escaping (String) -> Void) {
    guard ProcessInfo.processInfo.environment["REB_APP_SMOKE_TEST"] == "1",
      ProcessInfo.processInfo.environment["REB_APP_SMOKE_HAR_SAVE"] == "1"
    else { return }
    smokePanelObserver = panel
    smokeWriteObserver = willWrite
    smokeReplyObserver = reply
  }

  // Called only by explicit native load sites. Navigations and redirects never
  // add trusted URLs, even if their destinations use loopback or the reb scheme.
  func prepareForLoad(_ url: URL) {
    navigationWillStart()
    trustedURL = url
  }

  func navigationWillStart() {
    generation &+= 1
    documentReady = false
    guard let request = pending else { return }
    pending = nil
    request.panel.cancel(nil)
    request.reply(["status": "canceled"], nil)
  }

  func navigationDidFinish(_ view: WKWebView) {
    documentReady = view === webView && trustedURL != nil && view.url == trustedURL
  }

  func userContentController(
    _ userContentController: WKUserContentController, didReceive message: WKScriptMessage,
    replyHandler: @escaping (Any?, String?) -> Void
  ) {
    guard message.name == Self.handlerName,
      message.webView === webView, message.frameInfo.isMainFrame,
      documentReady, let trustedURL, webView?.url == trustedURL,
      message.frameInfo.request.url == trustedURL
    else {
      replyHandler(nil, "HAR saving is unavailable outside the owned application document.")
      return
    }
    // HTTP additionally has a non-opaque security origin to check. The custom
    // app scheme is scoped by the exact native URL, WebView and main frame above.
    if trustedURL.scheme == "http" {
      let origin = message.frameInfo.securityOrigin
      let brackets = CharacterSet(charactersIn: "[]")
      guard origin.protocol == "http",
        origin.host.trimmingCharacters(in: brackets) == trustedURL.host?.trimmingCharacters(in: brackets),
        origin.port == trustedURL.port
      else {
        replyHandler(nil, "HAR saving refused an unexpected document origin.")
        return
      }
    }
    guard pending == nil, !downloading, let window, window.isVisible, window.attachedSheet == nil else {
      replyHandler(nil, "Finish the current native dialog or save before saving a HAR.")
      return
    }
    let save: RequestHarSave
    do { save = try RequestHarSave.decode(message.body) }
    catch { replyHandler(nil, error.localizedDescription); return }

    let panel = NSSavePanel()
    panel.title = "Save HAR"
    panel.message = save.credentialValues
      ? "Raw requests include credential values, cookies, URLs and bodies. Save locally and review before sharing."
      : "Credential values are withheld; URLs, other headers and bodies can still be private. Review before sharing."
    panel.nameFieldStringValue = save.filename
    panel.allowedContentTypes = [UTType(filenameExtension: "har", conformingTo: .json) ?? .json]
    panel.allowsOtherFileTypes = false
    panel.canCreateDirectories = true
    panel.isExtensionHidden = false
    let request = Request(id: UUID(), generation: generation, save: save,
                          panel: panel, reply: { [weak self] value, error in
      self?.smokeReplyObserver?(error == nil
        ? ((value as? [String: Any])?["status"] as? String ?? "unexpected") : "failed")
      replyHandler(value, error)
    })
    pending = request
    let requestID = request.id
    smokePanelObserver?(panel)
    panel.beginSheetModal(for: window) { [weak self] response in
      guard let self, let current = self.pending, current.id == requestID else { return }
      self.pending = nil
      guard response == .OK, current.generation == self.generation,
        self.documentReady, self.webView?.url == self.trustedURL,
        let destination = current.panel.url, destination.isFileURL
      else { current.reply(["status": "canceled"], nil); return }
      guard let download = self.download, let document = self.trustedURL else {
        current.reply(nil, "HAR saving is unavailable in this application.")
        return
      }
      // The reply waits for the whole archive; until then no other save starts.
      self.smokeWriteObserver?(destination)
      self.downloading = true
      download(document, RequestHarSave.path, current.save.query, destination) { failure in
        DispatchQueue.main.async {
          self.downloading = false
          if let failure { current.reply(nil, failure); return }
          guard let summary = RequestHarSummary.read(destination) else {
            current.reply(nil, "The saved file does not end with a HAR summary.")
            return
          }
          var result: [String: Any] = ["status": "saved", "complete": summary.complete, "entries": summary.entries,
            "incomplete_entries": summary.incompleteEntries]
          if let error = summary.error { result["error"] = error }
          current.reply(result, nil)
        }
      }
    }
  }
}
#endif
