import Foundation

// Subscription loops for Claude and Grok. With these, the researcher's own
// installed and signed-in CLI runs the agent loop, and Origin Trace drives it:
// `claude -p` over stream-json (AgentClaudeDriver.swift), and `grok agent
// stdio` over ACP JSON-RPC (AgentGrokDriver.swift). This file holds the turn
// handling both share. The panel stays a renderer of the same rows the
// LangGraph graph emits.
//
// Boundaries these files own, with AgentChildProcess.swift,
// AgentCLILocator.swift and AgentCLIStatus.swift:
// - Credentials stay with the CLI. Origin Trace never reads the CLI's token
//   files or Keychain items; it only runs `claude auth status` and
//   `grok models` to say whether the CLI is signed in. The child environment is
//   an allowlist, so an ANTHROPIC_API_KEY or XAI_API_KEY in the app's
//   environment cannot switch the CLI from the subscription to a key.
// - The only tools are reb-api tools. Each CLI starts with built-in tools,
//   user settings, hooks, memory and the researcher's own MCP servers removed,
//   and with one `reb-api mcp` server using the same gates as the graph's.
//   Every tool call still asks here first, and AgentToolGate decides it by
//   the native permission level: what the level runs, runs; at Ask for
//   actions an action waits for Allow once or Deny in the panel; anything
//   else is refused.
//   A built-in tool or a foreign server that appears anyway ends the CLI.
// - The child's lifetime. Each CLI runs in its own process group, only while
//   the agent is on and a conversation is open. Stop, switching off, a
//   navigation, an idle conversation and app exit kill the whole group.
// Foundation only, so it compiles into tools/check-agent-core.swift.

// MARK: - Shared turn handling

// One running turn as the panel sees it.
@MainActor
final class AgentCLITurn {
  let id: String
  var textRow: (id: String, text: String)?
  var rowCounter = 0
  var rounds = 0
  var malformed = 0
  var inputTokens = 0
  var outputTokens = 0
  var tools: [String: (name: String, arguments: String, readOnly: Bool, running: Bool)] = [:]
  var approvals: [String: (name: String, arguments: String, respond: (Bool) -> Void)] = [:]
  var denied = 0
  init(id: String) { self.id = id }
}

@MainActor
class AgentCLIDriver {
  // Matches the graph's TOOL_ROUND_LIMIT.
  nonisolated static let toolRoundLimit = 128
  nonisolated static let malformedLimit = 16
  // The panel's transcript keeps rows under 512 KiB; a reb-api result is at
  // most the 128 KiB inline limit, so this cut is a guard, never routine.
  nonisolated static let resultLimit = 256 * 1024
  // A conversation the CLI holds is ended after this long without a turn.
  nonisolated static let idleSeconds: TimeInterval = 15 * 60

  let provider: AgentProviderKind
  let executable: URL
  let workingDirectory: URL
  private(set) var configuration: AgentSession.Configuration
  private(set) var tools: [AgentToolDefinition]
  // The next question carries a lowered level to a CLI that keeps running.
  private var permissionNote: String?
  let listedToolNames: [String]
  let baseEnvironment: [String: String]
  let emit: ([String: Any]) -> Void
  var onStateChange: () -> Void = {}
  var process: AgentChildProcess?
  var turn: AgentCLITurn?
  // Lines and exits from an earlier child carry its generation and are dropped.
  private var generation = 0
  // Set by shutdown: this driver never starts a CLI again. A turn that was
  // still launching (Grok checks its setup first) must not start one after
  // the agent was turned off, which nothing would then stop.
  private var retired = false
  private var idleWork: DispatchWorkItem?

  var cliName: String { provider == .grok ? "Grok CLI" : "Claude CLI" }
  var isRunning: Bool { process != nil }
  var turnRunning: Bool { turn != nil }

