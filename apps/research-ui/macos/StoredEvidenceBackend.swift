import Darwin
import Foundation

// Rust-only stored-evidence reads, answered by the bundled backend run idle over the same stores for this app alone.
// Analyses of an artifact are among them, so stored and live workspaces run the same code with the same
// absence of size limits and deadlines.
//
// Every route the page asks for is in one of three places: forwarded here, answered by LocalContentHandler, or in
// `liveOnly` with the reason. tools/check-stored-window-routes.mjs reads the page's scripts and fails for one that is
// in none, so a route added to the page cannot be forgotten here.
final class StoredEvidenceBackend {
  static let getRoutes: Set<String> = [
    "/api/requests", "/api/requests/har", "/api/request-headers", "/api/request-cookies", "/api/cookie-provenance",
    "/api/websocket", "/api/websocket/messages", "/api/websocket/message", "/api/websocket/message/content",
    "/api/request-stack", "/api/native-debugger", "/api/source-format", "/api/origin-trace", "/api/source-facts",
    "/api/source-facts/rows", "/api/deobfuscation", "/api/artifact-map", "/api/wasm", "/api/wasm/search", "/api/wasm/functions",
    "/api/wasm/graph", "/api/wasm/identification", "/api/wasm/pseudocode", "/api/wasm/value-flow", "/api/wasm/call-sites", "/api/wasm/diff",
    "/api/wasm/annotations",
    "/api/artifacts/search", "/api/backend-map", "/api/session/summary", "/api/session/completeness", "/api/session/context",
    "/api/xrefs", "/api/flow-graph", "/api/flow-graph/paths", "/api/js-invocation-sites", "/api/wasm/runs", "/api/wasm/runs/memory",
    "/api/analysis/vm", "/api/analysis/vm/opcodes", "/api/analysis/vm/host-links", "/api/analysis/vm/experiments",
    "/api/recording/states", "/api/recording/states/machine", "/api/recording/states/program", "/api/recording/states/steps",
    "/api/recording/states/at", "/api/recording/states/value", "/api/recording/states/trace", "/api/recording/states/pictures",
  ]
  static let postRoutes: Set<String> = [
    "/api/native-debugger/actions", "/api/wasm/annotations/actions", "/api/wasm/runs", "/api/graph-layout",
    "/api/evidence/packages/export", "/api/evidence/packages/validate", "/api/evidence/packages/compare", "/api/float32/compare",
    "/api/analysis/vm/packs/apply", "/api/analysis/vm/packs/compare", "/api/analysis/vm/experiments", "/api/js-invocation-sites/actions",
    "/api/recording/states/actions",
  ]
  // What cannot work without a running session, with what the page is told. Nothing else may be refused for being in
  // a stored window.
  static let liveOnly: [String: String] = [
    "/api/capture/actions": "Stopping or clearing a capture needs a live session.",
    "/api/session/actions": "Acting on the browser needs a live session.",
    "/api/native-console/actions": "The Console works in a live session.",
    "/api/native-console/document-start": "The Console works in a live session.",
    // Runs the app's own example program and reads nothing of a stored session.
    "/api/vm-debugger/actions": "The example VM program runs in a live session.",
    "/api/vm-debugger/trace": "The example VM program runs in a live session.",
  ]
  static let startSeconds = 15.0
  static let retrySeconds = 10.0

  struct Failure: Error {
    let status: Int
    let code: String
    let message: String
  }

  // Fields the app owns in a forwarded JSON object, such as the broker state of
  // the bare event poll: the backend runs idle and cannot know them. `tag` names
  // their values inside the ETag, so a change in either is a new answer.
  struct Overlay {
    let fields: [String: Any]
    let tag: String

    func etag(_ backend: String) -> String {
      backend.hasSuffix("\"") ? "\(backend.dropLast())-\(tag)\"" : "\(backend)-\(tag)"
    }

    // The backend's own tag, or nil when the app's fields changed since.
    func backendTag(_ etag: String) -> String? {
      for suffix in ["-\(tag)\"", "-\(tag)"] where etag.hasSuffix(suffix) {
        return String(etag.dropLast(suffix.count)) + (suffix.hasSuffix("\"") ? "\"" : "")
      }
      return nil
    }

