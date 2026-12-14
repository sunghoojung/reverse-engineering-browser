import Foundation

// Sign-in status and model lists, read from the subscription CLI itself
// without reading its token files or Keychain items. Foundation only, so it
// compiles into tools/check-agent-core.swift.

enum AgentCLIStatus {
  // `claude auth status` reports the login without revealing a token. Only the
  // method and plan leave this function; the account's email stays here.
  static func claude(_ executable: URL, environment: [String: String], directory: URL) async -> [String: Any] {
    let env = AgentCLILocator.environment(environment, executable: executable)
    guard let result = await AgentChildProcess.run(executable, ["auth", "status"], environment: env, directory: directory, timeout: 20),
      let document = (try? JSONSerialization.jsonObject(with: result.output)) as? [String: Any]
    else { return ["signedIn": false, "reason": "The Claude CLI did not report its sign-in status."] }
    let method = document["authMethod"] as? String ?? ""
    let signedIn = document["loggedIn"] as? Bool == true && method == "claude.ai"
    var status: [String: Any] = ["signedIn": signedIn, "method": method]
    if let plan = document["subscriptionType"] as? String { status["plan"] = plan }
    if !signedIn {
      status["reason"] = document["loggedIn"] as? Bool == true
        ? "The Claude CLI is signed in with \(method.isEmpty ? "another method" : method), not a claude.ai subscription."
        : "The Claude CLI is not signed in."
    }
    return status
  }

  // The models the CLI offers this account, from its initialize response. No
  // turn is sent, so this uses no subscription quota.
  static func claudeModels(_ executable: URL, environment: [String: String], directory: URL) async -> [String] {
    let env = AgentCLILocator.environment(environment, executable: executable)
    let request = Data(#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}"#.utf8 + [0x0A])
    let arguments = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--strict-mcp-config",
      "--tools", "", "--setting-sources", "", "--disable-slash-commands", "--no-session-persistence"]
    guard let result = await AgentChildProcess.run(executable, arguments, environment: env, directory: directory, timeout: 20,
      input: request, until: { $0.range(of: Data(#""request_id":"models""#.utf8)) != nil })
    else { return [] }
    for line in result.output.split(separator: 0x0A) {
      guard let object = (try? JSONSerialization.jsonObject(with: Data(line))) as? [String: Any],
        let response = (object["response"] as? [String: Any])?["response"] as? [String: Any],
        let models = response["models"] as? [[String: Any]]
      else { continue }
      return models.compactMap { $0["value"] as? String }
    }
    return []
  }

  // `grok models` names the login and lists the plan's models.
  static func grok(_ executable: URL, environment: [String: String], directory: URL) async -> [String: Any] {
    let env = AgentCLILocator.environment(environment, executable: executable, extra: AgentGrokDriver.isolation)
    guard let result = await AgentChildProcess.run(executable, ["models"], environment: env, directory: directory, timeout: 20)
    else { return ["signedIn": false, "reason": "The Grok CLI did not answer."] }
    let text = String(decoding: result.output, as: UTF8.self)
    let signedIn = result.status == 0 && text.range(of: "logged in", options: .caseInsensitive) != nil
    var models: [String] = []
    var defaultModel: String?
    for line in text.split(separator: "\n") {
      let trimmed = line.trimmingCharacters(in: .whitespaces)
      guard trimmed.hasPrefix("* ") || trimmed.hasPrefix("- ") else { continue }
      guard let id = trimmed.dropFirst(2).split(separator: " ").first.map(String.init),
        id.range(of: "^[A-Za-z0-9._:-]{1,64}$", options: .regularExpression) != nil
      else { continue }
      models.append(id)
      if trimmed.hasPrefix("* ") { defaultModel = id }
    }
    var status: [String: Any] = ["signedIn": signedIn, "models": models]
    if let defaultModel { status["defaultModel"] = defaultModel }
    if !signedIn { status["reason"] = "The Grok CLI is not signed in." }
    return status
  }
}
