import Cocoa

// Origin Trace > Settings… (Command-comma): a window of toolbar panes
// (Capture, Agents, Browser, Storage, Appearance), each in its own Settings*Pane.swift,
// over PreferencesStore (Preferences.swift has the
// files and the precedence). Settings edits only what later sessions start
// from. Beside each value it says what the option does and names its
// environment variable, shows a value the environment holds as held, and says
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
  // The bundled reb-api and the endpoint file live sessions publish, which the
  // commands that connect a coding agent name.
  var apiPath = ""
  var endpointPath = ""
  var permissions = BrowserPermissions()
}

// The recorded sessions the Storage pane manages.
struct SettingsRecordings {
  let root: URL
  // The paths this app has open, read each time they matter.
  let openPaths: () -> [URL]
  let openForReview: (URL) -> Void
}

final class SettingsWindow: NSObject, NSToolbarDelegate {
  static let identifier = NSUserInterfaceItemIdentifier("origin-trace-settings")
  // The pane the researcher last chose, in the app's user defaults.
  static let paneDefaultsKey = "settings-pane"

  let window: NSWindow
  let store: PreferencesStore
  private let recordings: SettingsRecordings
  private let context: () -> SettingsContext
  // The saved capture defaults changed: the next session starts from them.
  var captureChanged: (() -> Void)?
  // The saved data sharing changed: the app applies it to the running session.
  var sharingChanged: (() -> Void)?
  // The saved appearance changed: the app applies it at once.
  var appearanceChanged: (() -> Void)?
  // Why the last change in this window was not kept.
  var saveError: String?

  private var panes: [SettingsPane] = []
  private var current: SettingsPane!
  private let banners = NSStackView()
  // Keeps the notices apart from the pane that scrolls below them.
  private let bannerEdge = NSBox()
  private let host = NSView()
  private let problemLabel = SettingsPane.label("", id: "settings-problem", color: .systemOrange)
  private let saveErrorLabel = SettingsPane.label("", id: "settings-save-error", color: .systemRed)
  private let sessionLabel = SettingsPane.label(
    "A session is running. Changes here apply when the next session starts; turning data sharing off applies at once.",
    id: "settings-session-note", color: .labelColor)

  // Every pane, in toolbar order. A new pane is one more line here.
  private func makePanes() -> [SettingsPane] {
    [
      SettingsCapturePane(settings: self),
      SettingsAgentsPane(settings: self),
      SettingsBrowserPane(settings: self),
      SettingsStoragePane(settings: self, recordings: recordings),
      SettingsAppearancePane(settings: self),
    ]
  }

