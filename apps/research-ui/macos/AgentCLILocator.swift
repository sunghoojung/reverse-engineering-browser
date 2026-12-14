import Foundation

// Finding a subscription CLI and its environment: the executable, the
// allowlisted environment it runs with and its private working folder.
// Foundation only, so it compiles into tools/check-agent-core.swift.

enum AgentCLILocator {
  static func name(_ provider: AgentProviderKind) -> String { provider == .grok ? "grok" : "claude" }

  // An app opened from Finder has a minimal PATH, so the usual install
  // locations are searched too. REB_AGENT_CLAUDE_CLI and REB_AGENT_GROK_CLI
  // name an absolute executable instead (tests use stand-ins this way).
  static func find(_ provider: AgentProviderKind, environment: [String: String]) -> URL? {
    let name = name(provider)
    let manager = FileManager.default
    let override = provider == .grok ? "REB_AGENT_GROK_CLI" : "REB_AGENT_CLAUDE_CLI"
    if let raw = environment[override] {
      return raw.hasPrefix("/") && manager.isExecutableFile(atPath: raw) ? URL(fileURLWithPath: raw) : nil
    }
    let home = environment["HOME"] ?? NSHomeDirectory()
    var candidates = ["\(home)/.local/bin/\(name)", "\(home)/.\(name)/bin/\(name)"]
    if provider == .claude { candidates.append("\(home)/.claude/local/claude") }
    candidates += ["/opt/homebrew/bin/\(name)", "/usr/local/bin/\(name)"]
    candidates += (environment["PATH"] ?? "").split(separator: ":").filter { $0.hasPrefix("/") }.map { "\($0)/\(name)" }
    return candidates.first(where: { manager.isExecutableFile(atPath: $0) }).map { URL(fileURLWithPath: $0) }
  }

  // An allowlist, not a copy of the app's environment: no provider key,
  // base URL or nested-agent variable reaches the CLI.
  static let passed: Set<String> = ["HOME", "USER", "LOGNAME", "TMPDIR", "SHELL", "LANG", "__CF_USER_TEXT_ENCODING"]

  static func environment(_ base: [String: String], executable: URL, extra: [String: String] = [:]) -> [String: String] {
    var environment = base.filter { passed.contains($0.key) }
    environment["PATH"] = ([executable.deletingLastPathComponent().path] + ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]).joined(separator: ":")
    environment["TERM"] = "dumb"
    environment["NO_COLOR"] = "1"
    for (name, value) in extra { environment[name] = value }
    return environment
  }

  // Each CLI runs in a private folder of its own, so no project file, rule or
  // configuration from the researcher's checkouts applies to it.
  static func workingDirectory(_ provider: AgentProviderKind, root: URL) throws -> URL {
    let directory = root.appendingPathComponent(name(provider), isDirectory: true)
    let manager = FileManager.default
    try manager.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
    try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
    return directory
  }
}
