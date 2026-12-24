import Foundation

// The in-app agent's session with its tool server. Foundation only, so it
// compiles into tools/check-agent-core.swift.

// The tool server's lifecycle and the calls the graph makes through it, on
// the main actor so nothing here blocks the window.
@MainActor
final class AgentSession {
  static let idleSeconds: TimeInterval = 300

  struct Configuration {
    let provider: AgentProviderKind
    var auth: AgentAuthMode = .key
    let model: String
    let apiExecutable: URL
    let apiBaseURL: URL
    // Native state: the page asks for a level, but only enable (behind native
    // consent for Auto-approve and Full access) and lower change this.
    var permission: AgentPermission
    let transcriptDirectory: URL
    // The app's environment, read only for the few names a Full access tool
    // server needs to start a live session (mcpEnvironment).
    var appEnvironment: [String: String] = [:]
    var loop: AgentLoop { provider.loop(auth) }
    var allowEffects: Bool { permission.listsActions }

    init(provider: AgentProviderKind, auth: AgentAuthMode = .key, model: String, apiExecutable: URL, apiBaseURL: URL,
      permission: AgentPermission, transcriptDirectory: URL,
      appEnvironment: [String: String] = [:])
    {
      self.provider = provider
      self.auth = auth
      self.model = model
      self.apiExecutable = apiExecutable
      self.apiBaseURL = apiBaseURL
      self.permission = permission
      self.transcriptDirectory = transcriptDirectory
      self.appEnvironment = appEnvironment
    }

    // The one tool server, for native and for a CLI alike: the same
    // `reb-api mcp --permission` level and gates.
    var mcpArguments: [String] {
      ["mcp", "--base-url", apiBaseURL.absoluteString, "--permission", permission.rawValue]
    }

    // A tool server below Full access needs nothing from the app. A Full
    // access one starts the session launcher, which needs a home folder and a
    // shell path; a researcher's REB_BRAVE_BINARY, REB_LIVE_SESSION_ROOT,
    // REB_LOCAL_ANALYST_STORE, REB_API_COLLECTION_STORE and REB_OPEN_COMMAND
    // choose the browser, where sessions, names and collections live and how
    // their viewer window opens, as they do for make live. Nothing else is
    // passed.
    var mcpEnvironment: [String: String] {
      var environment = ["LANG": "C", "LC_ALL": "C"]
      guard permission == .full else { return environment }
      environment["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
      for name in ["HOME", "USER", "LOGNAME", "TMPDIR", "REB_BRAVE_BINARY", "REB_LIVE_SESSION_ROOT",
        "REB_LOCAL_ANALYST_STORE", "REB_API_COLLECTION_STORE", "REB_OPEN_COMMAND"]
      {
        if let value = appEnvironment[name], !value.isEmpty { environment[name] = value }
      }
      if environment["HOME"] == nil { environment["HOME"] = NSHomeDirectory() }
      return environment
    }
  }

  enum Phase: String {
    case off, starting, ready, stopped
  }

  private let emit: ([String: Any]) -> Void
  private(set) var configuration: Configuration?
  private(set) var phase = Phase.off
  private var client: AgentMCPClient?
  // Names the current child. A stopped child's exit arrives later on the main
  // actor, often after its replacement started, and must not touch that one.
  private var clientToken: UUID?
  private(set) var tools: [AgentToolDefinition] = []
  // Everything the server listed, including what this level does not offer,
  // so a CLI can be told to hide the rest and a lowered level re-filters it.
  private var listed: [AgentToolDefinition] = []
  var listedToolNames: [String] { listed.map(\.name) }
  var cliRunning: () -> Bool = { false }
  private var transcript: AgentTranscript?
  private var panelVisible = false
  private var turnRunning = false
  private var callsInFlight = 0
  private var idleWork: DispatchWorkItem?
  // Counts disable calls, so an enable that awaited across one knows.
  private var disables = 0
  var busy: () -> Bool = { false }

  init(emit: @escaping ([String: Any]) -> Void) { self.emit = emit }

  var isOn: Bool { phase != .off }
  var childIsRunning: Bool { client != nil }
  var toolNames: [String] { tools.map(\.name) }

  func statusPayload() -> [String: Any] {
    [
      "type": "status", "phase": phase.rawValue, "running": turnRunning, "childRunning": childIsRunning,
      "provider": configuration?.provider.rawValue as Any, "model": configuration?.model as Any,
      "auth": configuration?.auth.rawValue as Any, "loop": configuration?.loop.rawValue as Any, "cliRunning": cliRunning(),
      "effects": configuration?.allowEffects ?? false,
      "permission": configuration?.permission.rawValue as Any,
      "permissionLabel": configuration?.permission.label as Any,
      "tools": tools.map { ["name": $0.name, "readOnly": $0.readOnly, "needsApproval": needsApproval($0)] },
    ]
  }

