import Foundation

// The page's only way to a model provider: the one endpoint per provider a
// request may go to, and the proxy that forwards it there with the Keychain
// key or ChatGPT access token added here, never by the page. Foundation only,
// so it compiles into tools/check-agent-core.swift.

// Where a model request from the page may go. Exactly one endpoint per
// provider, POST only, over HTTPS to the provider's own host: this is a
// transport for the two chat models, not a general proxy.
struct AgentProviderRoute: Equatable {
  let provider: AgentProviderKind
  let target: URL

  // The SDKs send these; nothing else from the page is forwarded. Credentials
  // and cookies are never on this list, so a key the page sent is dropped.
  static let forwardedRequestHeaders: Set<String> = [
    "content-type", "accept", "anthropic-version", "anthropic-beta", "idempotency-key", "openai-beta",
  ]
  // Enough for the SDKs to report errors and honor retry hints.
  static let returnedResponseHeaders: Set<String> = [
    "content-type", "request-id", "x-request-id", "retry-after", "retry-after-ms", "x-should-retry",
  ]
  static func resolve(_ raw: String, method: String, standIn: URL?) -> AgentProviderRoute? {
    guard method.uppercased() == "POST", let components = URLComponents(string: raw),
      components.scheme == "https", components.user == nil, components.password == nil,
      components.port == nil, components.fragment == nil,
      let host = components.host,
      let provider = AgentProviderKind.allCases.first(where: { $0.host == host }), provider.supportsKey,
      components.path == provider.modelPath
    else { return nil }
    // The Anthropic SDK marks beta requests with exactly this query.
    let query = components.percentEncodedQuery
    guard query == nil || (provider == .claude && query == "beta=true") else { return nil }
    var target = URLComponents()
    if let standIn, var local = URLComponents(url: standIn, resolvingAgainstBaseURL: false) {
      local.path = provider.modelPath
      local.percentEncodedQuery = query
      target = local
    } else {
      target.scheme = "https"
      target.host = host
      target.path = provider.modelPath
      target.percentEncodedQuery = query
    }
    guard let url = target.url else { return nil }
    return AgentProviderRoute(provider: provider, target: url)
  }

  static func forwarded(_ headers: [String: String]) -> [String: String] {
    var result: [String: String] = [:]
    for (name, value) in headers where forwardedRequestHeaders.contains(name.lowercased()) {
      result[name.lowercased()] = value
    }
    return result
  }

  func request(headers: [String: String], body: Data, key: String?) throws -> URLRequest {
    // No size cap of its own: a request the provider cannot take, it refuses
    // with a status the page reports.
    guard (try? JSONSerialization.jsonObject(with: body)) is [String: Any] else {
      throw AgentFailure(message: "The model request body is not a JSON object.")
    }
    var request = URLRequest(url: target)
    request.httpMethod = "POST"
    for (name, value) in Self.forwarded(headers) { request.setValue(value, forHTTPHeaderField: name) }
    provider.authorize(&request, key: key)
    request.httpBody = body
    return request
  }
}

// Streams one provider response back to the page as base64 chunks on SSE event
// boundaries, so token streaming reaches the SDK's parser unchanged.
final class AgentProviderProxy: @unchecked Sendable {
  private let session: URLSession
  private let lock = NSLock()
  // Each running request by the page's id, with a token so that a finished
  // request removes only its own entry: an id the page reuses after a cancel
  // stays registered, and so cancelAll still reaches it.
  private var tasks: [String: (token: UUID, task: Task<Void, Never>)] = [:]
  // Counts cancelAll calls. A caller reads `ticket` where it checks its gate
  // (data sharing, the agent being on) and passes it to start: a request
  // starts only if no cancelAll came in between. The comparison and the
  // task's registration share the lock with cancelAll, so a request either
  // starts before cancelAll and is cancelled by it, or never starts. Without
  // it, a request gated before a cancelAll but registered after it, across
  // an await or the hop into start, would still reach the provider.
  private var generation = 0
  // Coalesces bytes to about one SSE event per message to the page.
  private static let chunkBytes = 16 * 1024

  init(session: URLSession) { self.session = session }

  var inFlight: Int { lock.lock(); defer { lock.unlock() }; return tasks.count }
  var ticket: Int { lock.lock(); defer { lock.unlock() }; return generation }

