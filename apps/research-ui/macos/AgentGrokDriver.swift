import Foundation

// The Grok subscription loop: `grok agent stdio` over ACP JSON-RPC, on the
// shared turn handling of AgentCLIDriver (AgentCLI.swift). Foundation only, so
// it compiles into tools/check-agent-core.swift.

@MainActor
final class AgentGrokDriver: AgentCLIDriver {
  // Process-scoped switches that keep the researcher's Grok setup out of this
  // session: no cross-session memory, subagents or web fetch, no Claude,
  // Cursor or Codex skills, rules, agents, MCP servers, hooks or sessions, no
  // update check. Folder trust is off so the private folder's own MCP stubs
  // (below) apply without a prompt; that folder holds nothing else.
  nonisolated static let isolation: [String: String] = {
    var values = [
      "GROK_FOLDER_TRUST": "0", "GROK_MEMORY": "0", "GROK_SUBAGENTS": "0", "GROK_WEB_FETCH": "0",
      "GROK_DISABLE_AUTOUPDATER": "1",
    ]
    for vendor in ["CLAUDE", "CURSOR", "CODEX"] {
      for surface in ["SKILLS", "RULES", "AGENTS", "MCPS", "HOOKS", "SESSIONS"] { values["GROK_\(vendor)_\(surface)_ENABLED"] = "0" }
    }
    return values
  }()
  // The model sees only these two: Grok reaches MCP tools through them.
  nonisolated static let allowedTools: Set<String> = ["search_tool", "use_tool"]
  private var nextId = 1
  private var pending: [Int: (Result<[String: Any], AgentFailure>) -> Void] = [:]
  private var sessionId: String?
  private var promptId: Int?
  // session/new answers before the tool server has connected; a first prompt
  // sent then finds no reb-api tools.
  private var toolsReady: Bool?
  private var toolsWaiter: CheckedContinuation<Void, Never>?
  private var toolsWait = 0

  override func rebToolName(_ cliName: String) -> String? {
    cliName.hasPrefix("reb__") && cliName.count > 5 ? String(cliName.dropFirst(5)) : nil
  }

  var profileURL: URL { workingDirectory.appendingPathComponent("origin-trace-agent.md") }
  var configURL: URL { workingDirectory.appendingPathComponent(".grok/config.toml") }

  override func launchEnvironment() -> [String: String] {
    AgentCLILocator.environment(baseEnvironment, executable: executable, extra: Self.isolation)
  }

  override func launchArguments() throws -> [String] {
    var arguments = ["--permission-mode", "default", "--disable-web-search", "--no-subagents", "agent", "--agent-profile",
      profileURL.path, "--no-leader"]
    if !configuration.model.isEmpty && configuration.model != "default" { arguments += ["-m", configuration.model] }
    return arguments + ["stdio"]
  }

  // An agent profile with only the two MCP tools and the shared system prompt.
  nonisolated static func profile(_ level: AgentPermission) -> String {
    """
    ---
    name: origin-trace-agent
    description: Origin Trace research assistant with only the reb-api tools.
    prompt_mode: minimal
    permission_mode: default
    agents_md: false
    tools:
      - search_tool
      - use_tool
    ---

    \(agentSystemPrompt(level))

    The reb-api tools are reached through search_tool and use_tool. Their names start with reb__.

    """
  }

  // Grok merges MCP servers from the researcher's own configuration into
  // every ACP session, whatever the client sends. A server of the same name
  // in this folder's .grok/config.toml replaces it, so each one is replaced
  // by a disabled stub. `grok inspect` then has to show none left.
  override func prepareLaunch() async throws {
    let manager = FileManager.default
    try manager.createDirectory(at: configURL.deletingLastPathComponent(), withIntermediateDirectories: true,
      attributes: [.posixPermissions: 0o700])
    try Data(Self.profile(configuration.permission).utf8).write(to: profileURL, options: .atomic)
    var stubs = Self.stubbedNames(in: (try? String(contentsOf: configURL, encoding: .utf8)) ?? "")
    try Self.writeStubs(stubs, to: configURL)
    var report = try await inspect()
    let enabled = Self.enabledServers(report)
    if !enabled.isEmpty {
      guard enabled.allSatisfy(Self.isStubbable) else {
        throw AgentFailure(message: "Your Grok configuration has an MCP server Origin Trace cannot turn off for this session, so Grok was not started.")
      }
      stubs.formUnion(enabled)
      try Self.writeStubs(stubs, to: configURL)
      report = try await inspect()
    }
    let left = Self.enabledServers(report)
    let hooks = (report["hooks"] as? [Any])?.count ?? 0
    let plugins = (report["plugins"] as? [Any])?.count ?? 0
    guard left.isEmpty, hooks == 0, plugins == 0 else {
      var loaded = left.map { "MCP server \($0)" }
      if hooks > 0 { loaded.append("\(hooks) hook\(hooks == 1 ? "" : "s")") }
      if plugins > 0 { loaded.append("\(plugins) plugin\(plugins == 1 ? "" : "s")") }
      throw AgentFailure(message: "Grok would load \(loaded.prefix(4).joined(separator: ", ")) from your settings, so it was not started.")
    }
  }

