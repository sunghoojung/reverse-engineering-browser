import Darwin
import Foundation

// Compiled with the production native core. The agent loop is LangGraph in the
// web view (tools/check-agent-runtime.mjs runs it); this checks what native
// keeps: the restricted provider proxy, key handling, the real `reb-api mcp`
// tool server and its gates, and the user-only transcript. The subscription
// paths (CLI drivers and ChatGPT sign-in) are tools/check-agent-subscriptions.swift,
// and the same binary plays the stand-in CLIs (tools/agent-cli-stand-in.swift).

final class StandIn: @unchecked Sendable {
  struct Received { let path: String; let headers: [String: String]; let body: [String: Any] }
  private let lock = NSLock()
  private var received: [Received] = []
  private var closedHolds = 0
  private var script: [(status: Int, lines: [String], hold: Bool)] = []
  private let listenFD: Int32
  let port: UInt16

  init() {
    let fd = socket(AF_INET, SOCK_STREAM, 0)
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    address.sin_port = 0
    withUnsafePointer(to: &address) { pointer in
      pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { precondition(bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0) }
    }
    precondition(listen(fd, 8) == 0)
    var bound = sockaddr_in()
    var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    withUnsafeMutablePointer(to: &bound) { pointer in
      pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { _ = getsockname(fd, $0, &length) }
    }
    port = UInt16(bigEndian: bound.sin_port)
    listenFD = fd
    Thread.detachNewThread { [weak self] in self?.loop() }
  }

  var url: URL { URL(string: "http://127.0.0.1:\(port)")! }
  var requests: [Received] { lock.lock(); defer { lock.unlock() }; return received }
  // Held replies whose client closed the connection before the 30 s hold ended.
  var holdsClosedByClient: Int { lock.lock(); defer { lock.unlock() }; return closedHolds }

  func enqueue(status: Int = 200, lines: [String], hold: Bool = false) {
    lock.lock(); script.append((status, lines, hold)); lock.unlock()
  }

  private func loop() {
    while true {
      let client = accept(listenFD, nil, nil)
      if client < 0 { return }
      Thread.detachNewThread { [weak self] in self?.serve(client) }
    }
  }

  private func serve(_ client: Int32) {
    defer { close(client) }
    var buffer = Data()
    var chunk = [UInt8](repeating: 0, count: 65536)
    while buffer.range(of: Data("\r\n\r\n".utf8)) == nil {
      let count = read(client, &chunk, chunk.count)
      if count <= 0 { return }
      buffer.append(contentsOf: chunk[0..<count])
    }
    let split = buffer.range(of: Data("\r\n\r\n".utf8))!
    let head = String(decoding: buffer[buffer.startIndex..<split.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
    let path = head[0].components(separatedBy: " ")[1]
    var headers: [String: String] = [:]
    for line in head.dropFirst() {
      guard let colon = line.firstIndex(of: ":") else { continue }
      headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
    }
    var body = Data(buffer[split.upperBound...])
    let length = Int(headers["content-length"] ?? "0") ?? 0
    while body.count < length {
      let count = read(client, &chunk, chunk.count)
      if count <= 0 { return }
      body.append(contentsOf: chunk[0..<count])
    }
    let object = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:]
    lock.lock()
    received.append(Received(path: path, headers: headers, body: object))
    let reply = script.isEmpty ? (status: 500, lines: [String](), hold: false) : script.removeFirst()
    lock.unlock()
    let statusLine = reply.status == 200 ? "200 OK" : "\(reply.status) Error"
    let contentType = reply.status == 200 ? "text/event-stream" : "application/json"
    send(client, Data("HTTP/1.1 \(statusLine)\r\nContent-Type: \(contentType)\r\nConnection: close\r\n\r\n".utf8))
    send(client, Data(reply.lines.joined(separator: "\n").utf8 + [0x0A]))
    if reply.hold {
      // Holds until the client goes away, as a cancelled stream does.
      var limit = timeval(tv_sec: 30, tv_usec: 0)
      setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &limit, socklen_t(MemoryLayout<timeval>.size))
      let count = read(client, &chunk, chunk.count)
      if count == 0 || (count < 0 && errno == ECONNRESET) { lock.lock(); closedHolds += 1; lock.unlock() }
    }
  }

  private func send(_ fd: Int32, _ data: Data) {
    data.withUnsafeBytes { raw in
      var offset = 0
      while offset < raw.count {
        let sent = Darwin.write(fd, raw.baseAddress! + offset, raw.count - offset)
        if sent <= 0 { return }
        offset += sent
      }
    }
  }
}

