// Runs one script in the UI inside an offscreen WebKit view and prints what it
// returns. Layout that only WebKit gets wrong shows here without the packaged
// app, Xcode or the screen: the process may not become an application, its
// window stays far outside every display at zero opacity and can never be key,
// so nothing is shown and no other program loses the keyboard.
//
// webkit-layout-host <url> <script.js> <width> <height> <screenshot directory> <Always|WhenScrolling>
//
// The last argument says when scrollbars show, as System Settings names it, for
// this process only: Always takes their width from the content.
// The script is an async function body. It asks for what a page cannot do
// itself: `await webkit.messageHandlers.layout.postMessage({size: [w, h]})`
// resizes the view, and `{shot: name}` writes a PNG.
import AppKit
import WebKit

func fail(_ message: String) -> Never {
  FileHandle.standardError.write(Data((message + "\n").utf8))
  exit(1)
}

@MainActor
final class LayoutHost: NSObject, WKNavigationDelegate, WKScriptMessageHandlerWithReply {
  private let script: String
  private let shots: URL
  private let window: NSWindow
  private let view: WKWebView

  init(script: String, size: NSSize, shots: URL) {
    self.script = script
    self.shots = shots
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    let origin = NSPoint(x: -20_000, y: -20_000)
    window = NSWindow(contentRect: NSRect(origin: origin, size: size), styleMask: [.borderless], backing: .buffered, defer: true)
    view = WKWebView(frame: NSRect(origin: .zero, size: size), configuration: configuration)
    super.init()
    configuration.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "layout")
    view.navigationDelegate = self
    window.contentView?.addSubview(view)
    // WebKit stops the rendering updates of a window nobody can see, and with
    // them requestAnimationFrame and ResizeObserver.
    view.setValue(false, forKey: "windowOcclusionDetectionEnabled")
    window.ignoresMouseEvents = true
    window.alphaValue = 0
    window.setFrameOrigin(origin)
    window.orderFrontRegardless()
  }

  func load(_ url: URL) { view.load(URLRequest(url: url)) }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    webView.callAsyncJavaScript(script, arguments: [:], in: nil, in: .page) { result in
      switch result {
      case .success(let value):
        print(value as? String ?? "null")
        exit(0)
      case .failure(let error):
        fail("\((error as NSError).userInfo["WKJavaScriptExceptionMessage"] ?? error)")
      }
    }
  }

  func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
    fail("The UI did not load: \(error.localizedDescription)")
  }

  func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) async -> (Any?, String?) {
    guard let request = message.body as? [String: Any] else { return (nil, "expected an object") }
    if let size = request["size"] as? [Double], size.count == 2 {
      view.setFrameSize(NSSize(width: size[0], height: size[1]))
      return (true, nil)
    }
    if let name = request["shot"] as? String {
      guard let image = try? await view.takeSnapshot(configuration: nil), let tiff = image.tiffRepresentation,
        let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) else { return (nil, "no snapshot") }
      do { try png.write(to: shots.appendingPathComponent("\(name).png")) } catch { return (nil, error.localizedDescription) }
      return (true, nil)
    }
    return (nil, "unknown request")
  }
}

@main
struct Main {
  @MainActor
  static func main() {
    let arguments = CommandLine.arguments
    guard arguments.count == 7, let url = URL(string: arguments[1]), let width = Double(arguments[3]), let height = Double(arguments[4]),
      let script = try? String(contentsOfFile: arguments[2], encoding: .utf8) else {
      fail("usage: webkit-layout-host <url> <script.js> <width> <height> <screenshot directory> <Always|WhenScrolling>")
    }
    UserDefaults.standard.setVolatileDomain(["AppleShowScrollBars": arguments[6]], forName: UserDefaults.argumentDomain)
    let application = NSApplication.shared
    application.setActivationPolicy(.prohibited)
    let host = LayoutHost(script: script, size: NSSize(width: width, height: height), shots: URL(fileURLWithPath: arguments[5]))
    host.load(url)
    withExtendedLifetime(host) { application.run() }
  }
}