  private func inspect() async throws -> [String: Any] {
    guard let result = await AgentChildProcess.run(executable, ["inspect", "--json"], environment: launchEnvironment(),
      directory: workingDirectory, timeout: 30),
      result.status == 0, let report = (try? JSONSerialization.jsonObject(with: result.output)) as? [String: Any]
    else { throw AgentFailure(message: "Origin Trace could not check what the Grok CLI loads, so it was not started.") }
    return report
  }

  nonisolated static func enabledServers(_ report: [String: Any]) -> Set<String> {
    Set((report["mcpServers"] as? [[String: Any]] ?? []).compactMap { server in
      server["disabled"] as? Bool == true ? nil : (server["name"] as? String ?? "?")
    })
  }

  nonisolated static func isStubbable(_ name: String) -> Bool {
    name.range(of: "^[A-Za-z0-9 _.@:/+-]{1,128}$", options: .regularExpression) != nil
  }

  nonisolated static func stubbedNames(in config: String) -> Set<String> {
    Set(config.split(separator: "\n").compactMap { line -> String? in
      guard line.hasPrefix("[mcp_servers.\""), line.hasSuffix("\"]") else { return nil }
      let name = String(line.dropFirst(14).dropLast(2))
      return isStubbable(name) ? name : nil
    })
  }

  nonisolated static func writeStubs(_ names: Set<String>, to url: URL) throws {
    var text = "# Written by Origin Trace. Its agent's Grok session runs with only the reb-api\n"
    text += "# tool server, so each MCP server from your Grok settings is replaced here by a\n# disabled stub.\n"
    for name in names.sorted() where isStubbable(name) {
      text += "\n[mcp_servers.\"\(name)\"]\ncommand = \"/usr/bin/false\"\nenabled = false\n"
    }
    try Data(text.utf8).write(to: url, options: .atomic)
  }