  init(store: PreferencesStore, recordings: SettingsRecordings, context: @escaping () -> SettingsContext) {
    self.store = store
    self.recordings = recordings
    self.context = context
    let window = SettingsPanelWindow(
      contentRect: NSRect(x: 0, y: 0, width: SettingsPane.width, height: 480),
      styleMask: [.titled, .closable],
      backing: .buffered,
      defer: false)
    self.window = window
    super.init()
    window.title = "Settings"
    window.identifier = Self.identifier
    window.isReleasedWhenClosed = false
    window.autorecalculatesKeyViewLoop = false
    panes = makePanes()
    window.choosePane = { [weak self] index in
      guard let self, self.panes.indices.contains(index) else { return false }
      self.choose(self.panes[index])
      return true
    }
    build()
    let remembered = UserDefaults.standard.string(forKey: Self.paneDefaultsKey)
    display(panes.first { $0.key == remembered } ?? panes[0])
    let toolbar = NSToolbar(identifier: "origin-trace-settings")
    toolbar.delegate = self
    toolbar.allowsUserCustomization = false
    toolbar.displayMode = .iconAndLabel
    toolbar.selectedItemIdentifier = NSToolbarItem.Identifier(current.key)
    window.toolbar = toolbar
    window.toolbarStyle = .preference
    // A session can start or end, and a permission change, while Settings is
    // behind another window.
    NotificationCenter.default.addObserver(
      self, selector: #selector(windowBecameKey(_:)), name: NSWindow.didBecomeKeyNotification, object: window)
    NotificationCenter.default.addObserver(
      self, selector: #selector(windowWillClose(_:)), name: NSWindow.willCloseNotification, object: window)
    refresh()
    window.center()
  }

  // Brings Settings forward, on a named pane when given one, with the first
  // control focused, so the keyboard works at once.
  func show(pane key: String? = nil) {
    let opening = !window.isVisible
    // A closed window opens on the pane last chosen.
    let wanted = panes.first { $0.key == (key ?? (opening ? UserDefaults.standard.string(forKey: Self.paneDefaultsKey) : nil)) }
    let switching = wanted != nil && wanted !== current
    if let wanted, switching { display(wanted) }
    refresh()
    window.makeKeyAndOrderFront(nil)
    current.appear(opening: opening)
    if opening || switching { focusFirstControl() }
  }

  // A session may have ended, or been opened, since Settings was last in front.
  @objc private func windowBecameKey(_ notification: Notification) {
    refresh()
    current.appear(opening: false)
  }

  @objc private func windowWillClose(_ notification: Notification) {
    current.disappear()
  }

  // The researcher's own choice of pane, which the next opening starts on.
  private func choose(_ pane: SettingsPane) {
    UserDefaults.standard.set(pane.key, forKey: Self.paneDefaultsKey)
    guard pane !== current else { return }
    display(pane)
    refresh()
    pane.appear(opening: false)
    focusFirstControl()
  }

  private func focusFirstControl() {
    window.makeFirstResponder(current.firstControl)
  }

  // MARK: Building

  private func build() {
    banners.orientation = .vertical
    banners.alignment = .leading
    banners.spacing = 10
    banners.translatesAutoresizingMaskIntoConstraints = false
    for label in [problemLabel, saveErrorLabel, sessionLabel] { banners.addArrangedSubview(label) }
    host.translatesAutoresizingMaskIntoConstraints = false
    bannerEdge.boxType = .separator
    bannerEdge.translatesAutoresizingMaskIntoConstraints = false
    let content = NSView()
    content.addSubview(banners)
    content.addSubview(bannerEdge)
    content.addSubview(host)
    NSLayoutConstraint.activate([
      banners.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      banners.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      banners.topAnchor.constraint(equalTo: content.topAnchor),
      host.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      host.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      bannerEdge.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      bannerEdge.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      bannerEdge.topAnchor.constraint(equalTo: banners.bottomAnchor),
      bannerEdge.heightAnchor.constraint(equalToConstant: 1),
      host.topAnchor.constraint(equalTo: bannerEdge.bottomAnchor),
      host.bottomAnchor.constraint(equalTo: content.bottomAnchor),
      content.widthAnchor.constraint(equalToConstant: SettingsPane.width),
    ])
    window.contentView = content
  }

  private func display(_ pane: SettingsPane) {
    current?.disappear()
    current?.view.removeFromSuperview()
    current = pane
    host.addSubview(pane.view)
    NSLayoutConstraint.activate([
      pane.view.leadingAnchor.constraint(equalTo: host.leadingAnchor),
      pane.view.trailingAnchor.constraint(equalTo: host.trailingAnchor),
      pane.view.topAnchor.constraint(equalTo: host.topAnchor),
      pane.view.bottomAnchor.constraint(equalTo: host.bottomAnchor),
    ])
    window.toolbar?.selectedItemIdentifier = NSToolbarItem.Identifier(pane.key)
    pane.view.contentView.scroll(to: .zero)
  }

  // The window is as tall as its pane, or as the screen allows, and the pane
  // scrolls. Its top edge stays where it is.
  private func fit() {
    guard let content = window.contentView else { return }
    content.layoutSubtreeIfNeeded()
    let wanted = banners.fittingSize.height + 1 + current.document.fittingSize.height
    let chrome = window.frame.height - content.frame.height
    var frame = window.frame
    let visible = (window.screen ?? NSScreen.main)?.visibleFrame
    let height = min(wanted, visible.map { $0.height - chrome } ?? wanted) + chrome
    frame.origin.y += frame.height - height
    frame.size.height = height
    if let visible { frame.origin.y = max(frame.origin.y, visible.minY) }
    if frame != window.frame { window.setFrame(frame, display: true) }
    window.recalculateKeyViewLoop()
  }

  // MARK: Drawing

  func refresh() {
    let now = context()
    var problems: [String] = []
    if let problem = store.captureProblem {
      problems.append("Origin Trace could not use the capture defaults in \(Self.display(store.captureURL)): \(problem). "
        + "Those values are back to their defaults; changing one here saves a valid file.")
    }
    if let problem = store.settingsProblem {
      problems.append("Origin Trace could not use the data sharing setting in \(Self.display(store.settingsURL)): \(problem). "
        + "Data sharing is off; setting it here saves a valid file.")
    }
    if let problem = store.appearanceProblem {
      problems.append("Origin Trace could not use the appearance in \(Self.display(store.settingsURL)): \(problem). "
        + "It is Dark until you choose one.")
    }
    problemLabel.stringValue = problems.joined(separator: "\n\n")
    problemLabel.isHidden = problems.isEmpty
    let errors = [saveError, store.appearanceSaveError].compactMap { $0 }
    saveErrorLabel.stringValue = errors.joined(separator: "\n\n")
    saveErrorLabel.isHidden = errors.isEmpty
    sessionLabel.isHidden = !(now.sessionRunning && current.showsSessionNote)
    let shown = [problemLabel, saveErrorLabel, sessionLabel].contains { !$0.isHidden }
    banners.edgeInsets = NSEdgeInsets(top: shown ? 16 : 0, left: SettingsPane.inset, bottom: shown ? 12 : 0, right: SettingsPane.inset)
    bannerEdge.isHidden = !shown
    for pane in panes { pane.refresh(now) }
    fit()
  }

  static func display(_ url: URL) -> String {
    (url.path as NSString).abbreviatingWithTildeInPath
  }

  // MARK: Toolbar

  func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    panes.map { NSToolbarItem.Identifier($0.key) }
  }

  func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    toolbarDefaultItemIdentifiers(toolbar)
  }