  required init(
    provider: AgentProviderKind, executable: URL, workingDirectory: URL, configuration: AgentSession.Configuration,
    tools: [AgentToolDefinition], listedToolNames: [String], environment: [String: String],
    emit: @escaping ([String: Any]) -> Void
  ) {
    self.provider = provider
    self.executable = executable
    self.workingDirectory = workingDirectory
    self.configuration = configuration
    self.tools = tools
    self.listedToolNames = listedToolNames
    self.baseEnvironment = environment
    self.emit = emit
  }

  // MARK: Subclass hooks

  func launchArguments() throws -> [String] { [] }
  func launchEnvironment() -> [String: String] { AgentCLILocator.environment(baseEnvironment, executable: executable) }
  func prepareLaunch() async throws {}
  func didLaunch() async throws {}
  func deliver(_ text: String) throws {}
  func handle(_ line: [String: Any]) {}
  // The child is gone or going: fail whatever waits on it.
  func cliStopped() {}
  // The CLI's tool name for a reb-api tool, or nil for anything else.
  func rebToolName(_ cliName: String) -> String? { nil }

  // MARK: Lifecycle

  func send(turnId: String, text: String) async throws {
    guard !retired else { throw AgentFailure(message: "The agent is off.") }
    guard turn == nil else { throw AgentFailure(message: "The agent is still answering. Stop it first.") }
    let current = AgentCLITurn(id: turnId)
    turn = current
    idleWork?.cancel()
    do {
      if process == nil {
        permissionNote = nil
        try await launch()
        guard turn === current else { return }
      }
      if let note = permissionNote {
        permissionNote = nil
        try deliver("\(note)\n\n\(text)")
      } else {
        try deliver(text)
      }
    } catch {
      guard turn === current else { return }
      abort(agentRedactedError(error.localizedDescription))
    }
  }

  private func launch() async throws {
    try await prepareLaunch()
    guard !retired else { throw AgentFailure(message: "The agent is off.") }
    let arguments = try launchArguments()
    generation += 1
    let current = generation
    let child = try AgentChildProcess(
      executable: executable, arguments: arguments, environment: launchEnvironment(), directory: workingDirectory,
      onLine: { [weak self] line in
        DispatchQueue.main.async { MainActor.assumeIsolated { self?.receive(line, generation: current) } }
      },
      onExit: { [weak self] status, errors in
        DispatchQueue.main.async {
          MainActor.assumeIsolated { self?.childExited(status, errors: errors, generation: current) }
        }
      })
    process = child
    if current > 1 {
      notice("A new \(cliName) conversation started. Earlier turns in this view are not part of it.")
    }
    onStateChange()
    do {
      try await didLaunch()
    } catch {
      terminate()
      throw error
    }
  }

  func write(_ object: [String: Any]) throws {
    guard let process else { throw AgentFailure(message: "The \(cliName) is not running.") }
    var line = try JSONSerialization.data(withJSONObject: object)
    line.append(0x0A)
    process.write(line)
  }

