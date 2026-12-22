import Cocoa

// Origin Trace > Settings… (Command-comma): the capture defaults, data sharing,
// the browser profile and recorded sessions (SettingsStoragePane.swift), over PreferencesStore (Preferences.swift has the
// files and the precedence). Settings edits only what later sessions start
// from. Beside each value it names the start-panel option or environment
// variable it mirrors, shows a value the environment holds as held, and says
// when a change waits for the next session. The agent's provider and level and
// the browser profile are shown, not edited: the agent dock and the launch
// environment own them.

// What Settings shows but does not own, read each time it draws.
struct SettingsContext {
  // A capture runs, or the window shows a live workspace the app did not start.
  var sessionRunning = false
  // The running session's data sharing (SessionSharing).
  var sessionSharing = false
  var agentDestination = ""
  var agentLevel = ""
  var researchProfile = ""
  // REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1, the launch setting for the macOS Keychain.
  var systemKeychain = false
  // An explicit REB_BRAVE_BINARY.
  var braveBinary: String?
}

final class SettingsWindow: NSObject {
  static let identifier = NSUserInterfaceItemIdentifier("origin-trace-settings")
  private static let width: CGFloat = 600
  private static let inset: CGFloat = 24
  private static let textWidth = width - 2 * inset
  // Notes under a checkbox or radio button line up with its title.
  private static let noteIndent: CGFloat = 20

  let window: NSWindow
  private let store: PreferencesStore
  private let context: () -> SettingsContext
  private let storage: SettingsStoragePane
  // The saved capture defaults changed: the next session starts from them.
  var captureChanged: (() -> Void)?
  // The saved data sharing changed: the app applies it to the running session.
  var sharingChanged: (() -> Void)?

  private let stack = NSStackView()
  private let problemLabel = SettingsWindow.label("", id: "settings-problem", color: .systemOrange)
  private let saveErrorLabel = SettingsWindow.label("", id: "settings-save-error", color: .systemRed)
  private let sessionLabel = SettingsWindow.label(
    "A session is running. Changes here apply when the next session starts; turning data sharing off applies at once.",
    id: "settings-session-note", color: .labelColor)
  private var modeButtons: [(mode: LiveCaptureMode, button: NSButton)] = []
  private let modeNote = SettingsWindow.label("", id: "settings-mode-note")
  private var optionButtons: [String: NSButton] = [:]
  private var optionNotes: [String: NSTextField] = [:]
  private let sharingButton = SettingsWindow.checkbox("Share captured data with the agent's model provider", id: "settings-data-sharing")
  private let sharingStatus = SettingsWindow.label("", id: "settings-sharing-status", color: .labelColor)
  private let destinationValue = SettingsWindow.value(id: "settings-agent-destination")
  private let levelValue = SettingsWindow.value(id: "settings-agent-level")
  private let profileValue = SettingsWindow.value(id: "settings-research-profile")
  private let keychainValue = SettingsWindow.value(id: "settings-keychain")
  private let braveValue = SettingsWindow.value(id: "settings-brave")
  private var saveError: String?

