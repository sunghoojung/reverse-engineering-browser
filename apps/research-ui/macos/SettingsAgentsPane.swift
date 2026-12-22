import Cocoa

// Settings' Agents pane: data sharing for the in-app agent, and the command or
// configuration that connects a coding agent of the researcher's own
// (SettingsConnect.swift). Origin Trace never edits another app's settings.

final class SettingsAgentsPane: SettingsPane {
  private let sharingButton = SettingsPane.checkbox("Share captured data with the agent's model provider", id: "settings-data-sharing")
  private let sharingStatus = SettingsPane.label("", id: "settings-sharing-status", color: .labelColor)
  private let destinationValue = SettingsPane.value(id: "settings-agent-destination")
  private let levelValue = SettingsPane.value(id: "settings-agent-level")
  private var connectLevel: NSPopUpButton!
  private var connectClient: NSPopUpButton!
  private var copyButton: NSButton!
  private let connectNote = SettingsPane.label("", id: "settings-connect-level-note", color: .labelColor)
  private let connectHow = SettingsPane.label("", id: "settings-connect-instruction")
  private let connectText = SelectableText(wrappingLabelWithString: "")
  private var store: PreferencesStore { settings.store }

  init(settings: SettingsWindow) {
    super.init(key: "agents", title: "Agents", symbol: "sparkles", settings: settings)
    section("Agent and data sharing",
      "Governs the in-app agent and future app integrations: the ways Origin Trace itself sends captured data to a "
        + "model provider. Off by default. Off, the in-app agent cannot be turned on, and it sends no model request, "
        + "CLI turn, tool result, model list or sign-in check to a provider. On, each session still asks before the "
        + "agent turns on, and its permission level decides what it reads. Turning sharing on applies from the next "
        + "session; turning it off applies at once. No environment variable or start-panel option sets it.")
    sharingButton.target = self
    sharingButton.action = #selector(sharingToggled(_:))
    add(sharingButton, after: 2)
    add(indented(sharingStatus), after: 6)
    add(indented(Self.label(
      "Not this switch: coding agents you connect, below or through \(Self.unbroken("scripts/reb-api-mcp.sh")), follow their own "
        + "\(Self.unbroken("--permission")) or \(Self.unbroken("--allow-content")) flags, chosen for each connection, "
        + "and send what those flags allow to their own provider.",
      id: "settings-mcp-note")), after: 12)
    row("Destination", destinationValue)
    row("Permission level", levelValue)
    add(Self.label(
      "Chosen in the agent dock, which turns the agent on for one session at a time. Provider keys stay in the "
        + "macOS Keychain; Settings never holds one.", id: "settings-agent-choice"), after: 8)
    add(Self.label(
      "What is sent once the agent is on: your question, the excerpts you pin and the results of the tools it calls "
        + "go to the destination above. Below Full access, tool results are structural (identifiers, counts, URLs "
        + "and hosts); source, bytecode, disassembly and request bodies stay on this Mac unless you pin them. Full "
        + "access also sends captured content, including request and response bodies, cookie values and credential "
        + "headers, when the agent reads them.", id: "settings-agent-disclosure"), after: 8)
    separate()

    section("Connect a coding agent",
      "Lets your own coding agent read captures through Origin Trace's local tools. Copy the text into the agent; "
        + "Origin Trace never edits another app's settings.")
    connectLevel = popup(AgentPermission.allCases.map(\.label), id: "settings-connect-level", label: "Permission level",
      action: #selector(connectChanged(_:)))
    connectClient = popup(AgentClient.allCases.map(\.label), id: "settings-connect-client", label: "Client",
      action: #selector(connectChanged(_:)))
    row("Permission level", connectLevel)
    row("Client", connectClient, after: 8)
    add(connectNote, after: 8)
    add(connectHow, after: 4)
    connectText.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
    connectText.isSelectable = true
    connectText.preferredMaxLayoutWidth = Self.textWidth
    connectText.setAccessibilityIdentifier("settings-connect-command")
    connectText.identifier = NSUserInterfaceItemIdentifier("settings-connect-command")
    add(connectText, after: 8)
    copyButton = button("Copy", id: "settings-connect-copy", action: #selector(copyConnection(_:)))
    add(copyButton)
  }

  override var showsSessionNote: Bool { true }
  override var firstControl: NSView? { sharingButton }

  override func refresh(_ current: SettingsContext) {
    sharingButton.state = store.settings.dataSharing ? .on : .off
    sharingStatus.stringValue = Self.sharingStatus(
      running: current.sessionRunning, session: current.sessionSharing, saved: store.settings.dataSharing)
    destinationValue.stringValue = current.agentDestination
    levelValue.stringValue = current.agentLevel
    let connection = self.connection(current)
    connectNote.stringValue = connection.levelNote
    connectHow.stringValue = connection.instruction
    connectText.stringValue = connection.text
    copyButton.title = "Copy"
  }

  private func connection(_ context: SettingsContext) -> AgentConnection {
    AgentConnection(
      client: AgentClient.allCases[max(connectClient.indexOfSelectedItem, 0)],
      level: AgentPermission.allCases[max(connectLevel.indexOfSelectedItem, 0)],
      apiPath: context.apiPath, endpointPath: context.endpointPath)
  }

  @objc private func connectChanged(_ sender: Any?) {
    settings.refresh()
  }

  @objc private func copyConnection(_ sender: Any?) {
    let pasteboard = NSPasteboard.general
    pasteboard.clearContents()
    let copied = pasteboard.setString(connectText.stringValue, forType: .string)
    copyButton.title = copied ? "Copied" : "Could not copy"
  }

  static func sharingStatus(running: Bool, session: Bool, saved: Bool) -> String {
    switch (running, session, saved) {
    case (true, true, _):
      return "On for this session. The in-app agent sends what its permission level allows only once you turn it on in the agent dock."
    case (true, false, true):
      return "This session started with data sharing off and keeps it off. It applies from the next session."
    case (true, false, false):
      return "Off for this session: the in-app agent sends nothing captured to a model provider."
    case (false, _, true):
      return "On from the next session, once you turn the in-app agent on in it."
    case (false, _, false):
      return "Off: the in-app agent sends nothing captured to a model provider."
    }
  }

  @objc private func sharingToggled(_ sender: NSButton) {
    let on = sender.state == .on
    do {
      try store.saveDataSharing(on)
      settings.saveError = nil
    } catch {
      settings.saveError = "Origin Trace could not save \(SettingsWindow.display(store.settingsURL)): \(error.localizedDescription). "
        + SavedSettings.unsavedNote(chosen: on, file: store.settingsURL)
    }
    settings.sharingChanged?()
    settings.refresh()
  }
}