  private func receive(_ line: Data, generation: Int) {
    guard generation == self.generation, process != nil else { return }
    guard let object = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any] else {
      guard let turn else { return }
      turn.malformed += 1
      if turn.malformed == 1 { error("The \(cliName) sent output Origin Trace could not read. It was skipped.") }
      if turn.malformed > Self.malformedLimit { abort("The \(cliName) kept sending output Origin Trace could not read, so it was stopped.") }
      return
    }
    handle(object)
  }

  private func childExited(_ status: Int32, errors: String, generation: Int) {
    guard generation == self.generation, process != nil else { return }
    process = nil
    idleWork?.cancel()
    cliStopped()
    let detail = agentRedactedError(errors.trimmingCharacters(in: .whitespacesAndNewlines).suffix(600).description)
    let reason = "The \(cliName) stopped (status \(status))\(detail.isEmpty ? "." : ": \(detail)")"
    if turn != nil { endTurn(error: reason) } else { notice("\(reason) The next question starts it again.") }
    onStateChange()
  }

  // Ends the CLI and anything it started. Its conversation ends with it.
  func terminate(force: Bool = false) {
    idleWork?.cancel()
    guard let process else { return }
    self.process = nil
    cliStopped()
    process.terminate(force: force)
    onStateChange()
  }

  // Stop in the panel: the turn ends now and so does the CLI process group.
  func cancel() {
    guard turn != nil else { terminate(); return }
    terminate()
    endTurn(stopped: true, notice: "Stopped. The \(cliName) was ended; the next question starts a new conversation.")
  }

  // Switching off, navigation or exit: no rows, the view is going away.
  func shutdown() {
    retired = true
    turn = nil
    terminate(force: true)
  }

  func abort(_ message: String) {
    terminate()
    endTurn(error: message)
  }

  // A lowered level applies to the very next call: waiting decisions it no
  // longer allows are denied, and below Full access a running CLI is ended,
  // because its own tool server was started at Full access and returns
  // content. The next question starts it again at the lower level.
  func lower(to level: AgentPermission) {
    guard level < configuration.permission else { return }
    let wasFull = configuration.permission == .full
    configuration.permission = level
    tools = tools.filter { AgentToolGate.lists($0.name, readOnly: $0.readOnly, level: level) }
    if let turn {
      for (callId, approval) in turn.approvals {
        let readOnly = tools.first { $0.name == approval.name }?.readOnly ?? false
        if case .refuse = AgentToolGate.decide(approval.name, readOnly: readOnly, level: level) {
          _ = decide(callId: callId, allow: false)
        }
      }
    }
    if wasFull && process != nil {
      if turn != nil {
        cancel()
      } else {
        terminate()
      }
      notice("The \(cliName) was ended so its tool server restarts at \(level.label). The next question starts a new conversation.")
    } else if process != nil {
      permissionNote = agentPermissionChangeNote(level)
    }
  }

  private func armIdle() {
    idleWork?.cancel()
    guard process != nil, turn == nil else { return }
    let work = DispatchWorkItem { [weak self] in
      MainActor.assumeIsolated {
        guard let self, self.turn == nil, self.process != nil else { return }
        self.terminate()
        self.notice("The \(self.cliName) was ended after \(Int(Self.idleSeconds / 60)) idle minutes. The next question starts a new conversation.")
      }
    }
    idleWork = work
    DispatchQueue.main.asyncAfter(deadline: .now() + Self.idleSeconds, execute: work)
  }

  // MARK: Rows, in the shapes the graph emits

  func row(_ event: [String: Any]) {
    var event = event
    event["cli"] = true
    if event["turnId"] == nil, let turn { event["turnId"] = turn.id }
    emit(event)
  }

  func text(_ delta: String) {
    guard let turn, !delta.isEmpty else { return }
    if turn.textRow == nil {
      turn.rowCounter += 1
      turn.textRow = ("assistant-\(turn.id)-\(turn.rowCounter)", "")
    }
    turn.textRow!.text += delta
    row(["type": "text", "rowId": turn.textRow!.id, "delta": delta])
  }

  func finishText() {
    guard let turn, let current = turn.textRow else { return }
    turn.textRow = nil
    row(["type": "assistantDone", "rowId": current.id, "text": current.text])
  }

  func notice(_ text: String) { row(["type": "notice", "text": text]) }
  func error(_ message: String) { row(["type": "error", "message": agentRedactedError(message)]) }

  nonisolated static func argumentText(_ value: Any?) -> String {
    guard let value, JSONSerialization.isValidJSONObject(value),
      let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
    else { return "{}" }
    return String(decoding: data, as: UTF8.self)
  }

  func toolStarted(_ callId: String, name: String, arguments: String, readOnly: Bool) {
    guard let turn else { return }
    finishText()
    turn.tools[callId] = (name, arguments, readOnly, true)
    row(["type": "tool", "id": "tool-\(callId)", "name": name, "arguments": arguments, "state": "running", "readOnly": readOnly])
  }

  func toolFinished(_ callId: String, text: String, isError: Bool) {
    guard let turn, let tool = turn.tools[callId], tool.running else { return }
    turn.tools[callId]?.running = false
    var result = text
    if result.utf8.count > Self.resultLimit {
      result = String(decoding: Data(result.utf8.prefix(Self.resultLimit)), as: UTF8.self) + "\n[cut at 256 KiB]"
    }
    result = agentRedactedKeys(result)
    row(["type": "tool", "id": "tool-\(callId)", "name": tool.name, "arguments": tool.arguments, "state": isError ? "error" : "done",
      "result": result, "isError": isError, "resultBytes": result.utf8.count, "readOnly": tool.readOnly])
  }

  private func toolClosed(_ callId: String, name: String, arguments: String, state: String, text: String) {
    turn?.tools[callId] = (name, arguments, false, false)
    row(["type": "tool", "id": "tool-\(callId)", "name": name, "arguments": arguments, "state": state, "result": text,
      "isError": true, "resultBytes": text.utf8.count])
  }

  // Every tool call the CLI wants to make comes here before it runs.
  func permission(callId: String, cliName raw: String, input: Any?, respond: @escaping (Bool, String?) -> Void) {
    guard let turn else { respond(false, "No turn is running."); return }
    guard let name = rebToolName(raw) else {
      respond(false, "Origin Trace allows only reb-api tools.")
      abort("The \(cliName) asked to run \(raw.prefix(80)), which is not a reb-api tool, so it was stopped.")
      return
    }
    let arguments = Self.argumentText(input)
    turn.rounds += 1
    if turn.rounds > Self.toolRoundLimit {
      respond(false, "Stopped after \(Self.toolRoundLimit) tool calls.")
      terminate()
      endTurn(notice: "Stopped after \(Self.toolRoundLimit) rounds of tool calls.")
      return
    }
    let decision = tools.first(where: { $0.name == name }).map {
      AgentToolGate.decide(name, readOnly: $0.readOnly, level: configuration.permission)
    } ?? .refuse("This tool is not available at \(configuration.permission.label). No request was sent.")
    if case .refuse(let text) = decision {
      respond(false, text)
      finishText()
      toolClosed(callId, name: name, arguments: arguments, state: "refused", text: text)
      return
    }
    if decision == .run {
      let readOnly = tools.first { $0.name == name }?.readOnly ?? false
      respond(true, nil)
      toolStarted(callId, name: name, arguments: arguments, readOnly: readOnly)
      return
    }
    finishText()
    turn.approvals[callId] = (name, arguments, { allow in respond(allow, allow ? nil : "The researcher denied this call. It did not run.") })
    row(["type": "approval", "callId": callId, "name": name, "arguments": arguments])
  }

  // Allow once or Deny from the panel, for one waiting call only.
  func decide(callId: String, allow: Bool) -> Bool {
    guard let turn, let approval = turn.approvals.removeValue(forKey: callId) else { return false }
    approval.respond(allow)
    if !allow { turn.denied += 1 }
    if allow {
      toolStarted(callId, name: approval.name, arguments: approval.arguments, readOnly: false)
    } else {
      toolClosed(callId, name: approval.name, arguments: approval.arguments, state: "denied",
        text: "The researcher denied this call. It did not run.")
    }
    return true
  }

  func endTurn(stopped: Bool = false, error message: String? = nil, notice text: String? = nil) {
    guard let current = turn else { return }
    finishText()
    for (callId, tool) in current.tools where tool.running {
      row(["type": "tool", "id": "tool-\(callId)", "name": tool.name, "arguments": tool.arguments, "state": "error",
        "result": "Stopped before this call finished.", "isError": true, "resultBytes": 33])
    }
    for (callId, approval) in current.approvals {
      row(["type": "tool", "id": "tool-\(callId)", "name": approval.name, "arguments": approval.arguments, "state": "denied",
        "result": "Stopped before a decision.", "isError": true, "resultBytes": 26])
    }
    if let text { notice(text) }
    if let message { error(message) }
    row(["type": "turnEnd", "stopped": stopped, "inputTokens": current.inputTokens, "outputTokens": current.outputTokens])
    turn = nil
    armIdle()
  }
}
