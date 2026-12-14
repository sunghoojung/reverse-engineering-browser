import Foundation

// The Claude subscription loop: `claude -p` over stream-json, on the shared
// turn handling of AgentCLIDriver (AgentCLI.swift). Foundation only, so it
// compiles into tools/check-agent-core.swift.

@MainActor
final class AgentClaudeDriver: AgentCLIDriver {
  private var verified = false
  private var currentMessage = ""

  override func rebToolName(_ cliName: String) -> String? {
    cliName.hasPrefix("mcp__reb__") && cliName.count > 10 ? String(cliName.dropFirst(10)) : nil
  }

  // Each flag removes something the CLI would otherwise bring: built-in tools
  // (`--tools ""`), every other MCP server (`--strict-mcp-config`), user and
  // project settings, hooks and CLAUDE.md (`--setting-sources ""`), skills and
  // slash commands, and the on-disk session. `--bare` is not used: it ignores
  // the claude.ai login and accepts only an API key.
  override func launchArguments() throws -> [String] {
    let server: [String: Any] = [
      "type": "stdio", "command": configuration.apiExecutable.path, "args": configuration.mcpArguments,
      "env": configuration.mcpEnvironment,
    ]
    let mcp = String(decoding: try JSONSerialization.data(withJSONObject: ["mcpServers": ["reb": server]]), as: UTF8.self)
    var arguments = [
      "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
      "--permission-prompt-tool", "stdio", "--permission-mode", "default", "--strict-mcp-config", "--mcp-config", mcp,
      "--tools", "", "--setting-sources", "", "--settings", #"{"disableAllHooks":true}"#, "--disable-slash-commands",
      "--no-session-persistence", "--system-prompt", agentSystemPrompt(configuration.permission),
    ]
    if !configuration.model.isEmpty && configuration.model != "default" { arguments += ["--model", configuration.model] }
    // Tools the graph would not list are hidden from the model, not just refused.
    let hidden = listedToolNames.filter { name in !tools.contains { $0.name == name } }.map { "mcp__reb__\($0)" }
    if !hidden.isEmpty { arguments += ["--disallowed-tools", hidden.joined(separator: ",")] }
    return arguments
  }

  override func didLaunch() async throws {
    verified = false
    try write(["type": "control_request", "request_id": "origin-trace-initialize", "request": ["subtype": "initialize"]])
  }

  override func deliver(_ text: String) throws {
    try write([
      "type": "user", "message": ["role": "user", "content": [["type": "text", "text": text]]],
      "parent_tool_use_id": NSNull(), "session_id": "",
    ])
  }

  override func handle(_ line: [String: Any]) {
    switch line["type"] as? String {
    case "system":
      if line["subtype"] as? String == "init" { verify(line) }
    case "stream_event":
      guard let event = line["event"] as? [String: Any] else { return }
      streamEvent(event)
    case "user":
      let content = (line["message"] as? [String: Any])?["content"] as? [[String: Any]] ?? []
      for block in content where block["type"] as? String == "tool_result" {
        guard let id = block["tool_use_id"] as? String else { continue }
        toolFinished(id, text: Self.resultText(block["content"]), isError: block["is_error"] as? Bool == true)
      }
    case "control_request":
      controlRequest(line)
    case "result":
      result(line)
    case "rate_limit_event":
      let info = line["rate_limit_info"] as? [String: Any]
      if info?["status"] as? String == "rejected" { notice("Your Claude plan's usage limit was reached for now.") }
    default:
      return
    }
  }

  // The CLI reports what it loaded before the first request. Anything beyond
  // the one reb-api server, or an API key in place of the login, ends it.
  private func verify(_ line: [String: Any]) {
    let tools = line["tools"] as? [String] ?? []
    let servers = (line["mcp_servers"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String }
    let foreign = tools.filter { rebToolName($0) == nil } + servers.filter { $0 != "reb" }.map { "server \($0)" }
    if !foreign.isEmpty {
      abort("The Claude CLI loaded more than the reb-api tools (\(foreign.prefix(6).joined(separator: ", "))), so it was stopped.")
      return
    }
    if let source = line["apiKeySource"] as? String, source != "none" {
      abort("The Claude CLI is set to use an API key (\(source)) instead of your claude.ai login, so it was stopped.")
      return
    }
    verified = true
  }

  private func streamEvent(_ event: [String: Any]) {
    switch event["type"] as? String {
    case "message_start":
      currentMessage = (event["message"] as? [String: Any])?["id"] as? String ?? ""
    case "content_block_delta":
      let delta = event["delta"] as? [String: Any]
      if delta?["type"] as? String == "text_delta", let piece = delta?["text"] as? String { text(piece) }
    case "content_block_stop", "message_stop":
      finishText()
    default:
      return
    }
  }

  private func controlRequest(_ line: [String: Any]) {
    guard let requestId = line["request_id"] as? String else { return }
    let request = line["request"] as? [String: Any] ?? [:]
    guard request["subtype"] as? String == "can_use_tool" else {
      try? write(["type": "control_response", "response": ["subtype": "error", "request_id": requestId,
        "error": "Origin Trace does not answer this request."]])
      return
    }
    let input = request["input"] as? [String: Any] ?? [:]
    let callId = request["tool_use_id"] as? String ?? requestId
    guard verified else {
      try? write(["type": "control_response", "response": ["subtype": "success", "request_id": requestId,
        "response": ["behavior": "deny", "message": "The CLI's tool surface was not verified."]]])
      abort("The Claude CLI asked to run a tool before reporting what it loaded, so it was stopped.")
      return
    }
    permission(callId: callId, cliName: request["tool_name"] as? String ?? "", input: input) { [weak self] allow, message in
      let response: [String: Any] = allow
        ? ["behavior": "allow", "updatedInput": input]
        : ["behavior": "deny", "message": message ?? "Denied."]
      try? self?.write(["type": "control_response", "response": ["subtype": "success", "request_id": requestId, "response": response]])
    }
  }

  private func result(_ line: [String: Any]) {
    guard let turn else { return }
    let usage = line["usage"] as? [String: Any] ?? [:]
    let count = { (key: String) in (usage[key] as? NSNumber)?.intValue ?? 0 }
    turn.inputTokens = count("input_tokens") + count("cache_read_input_tokens") + count("cache_creation_input_tokens")
    turn.outputTokens = count("output_tokens")
    let failed = line["is_error"] as? Bool == true || (line["subtype"] as? String ?? "success") != "success"
    if failed {
      let detail = line["result"] as? String ?? (line["errors"] as? [String])?.joined(separator: " ") ?? (line["subtype"] as? String ?? "")
      endTurn(error: "The Claude CLI ended the turn with an error\(detail.isEmpty ? "." : ": \(detail.prefix(600))")")
    } else {
      endTurn(notice: line["stop_reason"] as? String == "refusal" ? "The provider declined this request." : nil)
    }
  }

  nonisolated static func resultText(_ content: Any?) -> String {
    if let text = content as? String { return text }
    return (content as? [[String: Any]] ?? []).compactMap { $0["text"] as? String }.joined(separator: "\n")
  }
}