  override func didLaunch() async throws {
    sessionId = nil
    let initialized = try await request("initialize", [
      "protocolVersion": 1,
      "clientCapabilities": ["fs": ["readTextFile": false, "writeTextFile": false], "terminal": false],
      "clientInfo": ["name": "origin-trace", "version": "1"],
    ])
    let methods = (initialized["authMethods"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
    guard methods.contains("cached_token") else {
      throw AgentFailure(message: "This Grok CLI does not offer its saved sign-in to other apps. Update Grok, then try again.")
    }
    do {
      _ = try await request("authenticate", ["methodId": "cached_token"])
    } catch {
      throw AgentFailure(message: "The Grok CLI is not signed in. Run grok login in Terminal, then ask again.")
    }
    let server: [String: Any] = [
      "name": "reb", "command": configuration.apiExecutable.path, "args": configuration.mcpArguments,
      "env": configuration.mcpEnvironment.sorted { $0.key < $1.key }.map { ["name": $0.key, "value": $0.value] },
    ]
    let session = try await request("session/new", ["cwd": workingDirectory.path, "mcpServers": [server]], timeout: 90)
    guard let id = session["sessionId"] as? String, !id.isEmpty else {
      throw AgentFailure(message: "The Grok CLI did not open a session.")
    }
    sessionId = id
    if toolsReady == nil {
      toolsWait += 1
      let wait = toolsWait
      await withCheckedContinuation { continuation in
        toolsWaiter = continuation
        DispatchQueue.main.asyncAfter(deadline: .now() + 15) { [weak self] in
          MainActor.assumeIsolated { if self?.toolsWait == wait { self?.toolsSettled(nil) } }
        }
      }
    }
    guard toolsReady != false else { throw AgentFailure(message: "The reb-api tool server did not start inside the Grok CLI.") }
  }

  private func toolsSettled(_ ready: Bool?) {
    if let ready, toolsReady == nil { toolsReady = ready }
    toolsWaiter?.resume()
    toolsWaiter = nil
  }

  override func deliver(_ text: String) throws {
    guard let sessionId else { throw AgentFailure(message: "The Grok CLI has no open session.") }
    let id = nextId
    nextId += 1
    promptId = id
    pending[id] = { [weak self] outcome in self?.promptEnded(outcome) }
    try write(["jsonrpc": "2.0", "id": id, "method": "session/prompt",
      "params": ["sessionId": sessionId, "prompt": [["type": "text", "text": text]]]])
  }

  private func request(_ method: String, _ params: [String: Any], timeout: TimeInterval = 60) async throws -> [String: Any] {
    let id = nextId
    nextId += 1
    return try await withCheckedThrowingContinuation { continuation in
      pending[id] = { outcome in
        switch outcome {
        case .success(let value): continuation.resume(returning: value)
        case .failure(let failure): continuation.resume(throwing: failure)
        }
      }
      do {
        try write(["jsonrpc": "2.0", "id": id, "method": method, "params": params])
      } catch {
        pending.removeValue(forKey: id)?(.failure(AgentFailure(message: "The Grok CLI is not accepting requests.")))
        return
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + timeout) { [weak self] in
        MainActor.assumeIsolated {
          self?.pending.removeValue(forKey: id)?(.failure(AgentFailure(message: "The Grok CLI did not answer \(method) in time.")))
        }
      }
    }
  }

  override func cliStopped() {
    let waiting = pending
    pending.removeAll()
    sessionId = nil
    toolsReady = nil
    toolsSettled(nil)
    // The turn's own ending is decided by whoever stopped the CLI.
    for (id, callback) in waiting where id != promptId {
      callback(.failure(AgentFailure(message: "The Grok CLI stopped.")))
    }
    promptId = nil
  }

  override func handle(_ line: [String: Any]) {
    let method = (line["method"] as? String).map { $0.hasPrefix("_") ? String($0.dropFirst()) : $0 }
    if let method {
      if let id = line["id"] { agentRequest(method, id: id, params: line["params"] as? [String: Any] ?? [:]) }
      else { notification(method, params: line["params"] as? [String: Any] ?? [:]) }
      return
    }
    guard let id = (line["id"] as? NSNumber)?.intValue, let callback = pending.removeValue(forKey: id) else { return }
    if let failure = line["error"] as? [String: Any] {
      callback(.failure(AgentFailure(message: failure["message"] as? String ?? "The Grok CLI returned an error.")))
    } else {
      callback(.success(line["result"] as? [String: Any] ?? [:]))
    }
  }

  private func agentRequest(_ method: String, id: Any, params: [String: Any]) {
    guard method == "session/request_permission" else {
      try? write(["jsonrpc": "2.0", "id": id, "error": ["code": -32601, "message": "Origin Trace does not offer \(method)."]])
      return
    }
    let call = params["toolCall"] as? [String: Any] ?? [:]
    let raw = call["rawInput"] as? [String: Any] ?? [:]
    let callId = call["toolCallId"] as? String ?? UUID().uuidString
    let options = params["options"] as? [[String: Any]] ?? []
    let option = { (kind: String) in options.first { $0["kind"] as? String == kind }?["optionId"] as? String }
    let reply = { [weak self] (choice: String?) in
      let outcome: [String: Any] = choice.map { ["outcome": "selected", "optionId": $0] } ?? ["outcome": "cancelled"]
      try? self?.write(["jsonrpc": "2.0", "id": id, "result": ["outcome": outcome]])
    }
    let allowOnce = option("allow_once"), rejectOnce = option("reject_once")
    // Only a use_tool call names a reb-api tool. Never answer allow_always.
    guard raw["variant"] as? String == "UseTool", let name = raw["tool_name"] as? String, allowOnce != nil else {
      reply(rejectOnce)
      abort("The Grok CLI asked to run \(String(describing: call["title"] ?? "a tool").prefix(80)), which is not a reb-api tool, so it was stopped.")
      return
    }
    permission(callId: callId, cliName: name, input: raw["tool_input"]) { allow, _ in reply(allow ? allowOnce : rejectOnce) }
  }

  private func notification(_ method: String, params: [String: Any]) {
    switch method {
    case "session/update":
      sessionUpdate(params["update"] as? [String: Any] ?? [:])
    case "x.ai/mcp/servers_updated":
      let names = (params["mcpServers"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String }
      if !names.isEmpty {
        let message = "Grok loaded MCP servers from your settings (\(names.prefix(4).joined(separator: ", "))), so it was stopped."
        if turn != nil { abort(message) } else { terminate(); error(message) }
      }
    case "x.ai/mcp_initialized":
      toolsSettled(true)
    case "x.ai/mcp/server_status" where params["name"] as? String == "reb":
      if params["status"] as? String == "ready" { toolsSettled(true) }
      else if params["status"] as? String == "failed" { toolsSettled(false) }
    case "x.ai/session_notification":
      let update = params["update"] as? [String: Any] ?? [:]
      if update["sessionUpdate"] as? String == "turn_completed", let usage = update["usage"] as? [String: Any], let turn {
        turn.inputTokens = (usage["inputTokens"] as? NSNumber)?.intValue ?? turn.inputTokens
        turn.outputTokens = (usage["outputTokens"] as? NSNumber)?.intValue ?? turn.outputTokens
      }
    default:
      return
    }
  }

  private func sessionUpdate(_ update: [String: Any]) {
    switch update["sessionUpdate"] as? String {
    case "agent_message_chunk":
      let content = update["content"] as? [String: Any]
      if content?["type"] as? String == "text", let piece = content?["text"] as? String { text(piece) }
    case "tool_call":
      let meta = (update["_meta"] as? [String: Any])?["x.ai/tool"] as? [String: Any]
      let kind = meta?["name"] as? String ?? update["title"] as? String ?? ""
      guard Self.allowedTools.contains(kind) else {
        abort("The Grok CLI started a built-in tool (\(kind.prefix(60))), so it was stopped.")
        return
      }
      finishText()
      // Discovery lists only this session's reb-api tools and runs without a
      // prompt, so it is shown as a read.
      if kind == "search_tool", let id = update["toolCallId"] as? String {
        toolStarted(id, name: "search_tool", arguments: Self.argumentText(update["rawInput"]), readOnly: true)
      }
    case "tool_call_update":
      guard let id = update["toolCallId"] as? String, let status = update["status"] as? String,
        status == "completed" || status == "failed"
      else { return }
      let output = Self.outputText(update)
      toolFinished(id, text: output.text, isError: status == "failed" || output.isError)
    default:
      return
    }
  }

  nonisolated static func outputText(_ update: [String: Any]) -> (text: String, isError: Bool) {
    if let raw = update["rawOutput"] as? [String: Any] {
      if let output = raw["output"] as? [String: Any], output.count == 1, let entry = output.first, let text = entry.value as? String {
        return (text, entry.key.localizedCaseInsensitiveContains("error"))
      }
      if let text = raw["output"] as? String { return (text, false) }
      return (argumentText(raw), false)
    }
    let blocks = update["content"] as? [[String: Any]] ?? []
    let text = blocks.compactMap { ($0["content"] as? [String: Any])?["text"] as? String }.joined(separator: "\n")
    return (text, false)
  }

  private func promptEnded(_ outcome: Result<[String: Any], AgentFailure>) {
    promptId = nil
    guard turn != nil else { return }
    switch outcome {
    case .failure(let failure):
      endTurn(error: "The Grok CLI ended the turn with an error: \(failure.message.prefix(600))")
    case .success(let result):
      switch result["stopReason"] as? String {
      // Grok ends the whole turn when a call is rejected; that is not a Stop.
      case "cancelled" where (turn?.denied ?? 0) > 0: endTurn(notice: "Grok ended this turn after the denied call.")
      case "cancelled": endTurn(stopped: true)
      case "refusal": endTurn(notice: "The provider declined this request.")
      case "max_tokens", "max_turn_requests": endTurn(notice: "The Grok CLI stopped this turn at its own limit.")
      default: endTurn()
      }
    }
  }
}