  func start(id: String, ticket: Int, request: URLRequest, emit: @escaping @Sendable ([String: Any]) async -> Void) async throws -> [String: Any] {
    try await withCheckedThrowingContinuation { continuation in
      lock.lock()
      defer { lock.unlock() }
      guard ticket == generation else {
        continuation.resume(throwing: AgentFailure(message: "The request was cancelled."))
        return
      }
      guard tasks[id] == nil else {
        continuation.resume(throwing: AgentFailure(message: "A model request with this id is already running."))
        return
      }
      let token = UUID()
      let task = Task.detached { [session] in
        var answered = false
        defer { self.finish(id, token) }
        do {
          try Task.checkCancellation()
          let (bytes, response) = try await session.bytes(for: request)
          guard let http = response as? HTTPURLResponse else { throw AgentFailure(message: "The provider returned an invalid response.") }
          var headers: [String: String] = [:]
          for (name, value) in http.allHeaderFields {
            guard let name = (name as? String)?.lowercased(), Self.isReturned(name) else { continue }
            headers[name] = "\(value)"
          }
          answered = true
          continuation.resume(returning: ["status": http.statusCode, "headers": headers])
          if !(200..<300).contains(http.statusCode) {
            // Error bodies can echo a masked key, so they are bounded and scrubbed.
            var collected = Data()
            for try await byte in bytes {
              collected.append(byte)
              if collected.count >= 64 * 1024 { break }
            }
            let text = agentRedactedKeys(String(decoding: collected, as: UTF8.self))
            await emit(["type": "fetchChunk", "id": id, "data": Data(text.utf8).base64EncodedString()])
            await emit(["type": "fetchEnd", "id": id])
            return
          }
          var buffer = Data()
          buffer.reserveCapacity(Self.chunkBytes)
          var newline = false
          for try await byte in bytes {
            buffer.append(byte)
            let boundary = byte == 0x0A && newline
            newline = byte == 0x0A
            if boundary || buffer.count >= Self.chunkBytes {
              await emit(["type": "fetchChunk", "id": id, "data": buffer.base64EncodedString()])
              buffer.removeAll(keepingCapacity: true)
            }
          }
          if !buffer.isEmpty { await emit(["type": "fetchChunk", "id": id, "data": buffer.base64EncodedString()]) }
          await emit(["type": "fetchEnd", "id": id])
        } catch {
          let message = Task.isCancelled ? "The request was cancelled." : agentRedactedError(error.localizedDescription)
          if answered { await emit(["type": "fetchError", "id": id, "message": message]) }
          else { continuation.resume(throwing: AgentFailure(message: message)) }
        }
      }
      tasks[id] = (token, task)
    }
  }

  // One short provider request, such as a model list, under the same ticket
  // and cancellation as a stream.
  func data(ticket: Int, request: URLRequest) async throws -> (Data, URLResponse) {
    final class Answer: @unchecked Sendable { var value: (Data, URLResponse)? }
    let id = "data-\(UUID().uuidString)"
    let token = UUID()
    let answer = Answer()
    let task: Task<Void, Never>? = lock.withLock {
      guard ticket == generation else { return nil }
      let task = Task.detached { [session] in
        defer { self.finish(id, token) }
        do {
          try Task.checkCancellation()
          answer.value = try await session.data(for: request)
        } catch {}
      }
      tasks[id] = (token, task)
      return task
    }
    guard let task else { throw AgentFailure(message: "The request was cancelled.") }
    await task.value
    guard !task.isCancelled, let value = answer.value else { throw AgentFailure(message: "The request was cancelled.") }
    return value
  }

  private static func isReturned(_ name: String) -> Bool {
    AgentProviderRoute.returnedResponseHeaders.contains(name) || name.hasPrefix("anthropic-ratelimit-")
  }

  private func finish(_ id: String, _ token: UUID) {
    lock.lock()
    if tasks[id]?.token == token { tasks.removeValue(forKey: id) }
    lock.unlock()
  }

  func cancel(_ id: String) {
    lock.lock()
    let entry = tasks.removeValue(forKey: id)
    lock.unlock()
    entry?.task.cancel()
  }

  // Every running request ends, and none gated before this call starts.
  func cancelAll() {
    lock.lock()
    generation += 1
    let all = tasks.values.map(\.task)
    tasks.removeAll()
    lock.unlock()
    all.forEach { $0.cancel() }
  }
}