    func apply(_ body: Data) -> Data? {
      guard var object = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] else { return nil }
      object.merge(fields) { _, app in app }
      return try? JSONSerialization.data(withJSONObject: object)
    }
  }

  // The bare event poll: GET /api/events with at most a limit.
  static func isEventPoll(_ request: URLRequest) -> Bool {
    guard (request.httpMethod ?? "GET") == "GET", let url = request.url, url.path == "/api/events" else { return false }
    let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
    return items.allSatisfy { $0.name == "limit" }
  }

  // Every event read goes to Rust, whose event index counts gaps and drops over
  // the whole store. Every artifact list read goes to Rust too, which pages the
  // manifest by record boundary off the main thread; the bare list was once the
  // scheme handler's newest 500 records, with no cursor to the rest.
  static func serves(_ request: URLRequest) -> Bool {
    guard let url = request.url else { return false }
    switch request.httpMethod ?? "GET" {
    case "GET":
      if url.path == "/api/events" || url.path == "/api/artifacts" { return true }
      return getRoutes.contains(url.path)
    case "POST":
      return postRoutes.contains(url.path)
    default:
      return false
    }
  }

  private let executableURL: URL
  // The stores the backend reads. replace(arguments:) changes them, so they
  // are read under the lock, and `generation` tells a start begun over the old
  // stores that it must not publish a backend for them.
  private var arguments: [String]
  private var generation = 0
  private let launches = DispatchQueue(label: "origin-trace.stored-evidence-backend")
  private let session: URLSession
  private let lock = NSLock()
  private var process: Process?
  private var directory: URL?
  private var origin: URL?
  private var retryAfter = Date.distantPast

  init(executableURL: URL, arguments: [String]) {
    self.executableURL = executableURL
    self.arguments = arguments
    session = Self.loopbackSession()
  }

  // Loopback only: no proxy, cache or cookies.
  static func loopbackSession() -> URLSession {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.connectionProxyDictionary = [:]
    configuration.urlCache = nil
    configuration.httpCookieStorage = nil
    configuration.httpShouldSetCookies = false
    configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
    // An analysis of a large artifact can compute for minutes before its first
    // byte. The page ends a read it no longer wants, which cancels this one, so
    // the transport never cuts one off: both intervals are the resource default.
    configuration.timeoutIntervalForRequest = 7 * 24 * 60 * 60
    configuration.timeoutIntervalForResource = 7 * 24 * 60 * 60
    return URLSession(configuration: configuration)
  }

  deinit {
    session.invalidateAndCancel()
    release()
  }

  var running: Bool {
    lock.lock()
    defer { lock.unlock() }
    return process?.isRunning == true
  }

  func stop() {
    lock.lock()
    defer { lock.unlock() }
    release()
    retryAfter = .distantPast
  }

  // Open Session points the app at another session's stores. A request
  // already forwarded finishes against the old backend; the next one starts a
  // backend over the new stores.
  func replace(arguments: [String]) {
    lock.lock()
    defer { lock.unlock() }
    guard arguments != self.arguments else { return }
    self.arguments = arguments
    generation += 1
    release()
    retryAfter = .distantPast
  }

  /// One forwarded read. Cancelling it closes its backend connection, and the
  /// backend then drops the request and stops any worker it started for it.
  final class Forwarding {
    private let lock = NSLock()
    private var cancelled = false
    private var task: URLSessionDataTask?

    func cancel() {
      lock.lock()
      cancelled = true
      let task = self.task
      lock.unlock()
      task?.cancel()
    }

    fileprivate var isCancelled: Bool {
      lock.lock()
      defer { lock.unlock() }
      return cancelled
    }

    fileprivate func run(_ task: URLSessionDataTask) {
      lock.lock()
      self.task = task
      let cancelled = self.cancelled
      lock.unlock()
      if cancelled { task.cancel() } else { task.resume() }
    }
  }

  /// Replies exactly once, also after `cancel`; the caller drops a reply its
  /// request no longer wants.
  @discardableResult
  func forward(
    _ request: URLRequest, overlay: Overlay? = nil, reply: @escaping (Data, Int, String, [String: String]) -> Void
  ) -> Forwarding {
    let json = "application/json; charset=utf-8"
    let forwarding = Forwarding()
    launches.async {
      let cancelled = Failure(status: 499, code: "cancelled", message: "The request was cancelled")
      guard !forwarding.isCancelled else {
        reply(Self.body(cancelled), cancelled.status, json, [:])
        return
      }
      let forwarded: URLRequest
      do {
        forwarded = try self.backendRequest(for: request, origin: try self.start(), overlay: overlay)
      } catch let failure as Failure {
        reply(Self.body(failure), failure.status, json, [:])
        return
      } catch {
        reply(Self.body(Failure(status: 503, code: "dependency_unavailable", message: "The bundled backend is unavailable")), 503, json, [:])
        return
      }
      forwarding.run(self.session.dataTask(with: forwarded) { data, response, _ in
        guard let response = response as? HTTPURLResponse else {
          let failure = forwarding.isCancelled ? cancelled
            : Failure(status: 502, code: "dependency_unavailable", message: "The bundled backend did not answer")
          reply(Self.body(failure), failure.status, json, [:])
          return
        }
        var headers: [String: String] = [:]
        if let tag = response.value(forHTTPHeaderField: "ETag") { headers["ETag"] = overlay?.etag(tag) ?? tag }
        var body = data ?? Data()
        if let overlay, response.statusCode == 200 {
          guard let applied = overlay.apply(body) else {
            reply(Self.body(Failure(status: 502, code: "dependency_unavailable", message: "The bundled backend returned malformed JSON")), 502, json, [:])
            return
          }
          body = applied
        }
        reply(body, response.statusCode, response.value(forHTTPHeaderField: "Content-Type") ?? json, headers)
      })
    }
    return forwarding
  }

  // A GET of this backend written to `destination` as it arrives.
  func download(path: String, query: String, to destination: URL, done: @escaping (Failure?) -> Void) {
    launches.async {
      let origin: URL
      do {
        origin = try self.start()
      } catch let failure as Failure {
        done(failure)
        return
      } catch {
        done(Failure(status: 503, code: "dependency_unavailable", message: "The bundled backend is unavailable"))
        return
      }
      guard var target = URLComponents(url: origin, resolvingAgainstBaseURL: false) else {
        done(Failure(status: 400, code: "invalid_request", message: "Invalid application URL"))
        return
      }
      target.percentEncodedPath = path
      target.percentEncodedQuery = query
      guard let url = target.url else {
        done(Failure(status: 400, code: "invalid_request", message: "Invalid application URL"))
        return
      }
      Self.download(url, to: destination, session: self.session, done: done)
    }
  }

  // URLSession streams the answer to a temporary file, so an export of any
  // size never sits in memory. Only a whole 200 answer replaces `destination`:
  // a transfer that ends early, or an error answer, leaves it as it was.
  static func download(_ url: URL, to destination: URL, session: URLSession, done: @escaping (Failure?) -> Void) {
    session.downloadTask(with: URLRequest(url: url)) { location, response, error in
      guard error == nil, let location, let response = response as? HTTPURLResponse else {
        done(Failure(status: 502, code: "dependency_unavailable", message: "The backend stopped before the answer ended"))
        return
      }
      guard response.statusCode == 200 else {
        let failure = (try? Data(contentsOf: location)).flatMap { try? JSONSerialization.jsonObject(with: $0) } as? [String: Any]
        done(Failure(status: response.statusCode, code: failure?["code"] as? String ?? "dependency_unavailable",
          message: failure?["error"] as? String ?? "The backend returned HTTP \(response.statusCode)"))
        return
      }
      // The system's temporary file can be on another volume: move it beside
      // the destination first, so the replacement itself is one rename.
      let files = FileManager.default
      let staged = destination.deletingLastPathComponent()
        .appendingPathComponent(".\(destination.lastPathComponent).\(UUID().uuidString).partial")
      do {
        try files.moveItem(at: location, to: staged)
        if files.fileExists(atPath: destination.path) {
          _ = try files.replaceItemAt(destination, withItemAt: staged)
        } else {
          try files.moveItem(at: staged, to: destination)
        }
        done(nil)
      } catch {
        try? files.removeItem(at: staged)
        done(Failure(status: 500, code: "io_error", message: "The file could not be written. Choose a writable destination and try again."))
      }
    }.resume()
  }

  private func backendRequest(for request: URLRequest, origin: URL, overlay: Overlay?) throws -> URLRequest {
    let invalid = Failure(status: 400, code: "invalid_request", message: "Invalid application URL")
    guard let url = request.url, let source = URLComponents(url: url, resolvingAgainstBaseURL: false),
      var target = URLComponents(url: origin, resolvingAgainstBaseURL: false)
    else { throw invalid }
    target.percentEncodedPath = source.percentEncodedPath
    target.percentEncodedQuery = source.percentEncodedQuery
    guard let targetURL = target.url else { throw invalid }
    var forwarded = URLRequest(url: targetURL)
    forwarded.httpMethod = request.httpMethod ?? "GET"
    // A tag from before the app's fields changed matches nothing.
    if let tag = request.value(forHTTPHeaderField: "If-None-Match"),
      let backend = overlay == nil ? tag : overlay?.backendTag(tag)
    {
      forwarded.setValue(backend, forHTTPHeaderField: "If-None-Match")
    }
    if forwarded.httpMethod == "POST" {
      forwarded.httpBody = try Self.body(of: request)
      forwarded.setValue("application/json", forHTTPHeaderField: "Content-Type")
    }
    return forwarded
  }

  // Runs on the launch queue, so one start serves every waiting request.
  private func start() throws -> URL {
    lock.lock()
    if let origin, process?.isRunning == true {
      lock.unlock()
      return origin
    }
    release()
    let backingOff = Date() < retryAfter
    let arguments = self.arguments
    let generation = self.generation
    lock.unlock()
    guard !backingOff else {
      throw Failure(status: 503, code: "dependency_unavailable", message: "The bundled backend did not start; retry shortly")
    }
    guard FileManager.default.isExecutableFile(atPath: executableURL.path) else {
      throw Failure(status: 503, code: "dependency_unavailable", message: "The bundled backend is unavailable")
    }
    let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent("origin-trace-stored-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(
      at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    let endpoint = directory.appendingPathComponent("endpoint")
    let child = Process()
    child.executableURL = executableURL
    child.arguments = [
      "--host", "127.0.0.1", "--port", "0", "--endpoint-file", endpoint.path, "--owner-pid", String(getpid()),
    ] + arguments
    child.currentDirectoryURL = directory
    child.standardInput = FileHandle.nullDevice
    child.standardOutput = FileHandle.nullDevice
    child.standardError = FileHandle.nullDevice
    var environment = ["LANG": "C", "LC_ALL": "C", "PATH": "/usr/bin:/bin"]
    for name in ["HOME", "TMPDIR"] { environment[name] = ProcessInfo.processInfo.environment[name] }
    child.environment = environment
    lock.lock()
    guard generation == self.generation else {
      lock.unlock()
      try? FileManager.default.removeItem(at: directory)
      throw Failure(status: 503, code: "dependency_unavailable", message: "The evidence stores changed; retry shortly")
    }
    do {
      try child.run()
    } catch {
      lock.unlock()
      try? FileManager.default.removeItem(at: directory)
      throw error
    }
    process = child
    self.directory = directory
    lock.unlock()
    let deadline = Date().addingTimeInterval(Self.startSeconds)
    while Date() < deadline && child.isRunning {
      if let text = try? String(contentsOf: endpoint, encoding: .utf8), let url = Self.loopback(text) {
        lock.lock()
        defer { lock.unlock() }
        guard process === child else { break }
        origin = url
        return url
      }
      Thread.sleep(forTimeInterval: 0.05)
    }
    lock.lock()
    defer { lock.unlock() }
    if process === child {
      release()
      retryAfter = Date().addingTimeInterval(Self.retrySeconds)
    }
    throw Failure(status: 503, code: "dependency_unavailable", message: "The bundled backend did not start")
  }

  // Caller holds the lock.
  private func release() {
    if let process, process.isRunning { process.terminate() }
    process = nil
    origin = nil
    if let directory { try? FileManager.default.removeItem(at: directory) }
    directory = nil
  }

  private static func loopback(_ text: String) -> URL? {
    guard let components = URLComponents(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
      components.scheme == "http", components.host == "127.0.0.1", components.port != nil,
      components.path.isEmpty, components.query == nil, components.user == nil
    else { return nil }
    return components.url
  }

  private static func body(of request: URLRequest) throws -> Data {
    // The page's own body, already in memory. The backend refuses one over the limit of its operation.
    if let body = request.httpBody { return body }
    guard let stream = request.httpBodyStream else { return Data() }
    stream.open()
    defer { stream.close() }
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 16 * 1024)
    while true {
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count < 0 { throw Failure(status: 400, code: "invalid_request", message: "The request body could not be read") }
      if count == 0 { break }
      data.append(buffer, count: count)
    }
    return data
  }

  private static func body(_ failure: Failure) -> Data {
    (try? JSONSerialization.data(withJSONObject: [
      "error": failure.message, "code": failure.code, "details": [String: Any](),
    ])) ?? Data("{\"error\":\"The bundled backend is unavailable\"}".utf8)
  }
}
