import Darwin
import Foundation

// The `reb-api mcp` client, the in-app agent's only tool surface. Foundation
// only, so it compiles into tools/check-agent-core.swift.

// Newline-delimited JSON-RPC to the one `reb-api mcp` child. The child is spawned
// only while the agent is on and never receives a key in its arguments or
// environment.
final class AgentMCPClient: @unchecked Sendable {
  // One stdio line holds a JSON-RPC envelope around the projection's
  // message_limit_bytes (33,554,432); anything longer is refused.
  private static let lineLimit = 33 * 1024 * 1024
  private let process = Process()
  private let input = Pipe()
  private let output = Pipe()
  private let errors = Pipe()
  private let lock = NSLock()
  private let onExit: @Sendable (Int32, String) -> Void
  private var buffer = Data()
  private var errorTail = Data()
  private var pending: [Int: CheckedContinuation<[String: Any], Error>] = [:]
  private var nextID = 1
  private var exited = false

  init(
    executable: URL, arguments: [String], environment: [String: String] = ["LANG": "C", "LC_ALL": "C"],
    onExit: @escaping @Sendable (Int32, String) -> Void
  ) {
    self.onExit = onExit
    process.executableURL = executable
    process.arguments = arguments
    process.standardInput = input
    process.standardOutput = output
    process.standardError = errors
    process.environment = environment
  }

  func start() throws {
    // A child that has exited must surface as a failed call, not as SIGPIPE
    // ending the app. The flag is per descriptor.
    _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
    output.fileHandleForReading.readabilityHandler = { [weak self] handle in
      let chunk = handle.availableData
      if chunk.isEmpty { handle.readabilityHandler = nil; return }
      self?.receive(chunk)
    }
    errors.fileHandleForReading.readabilityHandler = { [weak self] handle in
      let chunk = handle.availableData
      if chunk.isEmpty { handle.readabilityHandler = nil; return }
      self?.receiveError(chunk)
    }
    process.terminationHandler = { [weak self] process in self?.handleExit(process.terminationStatus) }
    try process.run()
  }

  private func receiveError(_ chunk: Data) {
    lock.lock(); defer { lock.unlock() }
    errorTail.append(chunk)
    if errorTail.count > 4096 { errorTail = errorTail.suffix(4096) }
  }

  private func receive(_ chunk: Data) {
    lock.lock()
    buffer.append(chunk)
    var messages: [Data] = []
    while let newline = buffer.firstIndex(of: 0x0A) {
      messages.append(Data(buffer[buffer.startIndex..<newline]))
      buffer.removeSubrange(buffer.startIndex...newline)
    }
    let overflow = buffer.count > Self.lineLimit
    if overflow { buffer.removeAll() }
    lock.unlock()
    for message in messages where !message.isEmpty { deliver(message) }
    if overflow { terminate() }
  }

  private func deliver(_ message: Data) {
    guard let object = (try? JSONSerialization.jsonObject(with: message)) as? [String: Any],
      let id = object["id"] as? Int
    else { return }
    lock.lock()
    let continuation = pending.removeValue(forKey: id)
    lock.unlock()
    guard let continuation else { return }
    if let error = object["error"] as? [String: Any] {
      continuation.resume(throwing: AgentFailure(message: error["message"] as? String ?? "The tool server returned an error."))
    } else {
      continuation.resume(returning: object["result"] as? [String: Any] ?? [:])
    }
  }

  private func handleExit(_ status: Int32) {
    lock.lock()
    guard !exited else { lock.unlock(); return }
    exited = true
    let waiting = pending
    pending.removeAll()
    let tail = String(decoding: errorTail, as: UTF8.self)
    lock.unlock()
    output.fileHandleForReading.readabilityHandler = nil
    errors.fileHandleForReading.readabilityHandler = nil
    for (_, continuation) in waiting {
      continuation.resume(throwing: AgentFailure(message: "The local tool server stopped before answering."))
    }
    onExit(status, agentRedactedError(tail.trimmingCharacters(in: .whitespacesAndNewlines)))
  }

  func request(_ method: String, params: [String: Any]) async throws -> [String: Any] {
    try await withCheckedThrowingContinuation { continuation in
      lock.lock()
      guard !exited else {
        lock.unlock()
        continuation.resume(throwing: AgentFailure(message: "The local tool server is not running."))
        return
      }
      let id = nextID
      nextID += 1
      pending[id] = continuation
      lock.unlock()
      do {
        var line = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": id, "method": method, "params": params])
        line.append(0x0A)
        try input.fileHandleForWriting.write(contentsOf: line)
      } catch {
        lock.lock()
        let waiting = pending.removeValue(forKey: id)
        lock.unlock()
        waiting?.resume(throwing: AgentFailure(message: "The local tool server is not accepting requests."))
      }
    }
  }

  func notify(_ method: String) throws {
    var line = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "method": method])
    line.append(0x0A)
    try input.fileHandleForWriting.write(contentsOf: line)
  }

  // Asks politely, then guarantees the child is gone: a half-closed tool server
  // must not outlive the switch that started it.
  func terminate() {
    guard process.isRunning else { return }
    process.terminate()
    let pid = process.processIdentifier
    DispatchQueue.global().asyncAfter(deadline: .now() + 1) { kill(pid, SIGKILL) }
  }
}