// A conversation past the 32 MiB the file once kept, with rows longer than a
// page chunk and a torn line: every row is still there, in order, and the
// unreadable line is counted.
func checkLongTranscript(_ directory: URL) {
  defer { try? FileManager.default.removeItem(at: directory) }
  let transcript = try! AgentTranscript(directory: directory, sessionKey: "long")
  let filler = String(repeating: "x", count: 1024 * 1024)
  for index in 0..<40 { try! transcript.append(["role": "user", "text": "\(index):\(filler)"]) }
  let long = String(repeating: "y", count: 3 * 1024 * 1024)
  try! transcript.append(["role": "tool", "name": "get_artifact_text", "result": long])
  let file = directory.appendingPathComponent("session-long.jsonl")
  let handle = try! FileHandle(forWritingTo: file)
  try! handle.seekToEnd()
  try! handle.write(contentsOf: Data("{\"role\":\"user\",\"te\n".utf8))
  try! handle.close()
  let reopened = try! AgentTranscript(directory: directory, sessionKey: "long")
  try! reopened.append(["role": "user", "text": "last"])
  var rows: [[String: Any]] = [], before: Int? = nil, unreadable = 0, pages = 0
  repeat {
    let page = reopened.page(before: before)
    rows.insert(contentsOf: page.rows, at: 0)
    unreadable += page.unreadable
    before = page.before
    pages += 1
  } while before != nil && pages < 1000
  check(rows.count == 42, "every row of a long conversation is kept (\(rows.count))")
  check(!rows.contains { $0["role"] as? String == "notice" }, "no row is replaced by a removal notice")
  check((0..<40).allSatisfy { (rows[$0]["text"] as? String)?.hasPrefix("\($0):") == true }, "rows stay in order")
  check((rows[40]["result"] as? String)?.count == long.count, "a row longer than a page chunk is read whole")
  check(rows[41]["text"] as? String == "last" && unreadable == 1, "a torn line is counted, not dropped silently")
}

func json(_ object: Any) -> String { String(decoding: try! JSONSerialization.data(withJSONObject: object), as: UTF8.self) }

nonisolated(unsafe) var backendProcessForFailure: Process?

func check(_ condition: Bool, _ message: String, file: StaticString = #filePath, line: UInt = #line) {
  if !condition {
    print("FAIL \(message) (\(file):\(line))")
    backendProcessForFailure?.terminate()
    exit(1)
  }
}

final class Collected: @unchecked Sendable {
  private let lock = NSLock()
  private var events: [[String: Any]] = []
  func add(_ event: [String: Any]) { lock.lock(); events.append(event); lock.unlock() }
  var all: [[String: Any]] { lock.lock(); defer { lock.unlock() }; return events }
  var body: Data {
    all.filter { $0["type"] as? String == "fetchChunk" }.reduce(into: Data()) { $0.append(Data(base64Encoded: $1["data"] as! String)!) }
  }
  var ended: Bool { all.contains { ["fetchEnd", "fetchError"].contains($0["type"] as? String ?? "") } }
}

