import Foundation

// The command or configuration that connects the researcher's own coding agent
// to Origin Trace, for Settings' Agents pane. It runs the bundled reb-api's
// MCP server (`reb-api mcp`) on the endpoint file live sessions publish, as
// scripts/reb-api-mcp.sh does from a checkout
// (docs/development/local-coding-agents.md). Foundation only, so it compiles
// into tools/check-agent-core.swift, which starts the server it names.

enum AgentClient: CaseIterable {
  case claude, codex, other

  var label: String {
    switch self {
    case .claude: return "Claude Code"
    case .codex: return "Codex"
    case .other: return "Other MCP client"
    }
  }
}

struct AgentConnection {
  var client: AgentClient
  var level: AgentPermission
  var apiPath: String
  var endpointPath: String

  // Where the launcher publishes a live session's endpoint (options.sh).
  static func endpointPath(environment: [String: String], home: String) -> String {
    if let path = environment["REB_ACTIVE_ENDPOINT_FILE"], !path.isEmpty { return path }
    return home + "/.config/origin-trace/reb-api.endpoint"
  }

  var arguments: [String] {
    ["mcp", "--endpoint-file", endpointPath, "--require-live", "--permission", level.rawValue]
  }

  // A shell command for Claude Code and Codex, and the mcpServers object other
  // clients read.
  var text: String {
    switch client {
    case .claude: return command(["claude", "mcp", "add", "--transport", "stdio", "origin-trace", "--"])
    case .codex: return command(["codex", "mcp", "add", "origin-trace", "--"])
    case .other:
      let object = ["mcpServers": ["origin-trace": ["command": apiPath, "args": arguments] as [String: Any]]]
      let data = try? JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
      return String(decoding: data ?? Data(), as: UTF8.self)
    }
  }

  private func command(_ start: [String]) -> String {
    (start + [apiPath] + arguments).map(Self.shellWord).joined(separator: " ")
  }

  static func shellWord(_ word: String) -> String {
    let plain = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-./=:")
    if !word.isEmpty, word.unicodeScalars.allSatisfy(plain.contains) { return word }
    return "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'"
  }

  // What the level lets the agent read, and where it goes.
  var levelNote: String {
    let provider = " goes to that client's model provider."
    switch level {
    case .readOnly:
      return "Reads identifiers, counts, URLs and hosts, never source, bodies or cookie values, and cannot act. What it reads" + provider
    case .ask:
      return "Reads what Read only does, and can act on the browser and stored data; keep your client asking first. What it reads" + provider
    case .auto:
      return "Reads what Read only does, and can act without asking if your client allows it. What it reads" + provider
    case .full:
      return "Reads all captured content, including source, bodies, cookies and credential headers, and can start and drive sessions. That content" + provider
    }
  }

  var instruction: String {
    let how: String
    switch client {
    case .claude, .codex: how = "Run this in Terminal, then restart \(client.label)."
    case .other: how = "Add this to the client's MCP configuration, then restart it."
    }
    let when = level == .full ? "" : " A live session must be running when the client starts it."
    return how + when + " The path names this copy of Origin Trace."
  }
}
