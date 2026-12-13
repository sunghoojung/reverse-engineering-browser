import Cocoa
import Foundation
import WebKit

// Data sharing through the real NativeAgentBridge, from check-agent-core: the
// operations the dock posts to webkit.messageHandlers.rebAgent, after the
// document checks, against the loopback provider stand-in, the stand-in CLIs
// and the real `reb-api mcp`. Off, nothing that could reach a model provider
// runs. Taken away mid-stream, the stream, the tool call, the CLI and its
// helpers, a model list in flight and a Grok launch in progress all end, and
// nothing reaches the provider afterwards, a synthetic tool result included.
@MainActor
enum AgentSharingChecks {
  static func run(api: URL, endpoint: URL, root: URL, standIn: StandIn) async {
    let me = URL(fileURLWithPath: CommandLine.arguments[0]).standardizedFileURL.path
    let base = root.appendingPathComponent("sharing", isDirectory: true)
    let cliRoot = base.appendingPathComponent("agent-cli", isDirectory: true)
    // Read once by the bridge when it is made. The stand-in provider and the
    // stand-in ChatGPT issuer keep it away from the Keychain.
    for (name, value) in [
      "REB_AGENT_PROVIDER_BASE_URL": standIn.url.absoluteString,
      "REB_AGENT_OPENAI_DISCOVERY_URL": "http://127.0.0.1:9/.well-known/openid-configuration",
      "REB_AGENT_TRANSCRIPT_DIR": base.appendingPathComponent("transcripts").path,
      "REB_AGENT_PREFERENCES": base.appendingPathComponent("agent-preferences.json").path,
      "REB_AGENT_CLI_DIR": cliRoot.path,
      "REB_AGENT_CLAUDE_CLI": me,
      "REB_AGENT_GROK_CLI": me,
    ] { setenv(name, value, 1) }

    _ = NSApplication.shared
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: true)
    let webView = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
    let bridge = NativeAgentBridge(webView: webView, window: window, apiExecutable: api)
    var sharing = false
    bridge.sharingAllowed = { sharing }
    bridge.sharingSaved = { sharing }
    bridge.prepareForLoad(URL(string: endpoint.absoluteString + "/")!)
    let claudeDirectory = try! AgentCLILocator.workingDirectory(.claude, root: cliRoot)
    let grokDirectory = try! AgentCLILocator.workingDirectory(.grok, root: cliRoot)