  init(
    store: PreferencesStore, sessionsRoot: URL, openPaths: @escaping () -> [URL],
    openForReview: @escaping (URL) -> Void, context: @escaping () -> SettingsContext
  ) {
    self.store = store
    storage = SettingsStoragePane(
      width: Self.textWidth, root: sessionsRoot, environment: store.environment,
      openPaths: openPaths, openForReview: openForReview)
    self.context = context
    window = SettingsPanelWindow(
      contentRect: NSRect(x: 0, y: 0, width: Self.width, height: 640),
      styleMask: [.titled, .closable, .resizable],
      backing: .buffered,
      defer: false)
    super.init()
    window.title = "Settings"
    window.identifier = Self.identifier
    window.isReleasedWhenClosed = false
    // Fixed width so the notes wrap as written; the height scrolls.
    window.minSize = NSSize(width: Self.width, height: 360)
    window.maxSize = NSSize(width: Self.width, height: 4000)
    window.autorecalculatesKeyViewLoop = true
    // A session can start or end while Settings is behind the workspace.
    NotificationCenter.default.addObserver(
      self, selector: #selector(windowBecameKey(_:)), name: NSWindow.didBecomeKeyNotification, object: window)
    NotificationCenter.default.addObserver(
      self, selector: #selector(windowWillClose(_:)), name: NSWindow.willCloseNotification, object: window)
    build()
    refresh()
    window.center()
  }

  // Brings Settings forward with the first control focused, so the keyboard
  // works at once.
  func show() {
    refresh()
    let opening = !window.isVisible
    window.makeKeyAndOrderFront(nil)
    storage.reload(measuringAgain: opening)
    if opening, let first = firstControl() { window.makeFirstResponder(first) }
  }

  // A session may have ended, or been opened, since Settings was last in front.
  @objc private func windowBecameKey(_ notification: Notification) {
    refresh()
    storage.reload()
  }

  @objc private func windowWillClose(_ notification: Notification) {
    storage.stop()
  }

  private func firstControl() -> NSView? {
    (modeButtons.map(\.button) + LiveSessionOptions.savedDescriptors.compactMap { optionButtons[$0.key] } + [sharingButton])
      .first { $0.isEnabled }
  }

  // MARK: Building

  private func build() {
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = 6
    stack.edgeInsets = NSEdgeInsets(top: 20, left: Self.inset, bottom: 24, right: Self.inset)
    stack.translatesAutoresizingMaskIntoConstraints = false

    let document = FlippedView()
    document.translatesAutoresizingMaskIntoConstraints = false
    document.addSubview(stack)
    let scroll = NSScrollView()
    scroll.hasVerticalScroller = true
    scroll.drawsBackground = false
    scroll.documentView = document
    NSLayoutConstraint.activate([
      stack.leadingAnchor.constraint(equalTo: document.leadingAnchor),
      stack.trailingAnchor.constraint(equalTo: document.trailingAnchor),
      stack.topAnchor.constraint(equalTo: document.topAnchor),
      stack.bottomAnchor.constraint(equalTo: document.bottomAnchor),
      document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
      document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
      document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
    ])
    window.contentView = scroll

    add(problemLabel, after: 10)
    add(saveErrorLabel, after: 10)
    add(sessionLabel, after: 14)

    section("Capture defaults",
      "What New Live Session's start panel starts from and what a session started at launch uses. "
        + "The start panel saves its choices here when it starts a session. An environment variable "
        + "Origin Trace was opened with holds its value for that app run and is never saved. Fresh profile "
        + "and the pausing debugger and complete recording experiments are chosen in the start panel for one "
        + "session and never saved.")
    add(Self.label("Capture mode", color: .labelColor, bold: true))
    for (mode, id) in [(LiveCaptureMode.content, "settings-mode-content"), (.metadata, "settings-mode-metadata")] {
      let button = Self.radio(mode.title, id: id)
      button.target = self
      button.action = #selector(modeChosen(_:))
      modeButtons.append((mode, button))
      add(button, after: 2)
    }
    add(indented(modeNote), after: 12)
    for descriptor in LiveSessionOptions.savedDescriptors {
      let button = Self.checkbox(descriptor.title, id: "settings-option-\(descriptor.key)")
      button.target = self
      button.action = #selector(optionToggled(_:))
      let note = Self.label("", id: "settings-option-\(descriptor.key)-note")
      optionButtons[descriptor.key] = button
      optionNotes[descriptor.key] = note
      add(button, after: 2)
      add(indented(note), after: 8)
    }
    separate()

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
      "Not this switch: coding agents connected through \(Self.unbroken("scripts/reb-api-mcp.sh")) follow their own "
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

    section("Profile",
      "Shown, not changed here: the browser profile and Brave are launch settings, so a session never "
        + "switches profile or browser behind a panel.")
    row("Research profile", profileValue)
    add(Self.label(
      "Sessions share this persistent profile, separate from your own browsers, so sign-ins carry from one session "
        + "to the next. Fresh profile in the start panel uses a new, empty profile for one session and is never saved."),
      after: 10)
    row("macOS Keychain", keychainValue)
    add(Self.label(
      "Sessions use Chromium's mock Keychain, so the browser never reads or writes yours, and the start panel and "
        + "Settings offer no Keychain choice. REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1 is the only route to it: it applies "
        + "to the session started at launch or reopen, with its own profile, because cookies saved under one Keychain "
        + "cannot be read under the other."), after: 10)
    row("Brave", braveValue)
    separate()

    add(storage.view)
  }

  private func add(_ view: NSView, after spacing: CGFloat = 6) {
    stack.addArrangedSubview(view)
    stack.setCustomSpacing(spacing, after: view)
  }

  private func section(_ title: String, _ text: String) {
    let heading = NSTextField(labelWithString: title)
    heading.font = .boldSystemFont(ofSize: 13)
    heading.setAccessibilityRole(.staticText)
    add(heading, after: 4)
    add(Self.label(text), after: 12)
  }

  private func separate() {
    let line = NSBox()
    line.boxType = .separator
    line.widthAnchor.constraint(equalToConstant: Self.textWidth).isActive = true
    stack.setCustomSpacing(16, after: stack.arrangedSubviews.last ?? line)
    add(line, after: 16)
  }

  private func row(_ name: String, _ value: NSTextField) {
    let title = Self.label(name, color: .secondaryLabelColor)
    title.preferredMaxLayoutWidth = 130
    title.widthAnchor.constraint(equalToConstant: 130).isActive = true
    value.preferredMaxLayoutWidth = Self.textWidth - 138
    let line = NSStackView(views: [title, value])
    line.orientation = .horizontal
    line.alignment = .firstBaseline
    line.spacing = 8
    add(line, after: 4)
  }

  private func indented(_ view: NSView) -> NSView {
    if let label = view as? NSTextField { label.preferredMaxLayoutWidth = Self.textWidth - Self.noteIndent }
    let box = NSStackView(views: [view])
    box.edgeInsets = NSEdgeInsets(top: 0, left: Self.noteIndent, bottom: 0, right: 0)
    return box
  }

  private static func label(_ text: String, id: String? = nil, color: NSColor = .secondaryLabelColor, bold: Bool = false) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: text)
    label.font = bold ? .boldSystemFont(ofSize: NSFont.systemFontSize) : .systemFont(ofSize: NSFont.smallSystemFontSize)
    label.textColor = color
    label.isSelectable = false
    label.preferredMaxLayoutWidth = textWidth
    if let id { label.setAccessibilityIdentifier(id) }
    return label
  }

