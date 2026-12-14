import Foundation

// Every HTTP entry into this WKWebView must retain its native capability marker.
// Preserve unrelated query bytes: URLQueryItem reserialization can change +/%2B
// semantics in the browser's URLSearchParams consumer.
func nativeUIURL(_ rawURL: String) -> URL? {
  guard let url = URL(string: rawURL),
    var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
    components.scheme == "http",
    Set(["127.0.0.1", "localhost", "::1", "[::1]"]).contains(components.host ?? ""),
    components.port != nil,
    components.user == nil,
    components.password == nil,
    components.fragment == nil
  else {
    return nil
  }
  let query = components.percentEncodedQuery ?? ""
  let retained = query.isEmpty ? [] : query.components(separatedBy: "&").filter { item in
    let name = item.components(separatedBy: "=").first ?? ""
    return name.removingPercentEncoding != "native"
  }
  components.percentEncodedQuery = (retained + ["native=1"]).joined(separator: "&")
  return components.url
}

// Exercised by the actual compiled app before signing, without creating NSApp.
func checkNativeUIURLs() {
  let cases: [(String, String)] = [
    ("http://127.0.0.1:7319/", "native=1"),
    ("http://localhost:7319/workspace?", "native=1"),
    ("http://[::1]:7319/", "native=1"),
    ("http://127.0.0.1:7319/?native", "native=1"),
    ("http://127.0.0.1:7319/?native=0&native=2", "native=1"),
    ("http://127.0.0.1:7319/?%6Eative=0&na%74ive=2", "native=1"),
    ("http://127.0.0.1:7319/?x=a%2Bb&x=c%26d&canvas_images=1&native=0&native=2",
      "x=a%2Bb&x=c%26d&canvas_images=1&native=1"),
    ("http://127.0.0.1:7319/?x=&flag&x=a+b&&native=0",
      "x=&flag&x=a+b&&native=1"),
    ("http://127.0.0.1:7319/?Native=0&native%3D=value&native=1",
      "Native=0&native%3D=value&native=1")
  ]
  for (input, query) in cases {
    guard let url = nativeUIURL(input),
      let actual = URLComponents(url: url, resolvingAgainstBaseURL: false),
      let original = URLComponents(string: input)
    else { preconditionFailure("Native UI URL fixture was rejected") }
    precondition(actual.percentEncodedQuery == query, "Native UI query changed unrelated parameters")
    precondition(actual.path == original.path && actual.host == original.host && actual.port == original.port)
    precondition(nativeUIURL(url.absoluteString) == url, "Native UI normalization is not idempotent")
  }
  for rejected in ["https://127.0.0.1:7319/", "http://example.test:7319/",
    "http://127.0.0.1/", "http://user@127.0.0.1:7319/",
    "http://127.0.0.1:7319/#fragment", "file:///tmp/ui.html"]
  {
    precondition(nativeUIURL(rejected) == nil, "Native UI trust checks changed")
  }
  print("PASS native UI URL validation, query preservation and capability marker")
}
