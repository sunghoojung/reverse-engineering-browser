import Cocoa

// Settings' Appearance pane: System, Light or Dark, the same setting as
// Appearance at the foot of the sidebar (AppearanceBridge.swift).

final class SettingsAppearancePane: SettingsPane {
  private var buttons: [(choice: AppearanceChoice, button: NSButton)] = []
  private var store: PreferencesStore { settings.store }

  init(settings: SettingsWindow) {
    super.init(key: "appearance", title: "Appearance", symbol: "circle.lefthalf.filled", settings: settings)
    section("Appearance",
      "The colors of Origin Trace. Appearance at the foot of the sidebar changes the same setting; System follows macOS.")
    for choice in AppearanceChoice.allCases {
      let button = Self.radio(choice.title, id: "settings-appearance-\(choice.rawValue)")
      button.target = self
      button.action = #selector(chosen(_:))
      buttons.append((choice, button))
      add(button, after: 4)
    }
  }

  override var firstControl: NSView? {
    buttons.first { $0.choice == store.settings.appearance }?.button
  }

  override func refresh(_ current: SettingsContext) {
    for (choice, button) in buttons { button.state = choice == store.settings.appearance ? .on : .off }
  }

  @objc private func chosen(_ sender: NSButton) {
    guard let choice = buttons.first(where: { $0.button === sender })?.choice else { return }
    store.saveAppearance(choice)
    settings.appearanceChanged?()
    settings.refresh()
  }
}