  // Whether this level pauses the tool for Allow once. The page uses it to
  // pause the graph; callTool enforces it either way.
  func needsApproval(_ tool: AgentToolDefinition) -> Bool {
    guard let configuration else { return true }
    return AgentToolGate.decide(tool.name, readOnly: tool.readOnly, level: configuration.permission) == .ask
  }

  // What the graph needs to build one LangChain tool per MCP tool.
  func toolDefinitions() -> [[String: Any]] {
    tools.map {
      ["name": $0.name, "description": $0.description, "schema": $0.schema, "readOnly": $0.readOnly,
        "needsApproval": needsApproval($0)]
    }
  }

  private func applyLevel() {
    guard let configuration else { tools = []; return }
    tools = listed.filter {
      AgentToolGate.lists($0.name, readOnly: $0.readOnly, level: configuration.permission)
    }
  }

  // Lowering never asks: it only takes away. The tool server restarts at the
  // lower level on its next call, so content stops at once below Full access.
  func lower(to level: AgentPermission) throws {
    guard var current = configuration, phase != .off else { throw AgentFailure(message: "The agent is off.") }
    guard level < current.permission else {
      throw AgentFailure(message: "Raising the permission goes back through consent. Turn the agent off and on again.")
    }
    current.permission = level
    configuration = current
    applyLevel()
    stopChild()
    if phase == .stopped { phase = .ready }
    publishStatus()
  }

  func publishStatus() { emit(statusPayload()) }

  // Enabling never touches a provider. It starts only the local tool server, so
  // a researcher sees the tool surface before any question is sent.
  func enable(_ configuration: Configuration, sessionKey: String) async throws {
    guard phase == .off else { throw AgentFailure(message: "The agent is already on.") }
    self.configuration = configuration
    phase = .starting
    let attempt = disables
    publishStatus()
    do {
      transcript = try AgentTranscript(directory: configuration.transcriptDirectory, sessionKey: sessionKey)
      try await startChild()
      // Turned off while the tool server started: it stays off.
      guard disables == attempt else { throw AgentFailure(message: "The agent was turned off.") }
      // A CLI starts its own `reb-api mcp`; this one only listed the surface.
      if configuration.loop == .cli { stopChild() }
      phase = .ready
      publishStatus()
      armIdleTimer()
    } catch {
      // A disable since then already cleaned up, and may have been followed
      // by another enable whose state this must not touch.
      if disables == attempt {
        stopChild()
        self.configuration = nil
        transcript = nil
        phase = .off
        publishStatus()
      }
      throw error
    }
  }

  private func startChild() async throws {
    guard client == nil, let configuration else { return }
    let token = UUID()
    let mcp = AgentMCPClient(
      executable: configuration.apiExecutable, arguments: configuration.mcpArguments,
      environment: configuration.mcpEnvironment
    ) { [weak self] status, message in
      Task { @MainActor in self?.childDidExit(status, message: message, token: token) }
    }
    client = mcp
    clientToken = token
    do {
      try mcp.start()
    } catch {
      client = nil
      clientToken = nil
      throw AgentFailure(message: "The local tool server (OriginTraceAPI) could not start. Install Origin Trace again if it is missing.")
    }
    // Turning off (or data sharing taken away), a lowered level or the child's
    // own exit can end this child while it starts; an ended one never becomes
    // the session's tool server again. The error says which.
    func ended() -> AgentFailure {
      AgentFailure(message: phase == .off ? "The agent was turned off." : "The local tool server stopped while it started.")
    }
    _ = try await mcp.request("initialize", params: [
      "protocolVersion": "2025-06-18", "capabilities": [:] as [String: Any],
      "clientInfo": ["name": "origin-trace-agent", "version": "1"],
    ])
    guard client === mcp else { throw ended() }
    try mcp.notify("notifications/initialized")
    let response = try await mcp.request("tools/list", params: [:])
    guard client === mcp else { throw ended() }
    // Kept whole, so a lowered level re-filters it without asking again.
    listed = (response["tools"] as? [[String: Any]] ?? []).compactMap { tool -> AgentToolDefinition? in
      guard let name = tool["name"] as? String else { return nil }
      let annotations = tool["annotations"] as? [String: Any]
      return AgentToolDefinition(
        name: name, description: tool["description"] as? String ?? "",
        schema: tool["inputSchema"] as? [String: Any] ?? ["type": "object"],
        readOnly: annotations?["readOnlyHint"] as? Bool ?? false)
    }
    applyLevel()
  }

  private func stopChild() {
    idleWork?.cancel()
    idleWork = nil
    client?.terminate()
    client = nil
    clientToken = nil
  }

