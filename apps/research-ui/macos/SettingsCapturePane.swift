import Cocoa

// Settings' Capture pane: the capture mode and the saved session options.

final class SettingsCapturePane: SettingsPane {
  private var modeButtons: [(mode: LiveCaptureMode, button: NSButton)] = []
  private let modeNote = SettingsPane.label("", id: "settings-mode-note")
  private var optionButtons: [String: NSButton] = [:]
  private var optionNotes: [String: NSTextField] = [:]
  private var store: PreferencesStore { settings.store }

  init(settings: SettingsWindow) {
    super.init(key: "capture", title: "Capture", symbol: "record.circle", settings: settings)
    section("Capture defaults",
      "What a session started at launch uses, and what New Live Session's start panel starts from and saves back. "
        + "An environment variable named below, when Origin Trace is opened with it, holds that option for the app "
        + "run. Fresh profile, Shields filter lists, the pausing debugger and complete recording are chosen in the "
        + "start panel and never saved.")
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
  }

  override var showsSessionNote: Bool { true }

  override var firstControl: NSView? {
    (modeButtons.map(\.button) + LiveSessionOptions.savedDescriptors.compactMap { optionButtons[$0.key] })
      .first { $0.isEnabled }
  }

  override func refresh(_ context: SettingsContext) {
    let environment = store.environment

    // A mode the environment holds shows what sessions use and cannot change.
    let heldMode = LiveCaptureMode.heldBy(environment)
    let mode = heldMode == nil ? store.savedMode : .metadata
    for (option, button) in modeButtons {
      button.state = option == mode ? .on : .off
      button.isEnabled = heldMode == nil
    }
    if let variable = heldMode {
      modeNote.stringValue = "Held at Metadata only for this app run by \(variable)=0, and never saved."
    } else if let automatic = LiveCaptureMode.automatic(environment) {
      modeNote.stringValue = "For this app run REB_AUTOMATIC_CAPTURE_MODE=\(automatic.value) "
        + "decides the session started at launch or reopen, and the start panel starts from \(automatic.mode.title); "
        + "this choice applies to later runs."
    } else {
      modeNote.stringValue = "Content keeps request paths, bodies, headers, cookies and Canvas images. Metadata only keeps "
        + "hosts and each request body's length, type and SHA-256. (REB_AUTOMATIC_CAPTURE_MODE, for the session "
        + "started at launch)"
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
        let content = ["canvas_images", "invocation_digests"].contains(descriptor.key) ? " Content mode only." : ""
        text = "\(LiveSessionOptions.details[descriptor.key] ?? "")\(content) (\(descriptor.variable))"
        if blocked, let need = LiveSessionOptions.needs[descriptor.key], let title = names[need] {
          text += " \(title) is held off for this app run, and this needs it."
        }
      }
      if descriptor.key == "wasm_dispatch", LiveSessionOptions.callIndirectHeldOff(environment) {
        text += " Its call_indirect sites are held off for this app run by \(LiveSessionOptions.callIndirectVariable)=0, "
          + "which has no saved setting; br_table sites follow this choice."
      }
      note.stringValue = text
      button.setAccessibilityHelp(text)
    }
  }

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
      settings.saveError = nil
    } catch {
      settings.saveError = "Origin Trace could not save \(SettingsWindow.display(store.captureURL)): \(error.localizedDescription). "
        + "The change holds for this app run."
    }
    settings.captureChanged?()
    settings.refresh()
  }
}