@main
enum AgentCoreChecks {
  @MainActor static func main() async {
    AgentCLIStandIn.runIfRequested()
    let arguments = CommandLine.arguments
    precondition(arguments.count == 2, "usage: check-agent-core <reb-api>")
    let api = URL(fileURLWithPath: arguments[1])
    let backend = api.deletingLastPathComponent().appendingPathComponent("origin-trace-backend")
    checkRoutes()
    checkPermissions()
    await checkAgentConnections(api: api)

    // The proxy against a loopback stand-in: the key is added natively, the
    // page's credentials are dropped, and the stream arrives on event boundaries.
    let standIn = StandIn()
    let session = URLSession(configuration: .ephemeral)
    let proxy = AgentProviderProxy(session: session)
    let route = AgentProviderRoute.resolve("https://api.anthropic.com/v1/messages?beta=true", method: "POST", standIn: standIn.url)!
    check(route.target.absoluteString == "\(standIn.url.absoluteString)/v1/messages?beta=true", "a stand-in keeps the fixed path")
    let stream = ["event: message_start\ndata: {\"type\":\"message_start\"}\n", "event: message_stop\ndata: {\"type\":\"message_stop\"}\n"]
    standIn.enqueue(lines: stream)
    let request = try! route.request(
      headers: ["content-type": "application/json", "x-api-key": "page-supplied", "authorization": "Bearer page", "cookie": "a=b",
        "anthropic-version": "2023-06-01", "x-unknown": "dropped"],
      body: Data(#"{"model":"m","messages":[]}"#.utf8), key: "sk-native-0123456789")
    let collected = Collected()
    let head = try! await proxy.start(id: "f1", ticket: proxy.ticket, request: request) { collected.add($0) }
    check(head["status"] as? Int == 200, "the response head reaches the page")
    for _ in 0..<200 where !collected.ended { try? await Task.sleep(nanoseconds: 10_000_000) }
    check(String(decoding: collected.body, as: UTF8.self).contains("message_stop"), "the streamed body reaches the page whole")
    check(collected.all.filter { $0["type"] as? String == "fetchChunk" }.count >= 2, "chunks follow SSE event boundaries")
    let sent = standIn.requests.last!
    check(sent.headers["x-api-key"] == "sk-native-0123456789", "native adds the Keychain key")
    check(sent.headers["authorization"] == nil && sent.headers["cookie"] == nil, "the page's credentials are dropped")
    check(sent.headers["x-unknown"] == nil, "only listed headers are forwarded")
    check(sent.headers["anthropic-version"] == "2023-06-01", "the SDK's API version is forwarded")
    check(!json(collected.all).contains("sk-native"), "the key never comes back to the page")

    // An error body is bounded and scrubbed of anything shaped like a key.
    standIn.enqueue(status: 401, lines: [json(["error": ["message": "Invalid key sk-native-0123456789"]])])
    let failed = Collected()
    let errorHead = try! await proxy.start(id: "f2", ticket: proxy.ticket, request: request) { failed.add($0) }
    for _ in 0..<200 where !failed.ended { try? await Task.sleep(nanoseconds: 10_000_000) }
    check(errorHead["status"] as? Int == 401, "provider errors keep their status")
    let errorText = String(decoding: failed.body, as: UTF8.self)
    check(errorText.contains("[key]") && !errorText.contains("sk-native"), "error bodies are redacted")

    // Cancel ends a held stream.
    standIn.enqueue(lines: ["event: message_start\ndata: {\"type\":\"message_start\"}\n"], hold: true)
    let held = Collected()
    _ = try! await proxy.start(id: "f3", ticket: proxy.ticket, request: request) { held.add($0) }
    check(proxy.inFlight == 1, "a held stream is in flight")
    proxy.cancel("f3")
    for _ in 0..<200 where proxy.inFlight > 0 { try? await Task.sleep(nanoseconds: 10_000_000) }
    check(proxy.inFlight == 0, "cancel stops the stream")
    for _ in 0..<300 where standIn.holdsClosedByClient < 1 { try? await Task.sleep(nanoseconds: 10_000_000) }
    check(standIn.holdsClosedByClient == 1, "cancel closes the provider connection")

    // A request whose gate (data sharing, the agent being on) passed before a
    // cancelAll never starts after it, stream or model list: what turning
    // sharing off relies on across an await or the hop into the proxy.
    let stale = proxy.ticket
    proxy.cancelAll()
    let sentBeforeStale = standIn.requests.count
    let staleStream = (try? await proxy.start(id: "f4", ticket: stale, request: request) { _ in }) == nil
    let staleList = (try? await proxy.data(ticket: stale, request: request)) == nil
    try? await Task.sleep(nanoseconds: 200_000_000)
    check(staleStream && staleList, "a request gated before cancelAll is refused")
    check(standIn.requests.count == sentBeforeStale && proxy.inFlight == 0, "a request gated before cancelAll sends nothing")

    // A running id is not started twice, and an id reused after a cancel
    // stays registered, so cancelAll still reaches it.
    let holding = ["event: message_start\ndata: {\"type\":\"message_start\"}\n"]
    standIn.enqueue(lines: holding, hold: true)
    _ = try! await proxy.start(id: "f5", ticket: proxy.ticket, request: request) { _ in }
    check((try? await proxy.start(id: "f5", ticket: proxy.ticket, request: request) { _ in }) == nil && proxy.inFlight == 1,
      "a running id is not started twice")
    proxy.cancel("f5")
    standIn.enqueue(lines: holding, hold: true)
    _ = try! await proxy.start(id: "f5", ticket: proxy.ticket, request: request) { _ in }
    for _ in 0..<300 where standIn.holdsClosedByClient < 2 { try? await Task.sleep(nanoseconds: 10_000_000) }
    try? await Task.sleep(nanoseconds: 100_000_000)
    check(proxy.inFlight == 1, "the cancelled request's end leaves the reused id registered")
    proxy.cancelAll()
    for _ in 0..<300 where standIn.holdsClosedByClient < 3 { try? await Task.sleep(nanoseconds: 10_000_000) }
    check(proxy.inFlight == 0 && standIn.holdsClosedByClient == 3, "cancelAll reaches the reused id")

    // The real tool server on a real backend, with --omit-content.
    let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("reb-agent-core-\(UUID().uuidString)")
    try! FileManager.default.createDirectory(at: root.appendingPathComponent("blobs"), withIntermediateDirectories: true)
    let source = Data("console.log('SECRET_SOURCE_BODY');\n".utf8)
    let sha = sha256Hex(source)
    try! source.write(to: root.appendingPathComponent("blobs/\(sha).bin"))
    let manifest: [String: Any] = ["protocol_version": 1, "artifact_id": "5", "session_id": "9", "navigation_id": "1", "frame_id": "1",
      "parent_artifact_id": "0", "creator_event_id": "0", "execution_context_id": "1", "capture_origin": "dynamic_javascript",
      "kind": "javascript", "url": "https://owned.example/app.js", "mime_type": "text/javascript", "byte_size": source.count,
      "sha256": sha, "sensitive": false, "content_path": "blobs/\(sha).bin"]
    try! (json(manifest) + "\n").write(to: root.appendingPathComponent("manifest.jsonl"), atomically: true, encoding: .utf8)
    FileManager.default.createFile(atPath: root.appendingPathComponent("events.jsonl").path, contents: Data())
    let endpointFile = root.appendingPathComponent("endpoint")
    let backendProcess = Process()
    backendProcess.executableURL = backend
    backendProcess.currentDirectoryURL = root
    backendProcess.arguments = ["--port", "0", "--endpoint-file", endpointFile.path, "--store", root.appendingPathComponent("events.jsonl").path, "--artifacts", root.path]
    backendProcess.standardOutput = FileHandle.nullDevice
    backendProcess.standardError = FileHandle.nullDevice
    try! backendProcess.run()
    backendProcessForFailure = backendProcess
    var endpoint = ""
    for _ in 0..<400 where endpoint.isEmpty {
      endpoint = ((try? String(contentsOf: endpointFile, encoding: .utf8)) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
      try? await Task.sleep(nanoseconds: 25_000_000)
    }
    check(!endpoint.isEmpty, "the backend published its endpoint")
    let transcripts = root.appendingPathComponent("transcripts", isDirectory: true)
    func configuration(_ level: AgentPermission) -> AgentSession.Configuration {
      AgentSession.Configuration(provider: .claude, model: "claude-opus-5-5", apiExecutable: api, apiBaseURL: URL(string: endpoint)!,
        permission: level, transcriptDirectory: transcripts,
        appEnvironment: ["HOME": "/Users/test", "REB_BRAVE_BINARY": "/tmp/brave", "SECRET_TOKEN": "must-not-pass"])
    }
    let events = Collected()
    let agent = AgentSession(emit: { events.add($0) })
    agent.setPanelVisible(true)
    try! await agent.enable(configuration(.readOnly), sessionKey: "test-1")
    check(agent.childIsRunning, "the tool server runs while the agent is on")
    check(agent.toolNames.contains("get_artifacts") && !agent.toolNames.contains("get_artifact_content"), "structural reads only")
    check(agent.toolNames.contains("get_requests") && agent.toolNames.contains("get_xrefs") && agent.toolNames.contains("inspect_wasm"),
      "every structural read is offered, not a short list")
    check(!agent.toolNames.contains("get_health") && !agent.toolNames.contains("get_api_collection"), "store paths and drafts wait for Full access")
    check(!agent.toolNames.contains("capture_action"), "actions are hidden by default")
    check(!agent.toolNames.contains("get_artifact_text") && !agent.toolNames.contains("start_live_session"), "content and sessions wait for Full access")
    let artifacts = try! await agent.callTool(name: "get_artifacts", arguments: ["limit": 5], approved: false)
    let artifactText = artifacts["text"] as? String ?? ""
    check(artifactText.contains("artifact_id") && !artifactText.contains("SECRET_SOURCE_BODY"), "the real server answers without content")
    let unlisted = try! await agent.callTool(name: "capture_action", arguments: ["action": "pause"], approved: true)
    check(unlisted["isError"] as? Bool == true, "an unlisted tool is refused")
    try! agent.appendTranscript(["role": "user", "text": "What was captured?"])
    // A paused page's values are ephemeral, so the row that carried them is
    // kept without its result rather than written to a file that outlives
    // the pause.
    try! agent.appendTranscript(["role": "tool", "name": "native_debugger_action",
      "arguments": ["body": ["action": "get_properties"]],
      "result": "{\"properties\":{\"items\":[{\"name\":\"sessionSecret\"}]}}"])
    let file = transcripts.appendingPathComponent("session-test-1.jsonl")
    let written = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
    check(written.contains("What was captured?"), "rows reach the transcript")
    check(written.contains("native_debugger_action") && !written.contains("sessionSecret"),
      "a paused page value is not written to the transcript")
    check((try! FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as! NSNumber).intValue == 0o600, "the transcript is user-only")
    check((try! FileManager.default.attributesOfItem(atPath: transcripts.path)[.posixPermissions] as! NSNumber).intValue == 0o700, "its directory is user-only")
    checkLongTranscript(root.appendingPathComponent("long-transcript", isDirectory: true))
    agent.setPanelVisible(false)
    check(!agent.childIsRunning, "an idle tool server stops when the panel closes")
    let restarted = try! await agent.callTool(name: "get_session_summary", arguments: [:], approved: false)
    check(restarted["isError"] as? Bool == false, "the next call restarts it")
    check(!agent.childIsRunning, "with the panel closed and no turn running, it stops again after the call")
    agent.setTurnRunning(true)
    _ = try! await agent.callTool(name: "get_session_summary", arguments: [:], approved: false)
    check(agent.childIsRunning, "a running turn keeps it while the panel is closed")
    agent.setTurnRunning(false)
    check(!agent.childIsRunning, "the end of that turn stops it")
    agent.disable()
    check(!agent.isOn && !agent.childIsRunning, "turning off stops the tool server")

    // A tool call in flight keeps its tool server's client, so that child's
    // exit is reported after turning off stopped it, by which time the agent
    // is on again with a new tool server. The late exit must leave the new one
    // as the session's: dropped, its process would run with nothing to stop it.
    let relaunched = AgentSession(emit: { _ in })
    relaunched.setPanelVisible(true)
    try! await relaunched.enable(configuration(.readOnly), sessionKey: "test-relaunch")
    let heldCall = Task { try await relaunched.callTool(name: "wait_for_events", arguments: ["timeout_ms": 20000], approved: false) }
    try? await Task.sleep(nanoseconds: 500_000_000)
    relaunched.disable()
    var relaunchError: Error?
    do { try await relaunched.enable(configuration(.readOnly), sessionKey: "test-relaunch") } catch { relaunchError = error }
    let heldAnswer: [String: Any]? = try? await heldCall.value
    try? await Task.sleep(nanoseconds: 1_500_000_000)
    let relaunchPhase = relaunched.statusPayload()["phase"] as? String ?? ""
    let relaunchReason = relaunchError.map { "\($0)" } ?? "phase \(relaunchPhase)"
    check(relaunchError == nil && relaunched.childIsRunning && relaunchPhase == "ready",
      "a stopped tool server's late exit leaves the next one running and owned: \(relaunchReason)")
    let heldFailed = heldAnswer?["isError"] as? Bool ?? false
    check(heldFailed, "the call in flight ends as an error with its tool server")
    relaunched.disable()

    // Turned off while its tool server starts (as data sharing taken away
    // does), the agent stays off: the enable fails and no child is left.
    let racing = AgentSession(emit: { _ in })
    let starting = Task { try await racing.enable(configuration(.readOnly), sessionKey: "test-race") }
    for _ in 0..<200 where racing.statusPayload()["phase"] as? String != "starting" { await Task.yield() }
    check(racing.statusPayload()["phase"] as? String == "starting", "the racing enable is starting")
    racing.disable()
    let raced: Void? = try? await starting.value
    check(raced == nil, "an enable turned off while it started fails")
    try? await Task.sleep(nanoseconds: 200_000_000)
    check(!racing.isOn && !racing.childIsRunning, "an agent turned off while it started stays off with no tool server")

    // Ask for actions: listed, and never run without Allow once.
    let actions = AgentSession(emit: { events.add($0) })
    actions.setPanelVisible(true)
    try! await actions.enable(configuration(.ask), sessionKey: "test-2")
    check(actions.toolNames.contains("capture_action"), "actions can be enabled")
    check(actions.toolDefinitions().first { $0["name"] as? String == "capture_action" }?["needsApproval"] as? Bool == true,
      "the page is told which calls pause")
    let unapproved = try! await actions.callTool(name: "capture_action", arguments: ["action": "pause"], approved: false)
    check((unapproved["text"] as? String ?? "").contains("needs Allow once"), "an action without approval does not run")
    let approved = try! await actions.callTool(name: "capture_action", arguments: ["action": "not-a-real-action"], approved: true)
    check(!(approved["text"] as? String ?? "").contains("needs Allow once"), "Allow once runs that one call")
    check(!actions.toolNames.contains("get_artifact_text"), "Ask for actions reads no content")
    actions.disable()

    // Auto-approve: the same tools, and native runs an action without Allow once.
    let auto = AgentSession(emit: { events.add($0) })
    auto.setPanelVisible(true)
    try! await auto.enable(configuration(.auto), sessionKey: "test-3")
    check(auto.toolDefinitions().allSatisfy { $0["needsApproval"] as? Bool == false }, "nothing pauses at Auto-approve")
    let ran = try! await auto.callTool(name: "capture_action", arguments: ["action": "not-a-real-action"], approved: false)
    check(!(ran["text"] as? String ?? "").contains("needs Allow once"), "Auto-approve runs the action")
    let autoArtifacts = try! await auto.callTool(name: "get_artifacts", arguments: ["limit": 5], approved: false)
    check(!(autoArtifacts["text"] as? String ?? "").contains("SECRET_SOURCE_BODY"), "Auto-approve still omits content")
    auto.disable()

    // Full access: content reads, store paths and sessions are offered.
    let full = AgentSession(emit: { events.add($0) })
    full.setPanelVisible(true)
    try! await full.enable(configuration(.full), sessionKey: "test-4")
    for name in [
      "get_artifact_text", "search_artifact_text", "start_live_session", "session_action", "get_health",
      "get_browser_tabs", "get_browser_snapshot", "get_browser_screenshot", "browser_action",
    ] {
      check(full.toolNames.contains(name), "Full access offers \(name)")
    }
    let page = try! await full.callTool(name: "get_artifact_text", arguments: ["artifact_id": "5"], approved: false)
    check((page["text"] as? String ?? "").contains("SECRET_SOURCE_BODY"), "Full access reads captured content: \(page)")
    let found = try! await full.callTool(name: "search_artifact_text", arguments: ["q": "secret_source"], approved: false)
    check((found["text"] as? String ?? "").contains("\"byte_offset\""), "Full access searches captured content")
    // Lowering applies at once: content leaves the list and the server
    // restarts at the lower level on its next call.
    try! full.lower(to: .ask)
    check(!full.childIsRunning, "lowering stops the Full access tool server")
    check(!full.toolNames.contains("get_artifact_text") && !full.toolNames.contains("get_health"), "the lowered level offers no content")
    let gone = try! await full.callTool(name: "get_artifact_text", arguments: ["artifact_id": "5"], approved: false)
    check((gone["text"] as? String ?? "").contains("not available at Ask for actions"), "a lowered tool is refused: \(gone)")
    let lowered = try! await full.callTool(name: "get_artifacts", arguments: ["limit": 5], approved: false)
    check(lowered["isError"] as? Bool == false && full.childIsRunning, "the next call restarts the server at the lower level")
    check(full.statusPayload()["permission"] as? String == "ask", "status reports the lowered level")
    check((try? full.lower(to: .full)) == nil, "the level cannot be raised without consent")
    full.disable()

    await AgentSubscriptionChecks.run(api: api, endpoint: URL(string: endpoint)!, root: root)
    await AgentSharingChecks.run(api: api, endpoint: URL(string: endpoint)!, root: root, standIn: standIn)

    backendProcess.terminate()
    backendProcess.waitUntilExit()
    // Here, not in a defer: exit skips defers. A failed run keeps the folder,
    // with the stand-in CLIs' recorded invocations, for diagnosis.
    try? FileManager.default.removeItem(at: root)
    print("PASS agent native: fixed-endpoint proxy, native key, dropped page credentials, redacted errors, cancel, real reb-api gates and user-only transcript")
    exit(0)
  }

  // The level rules, the server flags each level stands for, and the prompt.
  static func checkPermissions() {
    let api = URL(fileURLWithPath: "/reb-api"), base = URL(string: "http://127.0.0.1:9")!, folder = URL(fileURLWithPath: "/tmp")
    func arguments(_ level: AgentPermission) -> [String] {
      AgentSession.Configuration(provider: .claude, model: "m", apiExecutable: api, apiBaseURL: base, permission: level,
        transcriptDirectory: folder).mcpArguments
    }
    // --permission full is the one consent for what its sessions capture.
    for level in AgentPermission.allCases {
      check(arguments(level) == ["mcp", "--base-url", "http://127.0.0.1:9", "--permission", level.rawValue], "\(level.rawValue): --permission")
    }
    let environment = AgentSession.Configuration(provider: .claude, model: "m", apiExecutable: api, apiBaseURL: base, permission: .full,
      transcriptDirectory: folder, appEnvironment: ["HOME": "/Users/x", "SECRET": "no", "REB_LIVE_SESSION_ROOT": "/tmp/s",
        "REB_OPEN_COMMAND": "/usr/bin/true"]).mcpEnvironment
    check(environment["HOME"] == "/Users/x" && environment["REB_LIVE_SESSION_ROOT"] == "/tmp/s" && environment["SECRET"] == nil
      && environment["REB_OPEN_COMMAND"] == "/usr/bin/true",
      "a Full access tool server gets only what starting a session needs")
    check(AgentSession.Configuration(provider: .claude, model: "m", apiExecutable: api, apiBaseURL: base, permission: .ask,
      transcriptDirectory: folder, appEnvironment: ["HOME": "/Users/x"]).mcpEnvironment == ["LANG": "C", "LC_ALL": "C"],
      "below Full access the tool server gets nothing from the app")
    check(AgentPermission.allCases.sorted() == [.readOnly, .ask, .auto, .full], "ordered levels")
    // enable takes exactly one known level; anything else turns nothing on.
    for level in AgentPermission.allCases {
      check((try? AgentPermission.requested(by: ["permission": level.rawValue])) == level, "enable accepts \(level.rawValue)")
    }
    for body in [[:] as [String: Any], ["permission": "everything"], ["permission": 3], ["permission": "Full access"]] {
      check((try? AgentPermission.requested(by: body)) == nil, "enable refuses \(body)")
    }
    typealias Case = (String, Bool, AgentPermission, [String: Any], AgentToolDecision)
    let refuse = AgentToolDecision.refuse("")
    let cases: [Case] = [
      ("get_events", true, .readOnly, [:], .run),
      ("capture_action", false, .readOnly, [:], refuse),
      ("capture_action", false, .ask, [:], .ask),
      ("capture_action", false, .auto, [:], .run),
      ("capture_action", false, .full, [:], .run),
      ("get_artifact_text", true, .auto, [:], refuse),
      ("get_artifact_text", true, .full, [:], .run),
      ("get_health", true, .ask, [:], refuse),
      ("get_health", true, .full, [:], .run),
      ("get_artifact_content", true, .full, [:], refuse),
      ("start_live_session", false, .auto, [:], refuse),
      ("start_live_session", false, .full, ["url": "http://127.0.0.1:8/"], .run),
      // Full access sessions take the app's capture defaults; no option is
      // gated behind a second consent.
      ("start_live_session", false, .full, ["request_content": true, "canvas_images": true], .run),
      ("session_action", false, .auto, [:], refuse),
      // The browser tools drive the agent's own session, and the screenshot
      // and page text are captured content: Full access only, even to read.
      ("get_browser_tabs", false, .ask, [:], refuse),
      ("get_browser_snapshot", false, .auto, [:], refuse),
      ("get_browser_screenshot", false, .auto, [:], refuse),
      ("browser_action", false, .auto, ["action": "click", "ref": "e1"], refuse),
      ("get_browser_snapshot", false, .full, [:], .run),
      ("browser_action", false, .full, ["action": "navigate", "url": "https://example.test/"], .run),
      ("run_wasm_function", false, .ask, [:], refuse),
      ("run_wasm_function", false, .auto, [:], refuse),
      ("run_wasm_function", false, .full, [:], .run),
      ("get_wasm_runs", true, .readOnly, [:], refuse),
      ("get_wasm_runs", true, .auto, [:], refuse),
      ("get_wasm_runs", true, .full, [:], .run),
      ("get_wasm_run_memory", true, .auto, [:], refuse),
      ("get_wasm_run_memory", true, .full, [:], .run),
      ("get_vm_state", true, .auto, [:], refuse),
      ("get_vm_state", true, .full, [:], .run),
      ("vm_state_action", false, .auto, [:], refuse),
      ("vm_state_action", false, .full, [:], .run),
      ("search_wasm_inspection", true, .auto, [:], refuse),
      ("search_wasm_inspection", true, .full, [:], .run),
    ]
    for (name, readOnly, level, arguments, expected) in cases {
      let decision = AgentToolGate.decide(name, readOnly: readOnly, level: level)
      let same: Bool
      switch (decision, expected) {
      case (.refuse, .refuse): same = true
      default: same = decision == expected
      }
      check(same, "gate: \(name) at \(level.rawValue) with \(arguments.keys.sorted()) is \(decision)")
    }
    for level in AgentPermission.allCases {
      let prompt = agentSystemPrompt(level)
      check(prompt.contains("Permission: \(level.label).") && !prompt.contains("{permission}"), "the \(level.rawValue) prompt names its level")
      check(prompt.contains("stay on this Mac") == (level != .full), "only Full access says content goes to the provider")
    }
    check(agentSystemPrompt(.full).contains("request content and Canvas images included") && !agentSystemPrompt(.full).contains("not allowed"),
      "Full access sessions take the app's defaults")
    checkPreferences()
    check(agentPermissionChangeNote(.readOnly).contains("Permission: Read only."), "a lowered level is described to a running CLI")
    print("PASS agent native: four permission levels, enable request validation, --permission mapping, Full access environment, per-call gate, prompts and the dock choices saved between app runs")
  }

  // The dock's saved choices: any level, Full access included, survives an
  // app run in a user-only file; anything unknown is dropped on load.
  // Settings' Connect a coding agent: the copied command and configuration
  // name a server that starts and lists tools at the chosen level.
  @MainActor
  static func checkAgentConnections(api: URL) async {
    let folder = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("reb agent's connection \(UUID().uuidString)")
    try! FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let live = StandIn()
    let endpoint = folder.appendingPathComponent("reb-api.endpoint")
    try! (live.url.absoluteString + "\n").write(to: endpoint, atomically: true, encoding: .utf8)
    // The publisher holds this lock for as long as its session runs.
    let published = open(endpoint.path, O_RDONLY)
    check(published >= 0 && flock(published, LOCK_EX) == 0, "the endpoint file is published")
    defer { close(published) }
    check(AgentConnection.endpointPath(environment: [:], home: "/Users/x") == "/Users/x/.config/origin-trace/reb-api.endpoint"
      && AgentConnection.endpointPath(environment: ["REB_ACTIVE_ENDPOINT_FILE": "/a/e"], home: "/Users/x") == "/a/e",
      "the endpoint file live sessions publish")
    for level in AgentPermission.allCases {
      var connection = AgentConnection(client: .other, level: level, apiPath: api.path, endpointPath: endpoint.path)
      let config = try! JSONSerialization.jsonObject(with: Data(connection.text.utf8)) as! [String: Any]
      let server = (config["mcpServers"] as! [String: Any])["origin-trace"] as! [String: Any]
      check(server["command"] as? String == api.path, "the configuration names the bundled reb-api")
      // A shell reads the command back into the same words, spaces and quotes included.
      for client in [AgentClient.claude, .codex] {
        connection.client = client
        let shell = Process(), output = Pipe()
        shell.executableURL = URL(fileURLWithPath: "/bin/sh")
        shell.arguments = ["-c", "printf '%s\\n' \(connection.text)"]
        shell.standardOutput = output
        try! shell.run()
        let words = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
          .split(separator: "\n").map(String.init)
        shell.waitUntilExit()
        check(words.first == (client == .claude ? "claude" : "codex")
          && Array(words.drop { $0 != "--" }.dropFirst()) == [api.path] + connection.arguments,
          "\(client.label) \(level.rawValue): \(words)")
      }
      live.enqueue(lines: [json(["status": "ok", "instance_id": "1:2", "capture_mode": "live", "broker_connected": true])])
      let mcp = AgentMCPClient(
        executable: URL(fileURLWithPath: server["command"] as! String), arguments: server["args"] as! [String],
        onExit: { _, _ in })
      try! mcp.start()
      _ = try! await mcp.request("initialize", params: ["protocolVersion": "2025-06-18", "capabilities": [String: Any](),
        "clientInfo": ["name": "check", "version": "1"]])
      try! mcp.notify("notifications/initialized")
      let listed = try! await mcp.request("tools/list", params: [:])
      let names = Set((listed["tools"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String })
      mcp.terminate()
      check(names.contains("get_requests"), "\(level.rawValue) lists the reads: \(names.count)")
      check(names.contains("capture_action") == (level >= .ask), "\(level.rawValue): actions from Ask for actions up")
      check(names.contains("get_artifact_text") == (level == .full) && names.contains("start_live_session") == (level == .full),
        "\(level.rawValue): content and sessions at Full access only")
    }
  }

  static func checkPreferences() {
    let support = URL(fileURLWithPath: "/Users/x/Library/Application Support", isDirectory: true)
    check(AgentPreferences.storeURL(environment: [:], applicationSupport: support).path
      == "/Users/x/Library/Application Support/Origin Trace/agent-preferences-v1.json", "the default preferences file")
    check(AgentPreferences.storeURL(environment: ["REB_AGENT_PREFERENCES": "/tmp/p.json"], applicationSupport: support).path == "/tmp/p.json"
      && AgentPreferences.storeURL(environment: ["REB_AGENT_PREFERENCES": "relative.json"], applicationSupport: support).path.hasSuffix("Origin Trace/agent-preferences-v1.json"),
      "an absolute REB_AGENT_PREFERENCES wins")
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent("reb-agent-preferences-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let url = folder.appendingPathComponent("Origin Trace/agent-preferences-v1.json")
    check(AgentPreferences.load(url) == AgentPreferences(), "no file is no saved choice")
    let saved = AgentPreferences(provider: .grok, auth: [.grok: .subscription, .claude: .key], permission: .full)
    check((try? saved.write(to: url)) != nil, "the choices are written")
    check(AgentPreferences.load(url) == saved, "Full access and the payments come back in the next run")
    let mode = (try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? NSNumber)?.intValue
    check(mode == 0o600, "the file is the researcher's alone: \(String(describing: mode))")
    try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: url.path)
    check((try? saved.write(to: url)) != nil, "the choices are written again")
    let rewritten = (try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? NSNumber)?.intValue
    check(rewritten == 0o600, "a rewrite replaces a readable file with a user-only one: \(String(describing: rewritten))")
    check((try? FileManager.default.contentsOfDirectory(atPath: url.deletingLastPathComponent().path)) == [url.lastPathComponent],
      "no temporary file is left beside the choices")
    for (text, expected) in [
      (#"{"version":2,"provider":"claude","permission":"full"}"#, AgentPreferences()),
      (#"{"version":1,"provider":"other","permission":"everything","auth":{"grok":"key","claude":"subscription","x":"key"}}"#,
        AgentPreferences(auth: [.claude: .subscription])),
      ("not json", AgentPreferences()),
    ] {
      try? Data(text.utf8).write(to: url)
      check(AgentPreferences.load(url) == expected, "a saved file keeps only known choices: \(text)")
    }
  }

  static func checkRoutes() {
    check(agentStandInBaseURL(["REB_AGENT_PROVIDER_BASE_URL": "http://127.0.0.1:9"]) != nil, "loopback stand-in accepted")
    check(agentStandInBaseURL(["REB_AGENT_PROVIDER_BASE_URL": "https://evil.example:443"]) == nil, "remote stand-in refused")
    check(agentRedactedError("key sk-abcd1234 failed") == "key [key] failed", "keys are scrubbed")
    // Random token characters can spell a key prefix; the token still goes whole.
    check(agentRedactedKeys("id eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4sk-In0.c2lnxai-bmF0dXJlsk-AB end") == "id [token] end",
      "a token with sk- or xai- inside is scrubbed whole")
    check(agentRedactedKeys("Bearer abcsk-defghijklmnop and xai-abcdsk-efghij") == "Bearer [token] and [key]",
      "a bearer value or key with another prefix inside is scrubbed whole")
    let anthropic = AgentProviderRoute.resolve("https://api.anthropic.com/v1/messages", method: "POST", standIn: nil)
    check(anthropic?.provider == .claude && anthropic?.target.absoluteString == "https://api.anthropic.com/v1/messages", "Anthropic messages")
    check(AgentProviderRoute.resolve("https://api.openai.com/v1/responses", method: "post", standIn: nil)?.provider == .chatgpt, "OpenAI responses")
    for (url, method) in [
      ("https://api.anthropic.com/v1/messages", "GET"), ("https://api.anthropic.com/v1/files", "POST"),
      ("https://api.anthropic.com/v1/messages/batches", "POST"), ("https://api.anthropic.com/v1/messages?x=1", "POST"),
      ("https://api.openai.com/v1/responses?beta=true", "POST"), ("https://api.openai.com/v1/chat/completions", "POST"),
      ("https://evil.example/v1/messages", "POST"), ("http://api.anthropic.com/v1/messages", "POST"),
      ("https://api.anthropic.com:8443/v1/messages", "POST"), ("https://user:pass@api.anthropic.com/v1/messages", "POST"),
      ("https://api.anthropic.com.evil.example/v1/messages", "POST"), ("https://api.openai.com/v1/messages", "POST"),
      ("https://127.0.0.1/v1/messages", "POST"), ("not a url", "POST"), ("https:///v1/responses", "POST"),
      ("https://api.x.ai/v1/responses", "POST"),
    ] {
      check(AgentProviderRoute.resolve(url, method: method, standIn: nil) == nil, "refused: \(method) \(url)")
    }
    let headers = AgentProviderRoute.forwarded(["X-Api-Key": "k", "Authorization": "a", "Cookie": "c", "Content-Type": "application/json", "Anthropic-Beta": "b"])
    check(headers == ["content-type": "application/json", "anthropic-beta": "b"], "credentials are never forwarded from the page")
    // A turn past the 32 MiB the proxy once refused is forwarded; the
    // provider's own limit, if it has one, answers with its status.
    let large = Data("{\"input\":\"\(String(repeating: "x", count: 40 * 1024 * 1024))\"}".utf8)
    check((try? AgentProviderRoute.resolve("https://api.openai.com/v1/responses", method: "POST", standIn: nil)!.request(headers: [:], body: large, key: nil))?.httpBody?.count == large.count, "a large turn is forwarded whole")
    check((try? AgentProviderRoute.resolve("https://api.openai.com/v1/responses", method: "POST", standIn: nil)!.request(headers: [:], body: Data("[]".utf8), key: nil)) == nil, "non-object bodies are refused")
    print("PASS agent native: routes, headers and stand-in rules")
  }

  static func sha256Hex(_ data: Data) -> String {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/shasum")
    process.arguments = ["-a", "256"]
    let input = Pipe(), output = Pipe()
    process.standardInput = input
    process.standardOutput = output
    try! process.run()
    input.fileHandleForWriting.write(data)
    input.fileHandleForWriting.closeFile()
    process.waitUntilExit()
    return String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).components(separatedBy: " ")[0]
  }
}