    func call(_ op: String, _ body: [String: Any] = [:]) async -> (value: [String: Any]?, error: String?) {
      do { return ((try await bridge.perform(op, body)) as? [String: Any] ?? [:], nil) }
      catch { return (nil, error.localizedDescription) }
    }
    func refused(_ op: String, _ body: [String: Any]) async -> Bool {
      (await call(op, body)).error?.hasPrefix("Data sharing is off") == true
    }
    func engine() async -> [String: Any] { (await call("status")).value?["engine"] as? [String: Any] ?? [:] }
    func turnOff() {
      sharing = false
      bridge.sharingChanged()
    }
    func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }
    func recorded(_ directory: URL) -> [String] {
      ((try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []).filter { $0.hasPrefix("stand-in-") && $0.hasSuffix(".json") }
    }
    func wait(_ what: String, timeout: Double = 5, _ done: () async -> Bool) async {
      let deadline = Date().addingTimeInterval(timeout)
      while await !done() {
        check(Date() < deadline, "timed out waiting for \(what)")
        try? await Task.sleep(nanoseconds: 10_000_000)
      }
    }
    func fetch(_ id: String, _ text: String) -> [String: Any] {
      ["id": id, "url": "https://api.anthropic.com/v1/messages?beta=true", "method": "POST",
        "headers": ["content-type": "application/json", "anthropic-version": "2023-06-01"],
        "body": json(["model": "claude-opus-5-5", "max_tokens": 64, "messages": [["role": "user", "content": text]]])]
    }
    let keyAgent: [String: Any] = ["provider": "claude", "auth": "key", "permission": "read-only", "sessionKey": "7:1"]
    let holding = ["event: message_start\ndata: {\"type\":\"message_start\"}\n"]
    // Everything the dock can post that would contact a provider, a CLI or
    // the tool server on the agent's behalf.
    let contacting: [(String, [String: Any])] = [
      ("enable", keyAgent),
      ("enable", ["provider": "grok", "auth": "subscription", "permission": "read-only", "sessionKey": "7:1"]),
      ("models", ["provider": "claude", "auth": "key"]),
      ("models", ["provider": "claude", "auth": "subscription"]),
      ("models", ["provider": "grok", "auth": "subscription"]),
      ("subscriptionStatus", ["provider": "claude"]),
      ("subscriptionStatus", ["provider": "grok"]),
      ("subscriptionSignIn", ["provider": "chatgpt"]),
      ("providerFetch", fetch("off-1", "What loaded?")),
      ("toolCall", ["name": "get_session_summary", "arguments": [:] as [String: Any], "approved": false]),
      ("cliSend", ["turnId": "off-1", "text": "What loaded? SCENARIO:read"]),
    ]

    // Off from the start: each is refused by the gate, the status says why,
    // and neither the provider nor any CLI is reached.
    let sentAtStart = standIn.requests.count
    for (op, body) in contacting {
      let answer = await call(op, body)
      check(answer.error?.hasPrefix("Data sharing is off") == true, "sharing off refuses \(op) \(body["provider"] ?? ""): \(answer)")
    }
    let offStatus = (await call("status")).value ?? [:]
    check(offStatus["available"] as? Bool == false && offStatus["reason"] as? String == "sharing-off", "status says sharing is off: \(offStatus)")
    check((await engine())["phase"] as? String == "off", "the agent stays off")
    check((await call("subscriptionStatus", ["provider": "chatgpt"])).error == nil, "the local ChatGPT sign-in state still answers")
    check(standIn.requests.count == sentAtStart, "sharing off sends nothing to the provider")
    check(recorded(claudeDirectory).isEmpty && recorded(grokDirectory).isEmpty,
      "sharing off runs no CLI: \(recorded(claudeDirectory)) \(recorded(grokDirectory))")

    // On, a key stream in flight and a tool call in flight when sharing is
    // taken away: the provider sees the stream closed, the agent is off at
    // once, the tool call ends, and the page's next request, which would
    // carry the synthetic tool result, is refused.
    sharing = true
    let enabled = await call("enable", keyAgent)
    let enabledPhase = (await engine())["phase"] as? String
    check(enabled.error == nil && enabledPhase == "ready", "sharing on lets the agent on: \(enabled)")
    let tools = (await call("status")).value?["tools"] as? [[String: Any]] ?? []
    check(tools.contains { $0["name"] as? String == "wait_for_events" }, "the read-only agent can wait for events")
    standIn.enqueue(lines: holding, hold: true)
    let head = await call("providerFetch", fetch("on-1", "What loaded?"))
    check(head.value?["status"] as? Int == 200, "a stream starts while sharing is on: \(head)")
    let closedBefore = standIn.holdsClosedByClient
    let toolCall = Task { await call("toolCall", ["name": "wait_for_events", "arguments": ["timeout_ms": 20000], "approved": false]) }
    try? await Task.sleep(nanoseconds: 500_000_000)
    let sentBeforeOff = standIn.requests.count
    let turnedOff = Date()
    turnOff()
    check((await engine())["phase"] as? String == "off", "taking sharing away turns the agent off at once")
    await wait("the provider stream to close") { standIn.holdsClosedByClient > closedBefore }
    let toolAnswer = await toolCall.value
    check(Date().timeIntervalSince(turnedOff) < 5, "the tool call in flight ends with the agent, not at its timeout")
    check(toolAnswer.error != nil || toolAnswer.value?["isError"] as? Bool == true, "the tool call in flight ends as an error: \(toolAnswer)")
    let synthetic = await call("providerFetch", fetch("on-2", "Stopped before this call ran."))
    check(synthetic.error?.hasPrefix("Data sharing is off") == true, "the next model request, with the synthetic tool result, is refused: \(synthetic)")
    for (op, body) in contacting { check(await refused(op, body), "after sharing is taken away, \(op) is refused") }
    try? await Task.sleep(nanoseconds: 300_000_000)
    check(standIn.requests.count == sentBeforeOff, "nothing reaches the provider after sharing is taken away")

    // A model list that asks the Claude CLI, in flight: the command is killed
    // and the list is refused, without waiting for the CLI.
    sharing = true
    let slowClaude = claudeDirectory.appendingPathComponent("stand-in-slow")
    FileManager.default.createFile(atPath: slowClaude.path, contents: Data())
    let listing = Task { await call("models", ["provider": "claude", "auth": "subscription"]) }
    await wait("the Claude model list to start") { exists(claudeDirectory.appendingPathComponent("stand-in-claude-models.json")) }
    let listFlipped = Date()
    turnOff()
    let listed = await listing.value
    check(listed.error?.hasPrefix("Data sharing is off") == true, "a model list in flight is refused: \(listed)")
    check(Date().timeIntervalSince(listFlipped) < 2.5, "a model list in flight ends at once, not when the CLI answers")
    try? FileManager.default.removeItem(at: slowClaude)

    // A Claude CLI turn: the CLI and the helpers it started end, outside its
    // group too, and the next question is refused.
    sharing = true
    check((await call("enable", ["provider": "claude", "auth": "subscription", "permission": "read-only", "sessionKey": "7:2"])).error == nil,
      "the Claude CLI agent turns on")
    let helpers = claudeDirectory.appendingPathComponent("stand-in-helpers")
    try? FileManager.default.removeItem(at: helpers)
    check((await call("cliSend", ["turnId": "cli-1", "text": "Long one SCENARIO:hold"])).error == nil, "a CLI turn starts")
    await wait("the CLI helpers") { exists(helpers) }
    let pids = ((try? String(contentsOf: helpers, encoding: .utf8)) ?? "").split(separator: " ").compactMap { pid_t($0) }
    let runningCLI = (await engine())["cliRunning"] as? Bool
    check(pids.count == 2 && runningCLI == true, "the CLI turn runs with two helpers")
    turnOff()
    let afterCLI = await engine()
    check(afterCLI["phase"] as? String == "off" && afterCLI["cliRunning"] as? Bool == false, "taking sharing away ends the CLI: \(afterCLI)")
    await wait("the CLI helpers to end") { !pids.contains { kill($0, 0) == 0 } }
    check(await refused("cliSend", ["turnId": "cli-2", "text": "Again SCENARIO:read"]), "the next CLI question is refused")

    // A Grok turn still checking its setup (grok inspect) when sharing is
    // taken away never starts the CLI session.
    sharing = true
    check((await call("enable", ["provider": "grok", "auth": "subscription", "permission": "read-only", "sessionKey": "7:3"])).error == nil,
      "the Grok CLI agent turns on")
    let slowGrok = grokDirectory.appendingPathComponent("stand-in-slow")
    FileManager.default.createFile(atPath: slowGrok.path, contents: Data())
    let launching = Task { await call("cliSend", ["turnId": "grok-1", "text": "What loaded? SCENARIO:read"]) }
    await wait("Grok's setup check") { exists(grokDirectory.appendingPathComponent("stand-in-inspect.json")) }
    turnOff()
    _ = await launching.value
    try? await Task.sleep(nanoseconds: 500_000_000)
    check(!exists(grokDirectory.appendingPathComponent("stand-in-grok.json")), "a Grok launch interrupted by sharing turned off never starts the CLI")
    let afterGrok = await engine()
    check(afterGrok["phase"] as? String == "off" && afterGrok["cliRunning"] as? Bool == false, "the Grok agent is off: \(afterGrok)")
    try? FileManager.default.removeItem(at: slowGrok)

    check(standIn.requests.count == sentBeforeOff, "the provider received nothing after the first time sharing was taken away")
    bridge.navigationWillStart()
    print("PASS agent native: data sharing gates every provider, CLI and tool path through the bridge, and taking it away ends streams, tool calls, CLIs, model lists and launches")
  }
}