  private func childDidExit(_ status: Int32, message: String, token: UUID) {
    guard client != nil, token == clientToken, phase != .off else { return }
    client = nil
    clientToken = nil
    let retired = status == 3 ? "The capture this connection was bound to has ended or changed. " : ""
    let reason = "\(retired)The local tool server stopped\(message.isEmpty ? "." : ": \(message)")"
    phase = .stopped
    publishStatus()
    emit(["type": "toolServer", "state": "stopped", "reason": reason])
  }

  // One timer only while the dock is open and nothing runs; a closed dock
  // stops an idle tool server at once.
  private func armIdleTimer() {
    idleWork?.cancel()
    idleWork = nil
    guard phase != .off, client != nil, !turnRunning, callsInFlight == 0, !busy() else { return }
    guard panelVisible else { stopChild(); publishStatus(); return }
    let work = DispatchWorkItem { [weak self] in
      Task { @MainActor in
        guard let self, !self.turnRunning, self.callsInFlight == 0, !self.busy() else { return }
        self.stopChild()
        self.publishStatus()
      }
    }
    idleWork = work
    DispatchQueue.main.asyncAfter(deadline: .now() + Self.idleSeconds, execute: work)
  }

  func setPanelVisible(_ visible: Bool) {
    panelVisible = visible
    armIdleTimer()
  }

  func setTurnRunning(_ running: Bool) {
    turnRunning = running
    if running { idleWork?.cancel(); idleWork = nil } else { armIdleTimer() }
    publishStatus()
  }

  func disable() {
    guard phase != .off else { return }
    disables += 1
    stopChild()
    configuration = nil
    tools = []
    listed = []
    transcript = nil
    turnRunning = false
    phase = .off
    publishStatus()
  }

  // Runs one tool for the graph, decided by the native level. At Ask for
  // actions an action needs the panel's Allow once for this call; the graph
  // pauses for it, and this check refuses a call without it.
  func callTool(name: String, arguments: [String: Any], approved: Bool) async throws -> [String: Any] {
    guard phase != .off, let configuration else { throw AgentFailure(message: "The agent is off.") }
    guard let definition = tools.first(where: { $0.name == name }) else {
      return ["text": "This tool is not available at \(configuration.permission.label). No request was sent.", "isError": true]
    }
    switch AgentToolGate.decide(name, readOnly: definition.readOnly, level: configuration.permission) {
    case .refuse(let reason): return ["text": reason, "isError": true]
    case .ask where !approved: return ["text": "This action needs Allow once. It did not run.", "isError": true]
    default: break
    }
    if client == nil {
      try await startChild()
      if phase == .stopped { phase = .ready }
      publishStatus()
    }
    guard let client else { throw AgentFailure(message: "The local tool server is not running.") }
    callsInFlight += 1
    idleWork?.cancel()
    defer {
      callsInFlight -= 1
      armIdleTimer()
    }
    do {
      let result = try await client.request("tools/call", params: ["name": name, "arguments": arguments])
      let blocks = result["content"] as? [[String: Any]] ?? []
      var text = blocks.compactMap { $0["text"] as? String }.joined(separator: "\n")
      // This loop hands the model text only. A screenshot's image block is
      // named so the model knows it was not shown, and the image itself is
      // neither sent nor written to the transcript.
      if blocks.contains(where: { $0["type"] as? String == "image" }) {
        text += "\n\(agentImageNotShown)"
      }
      return ["text": text, "isError": result["isError"] as? Bool ?? false]
    } catch {
      return ["text": agentRedactedError(error.localizedDescription), "isError": true]
    }
  }

  // Rows the panel shows, written as it shows them, whatever their size.
  // Tools that read values out of a paused page. Their results are allowed
  // to reach the model at Full access, but they are not written to this
  // file: SAFETY.md says a paused value is ephemeral, and a transcript
  // outlives the pause by design. The row itself is kept, so the turn still
  // shows which command ran and what it answered about.
  private static let pausedValueTools: Set<String> = [
    "get_native_debugger", "native_debugger_action",
  ]

  func appendTranscript(_ row: [String: Any]) throws {
    var row = row
    if let name = row["name"] as? String, Self.pausedValueTools.contains(name),
       row["result"] != nil {
      row["result"] = "(paused page values are not written to the transcript)"
    }
    guard JSONSerialization.isValidJSONObject(row) else { throw AgentFailure(message: "This transcript row is malformed.") }
    do {
      try transcript?.append(row)
    } catch {
      throw AgentFailure(message: "This row could not be written to the local transcript: \(error.localizedDescription)")
    }
  }

  func loadTranscript(before: Int?) -> [String: Any] {
    guard let transcript else { return ["rows": [], "before": NSNull(), "unreadable": 0] }
    let page = transcript.page(before: before)
    return ["rows": page.rows, "before": page.before as Any? ?? NSNull(), "unreadable": page.unreadable]
  }

  func clearTranscript() { transcript?.clear() }
}
