import WebKit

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