  // Keeps a command-line token on one line: AppKit would otherwise end a line
  // with the "--" of "--permission". U+2060 (word joiner) after each hyphen
  // and slash is invisible and is not read aloud.
  private static func unbroken(_ token: String) -> String {
    token.replacingOccurrences(of: "-", with: "-\u{2060}").replacingOccurrences(of: "/", with: "/\u{2060}")
  }

  private static func value(id: String) -> NSTextField {
    label("", id: id, color: .labelColor)
  }

  private static func checkbox(_ title: String, id: String) -> NSButton {
    let button = KeyboardButton(checkboxWithTitle: title, target: nil, action: nil)
    button.identifier = NSUserInterfaceItemIdentifier(id)
    button.setAccessibilityIdentifier(id)
    return button
  }

  private static func radio(_ title: String, id: String) -> NSButton {
    let button = KeyboardButton(radioButtonWithTitle: title, target: nil, action: nil)
    button.identifier = NSUserInterfaceItemIdentifier(id)
    button.setAccessibilityIdentifier(id)
    return button
  }

  // MARK: Drawing

  func refresh() {
    let environment = store.environment
    let current = context()

    var problems: [String] = []
    if let problem = store.captureProblem {
      problems.append("Origin Trace could not use the capture defaults in \(Self.display(store.captureURL)): \(problem). "
        + "Those values are back to their defaults; changing one here saves a valid file.")
    }
    if let problem = store.settingsProblem {
      problems.append("Origin Trace could not use the data sharing setting in \(Self.display(store.settingsURL)): \(problem). "
        + "Data sharing is off; setting it here saves a valid file.")
    }
    problemLabel.stringValue = problems.joined(separator: "\n\n")
    problemLabel.isHidden = problems.isEmpty
    saveErrorLabel.stringValue = saveError ?? ""
    saveErrorLabel.isHidden = saveError == nil
    sessionLabel.isHidden = !current.sessionRunning

    // A mode the environment holds shows what sessions use and cannot change.
    let heldMode = LiveCaptureMode.heldBy(environment)
    let mode = heldMode == nil ? store.savedMode : .metadata
    for (option, button) in modeButtons {
      button.state = option == mode ? .on : .off
      button.isEnabled = heldMode == nil
    }
    if let variable = heldMode {
      modeNote.stringValue = "Held at Metadata only for this app run by \(variable)=0, and never saved. "
        + "Mirrors the start panel's capture mode."
    } else if let automatic = LiveCaptureMode.automatic(environment) {
      modeNote.stringValue = "Mirrors the start panel's capture mode. For this app run REB_AUTOMATIC_CAPTURE_MODE=\(automatic.value) "
        + "decides the session started at launch or reopen, and the start panel starts from \(automatic.mode.title); "
        + "this choice applies to later runs."
    } else {
      modeNote.stringValue = "Mirrors the start panel's capture mode. REB_AUTOMATIC_CAPTURE_MODE, when Origin Trace is "
        + "opened with it, decides the session started at launch instead."
    }
    // Each note is its control's help, so VoiceOver reads why a held control
    // is dimmed; a disabled control stays out of the Tab order, as in AppKit.
    for (_, button) in modeButtons { button.setAccessibilityHelp(modeNote.stringValue) }

    let held = LiveSessionOptions.held(environment)
    let saved = store.savedOptions
    let names = Dictionary(uniqueKeysWithValues: LiveSessionOptions.savedDescriptors.map { ($0.key, $0.title) })
    for descriptor in LiveSessionOptions.savedDescriptors {
      guard let button = optionButtons[descriptor.key], let note = optionNotes[descriptor.key] else { continue }
      let savedValue = saved.value(descriptor.key) ?? false
      var text: String
      if let hold = held[descriptor.key] {
        button.state = hold.value ? .on : .off
        button.isEnabled = false
        text = "Held \(hold.value ? "on" : "off") for this app run by \(hold.variable)=\(hold.value ? 1 : 0). "
          + "Settings keeps its saved choice, \(savedValue ? "on" : "off"), for later runs."
      } else {
        button.state = savedValue ? .on : .off
        // An option whose prerequisite the environment holds off cannot turn on.
        let blocked = LiveSessionOptions.needs[descriptor.key].flatMap { held[$0] }.map { !$0.value } ?? false
        button.isEnabled = !blocked
        text = "Mirrors the start panel's \(descriptor.title) and \(descriptor.variable)."
      }
      if let need = LiveSessionOptions.needs[descriptor.key], let title = names[need] { text += " Needs \(title)." }
      if ["canvas_images", "invocation_digests"].contains(descriptor.key) { text += " Content mode only." }
      if descriptor.key == "wasm_dispatch", LiveSessionOptions.callIndirectHeldOff(environment) {
        text += " Its call_indirect sites are held off for this app run by \(LiveSessionOptions.callIndirectVariable)=0, "
          + "which has no saved setting; br_table sites follow this choice."
      }
      note.stringValue = text
      button.setAccessibilityHelp(text)
    }

    sharingButton.state = store.settings.dataSharing ? .on : .off
    sharingStatus.stringValue = Self.sharingStatus(
      running: current.sessionRunning, session: current.sessionSharing, saved: store.settings.dataSharing)
    destinationValue.stringValue = current.agentDestination
    levelValue.stringValue = current.agentLevel
    profileValue.stringValue = current.researchProfile
    keychainValue.stringValue = current.systemKeychain
      ? "Used by the session started at launch or reopen, set by REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1"
      : "Not used: sessions use the mock Keychain"
    braveValue.stringValue = current.braveBinary.map {
      "\($0), from REB_BRAVE_BINARY. It is used exactly: a path that is not Brave Browser Development fails the session "
        + "instead of falling back."
    } ?? "Brave Browser Development beside Origin Trace. REB_BRAVE_BINARY, when set, names the one browser to use."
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

  private static func display(_ url: URL) -> String {
    (url.path as NSString).abbreviatingWithTildeInPath
  }

  // MARK: Changes

  @objc private func modeChosen(_ sender: NSButton) {
    guard let mode = modeButtons.first(where: { $0.button === sender })?.mode else { return }
    saveCapture(mode: mode, options: store.savedOptions)
  }

  // Dependencies follow the start panel: turning an option on turns on what it
  // needs, and turning that off turns its dependents off.
  @objc private func optionToggled(_ sender: NSButton) {
    guard let key = optionButtons.first(where: { $0.value === sender })?.key else { return }
    let on = sender.state == .on
    var options = store.savedOptions
    options.set(key, on)
    if on, let need = LiveSessionOptions.needs[key] { options.set(need, true) }
    if !on {
      for (dependent, need) in LiveSessionOptions.needs where need == key { options.set(dependent, false) }
    }
    saveCapture(mode: store.savedMode, options: options)
  }

  private func saveCapture(mode: LiveCaptureMode, options: LiveSessionOptions) {
    do {
      try store.saveCapture(mode: mode, options: options)
      saveError = nil
    } catch {
      saveError = "Origin Trace could not save \(Self.display(store.captureURL)): \(error.localizedDescription). "
        + "The change holds for this app run."
    }
    captureChanged?()
    refresh()
  }

  @objc private func sharingToggled(_ sender: NSButton) {
    let on = sender.state == .on
    do {
      try store.saveDataSharing(on)
      saveError = nil
    } catch {
      saveError = "Origin Trace could not save \(Self.display(store.settingsURL)): \(error.localizedDescription). "
        + SavedSettings.unsavedNote(chosen: on, file: store.settingsURL)
    }
    sharingChanged?()
    refresh()
  }
}

private final class FlippedView: NSView {
  override var isFlipped: Bool { true }
}

// Escape and Command-W close Settings, as in other Mac settings windows; the
// app menu has no Close item for it.
private final class SettingsPanelWindow: NSWindow {
  override func cancelOperation(_ sender: Any?) {
    performClose(sender)
  }

  // Escape reaches the window when no control takes it.
  override func keyDown(with event: NSEvent) {
    if event.keyCode == 53 {
      performClose(nil)
      return
    }
    super.keyDown(with: event)
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    if modifiers == .command, event.charactersIgnoringModifiers == "w" {
      performClose(nil)
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}

// Plain Tab reaches every control here, as it does in the start panel,
// whether or not the system's keyboard navigation setting is on, and the
// focused control always draws its focus ring.
final class KeyboardButton: NSButton {
  override var canBecomeKeyView: Bool { isEnabled && !isHiddenOrHasHiddenAncestor }
  override var acceptsFirstResponder: Bool { isEnabled }

  override func becomeFirstResponder() -> Bool {
    guard super.becomeFirstResponder() else { return false }
    cell?.showsFirstResponder = true
    needsDisplay = true
    return true
  }

  override func resignFirstResponder() -> Bool {
    guard super.resignFirstResponder() else { return false }
    cell?.showsFirstResponder = false
    needsDisplay = true
    return true
  }
}