  func toolbarSelectableItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    toolbarDefaultItemIdentifiers(toolbar)
  }

  func toolbar(
    _ toolbar: NSToolbar, itemForItemIdentifier itemIdentifier: NSToolbarItem.Identifier, willBeInsertedIntoToolbar flag: Bool
  ) -> NSToolbarItem? {
    guard let index = panes.firstIndex(where: { $0.key == itemIdentifier.rawValue }) else { return nil }
    let pane = panes[index]
    let item = NSToolbarItem(itemIdentifier: itemIdentifier)
    item.label = pane.title
    item.image = NSImage(systemSymbolName: pane.symbol, accessibilityDescription: pane.title)
    item.toolTip = "\(pane.title) (⌘\(index + 1))"
    item.target = self
    item.action = #selector(toolbarChose(_:))
    return item
  }

  @objc private func toolbarChose(_ item: NSToolbarItem) {
    if let pane = panes.first(where: { $0.key == item.itemIdentifier.rawValue }) { choose(pane) }
  }
}

// Escape and Command-W close Settings, as in other Mac settings windows; the
// app menu has no Close item for it. Command-1 and on choose a pane, as the
// toolbar is outside the Tab order.
private final class SettingsPanelWindow: NSWindow {
  var choosePane: ((Int) -> Bool)?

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
    if modifiers == .command, let digit = event.charactersIgnoringModifiers.flatMap(Int.init), digit >= 1,
      choosePane?(digit - 1) == true {
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}
