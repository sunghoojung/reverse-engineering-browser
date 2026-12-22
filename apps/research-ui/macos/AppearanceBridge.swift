import Cocoa
import WebKit

// The app's appearance, one saved setting that Settings' Appearance pane and
// the sidebar's Appearance button both change. The app's own windows take it
// through NSApp.appearance, and every document learns it before it draws, from
// a user script. With System chosen the web view follows macOS, so the page
// reads prefers-color-scheme (app_start.js).

final class NativeAppearance: NSObject, WKScriptMessageHandler {
  static let handlerName = "appearance"

  private weak var webView: WKWebView?
  private let controller: WKUserContentController
  // The sidebar's button chose this appearance.
  var chosen: ((AppearanceChoice) -> Void)?

  init(controller: WKUserContentController) {
    self.controller = controller
    super.init()
    controller.add(self, name: Self.handlerName)
  }

  func attach(_ webView: WKWebView) {
    self.webView = webView
  }

  func apply(_ choice: AppearanceChoice) {
    switch choice {
    case .system: NSApp.appearance = nil
    case .light: NSApp.appearance = NSAppearance(named: .aqua)
    case .dark: NSApp.appearance = NSAppearance(named: .darkAqua)
    }
    // Later documents, a live workspace or a reload, start with this choice.
    controller.removeAllUserScripts()
    controller.addUserScript(WKUserScript(
      source: "window.rebAppearance = '\(choice.rawValue)';", injectionTime: .atDocumentStart, forMainFrameOnly: true))
    webView?.evaluateJavaScript("window.rebAppearance = '\(choice.rawValue)'; window.RebAppearance?.set('\(choice.rawValue)');")
  }

  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
    // Only the app's own documents: the offline workspace and a loopback one.
    let origin = message.frameInfo.securityOrigin
    guard message.webView === webView, message.frameInfo.isMainFrame,
      origin.protocol == "reb" || ["127.0.0.1", "localhost", "::1", "[::1]"].contains(origin.host),
      let body = message.body as? [String: Any], let value = body["appearance"] as? String,
      let choice = AppearanceChoice(rawValue: value)
    else { return }
    chosen?(choice)
  }
}
