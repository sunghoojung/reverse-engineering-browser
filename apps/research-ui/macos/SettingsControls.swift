import Cocoa

// What every Settings pane is built from: the pane itself and the labels, rows
// and keyboard controls all panes share. To add a pane, subclass SettingsPane
// in a file of its own and list it in SettingsWindow.makePanes.

class SettingsPane: NSObject {
  static let width: CGFloat = 640
  static let inset: CGFloat = 24
  // Leaves room for a scroller that takes space, on a short screen.
  static let textWidth = width - 2 * inset - 16
  // Notes under a checkbox or radio button line up with its title.
  static let noteIndent: CGFloat = 20

  // The toolbar item: its identifier, title and SF Symbol.
  let key: String
  let title: String
  let symbol: String
  unowned let settings: SettingsWindow
  // What the pane draws: a scroll view over `stack`, for a short screen.
  let view = NSScrollView()
  let document = FlippedView()
  let stack = NSStackView()

  init(key: String, title: String, symbol: String, settings: SettingsWindow) {
    self.key = key
    self.title = title
    self.symbol = symbol
    self.settings = settings
    super.init()
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = 6
    stack.edgeInsets = NSEdgeInsets(top: 20, left: Self.inset, bottom: 24, right: Self.inset)
    stack.translatesAutoresizingMaskIntoConstraints = false
    document.translatesAutoresizingMaskIntoConstraints = false
    document.addSubview(stack)
    view.hasVerticalScroller = true
    view.autohidesScrollers = true
    view.drawsBackground = false
    view.documentView = document
    view.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      stack.leadingAnchor.constraint(equalTo: document.leadingAnchor),
      stack.trailingAnchor.constraint(equalTo: document.trailingAnchor),
      stack.topAnchor.constraint(equalTo: document.topAnchor),
      stack.bottomAnchor.constraint(equalTo: document.bottomAnchor),
      document.leadingAnchor.constraint(equalTo: view.contentView.leadingAnchor),
      document.trailingAnchor.constraint(equalTo: view.contentView.trailingAnchor),
      document.topAnchor.constraint(equalTo: view.contentView.topAnchor),
    ])
  }

  // Whether the note about a running session belongs above this pane.
  var showsSessionNote: Bool { false }
  // Where the keyboard starts when the pane is shown.
  var firstControl: NSView? { nil }
  func refresh(_ context: SettingsContext) {}
  // The pane came on screen, or its window came forward; `opening` when the
  // window was closed before. disappear() follows when the pane or window goes.
  func appear(opening: Bool) {}
  func disappear() {}

  // MARK: Building

  func add(_ view: NSView, after spacing: CGFloat = 6) {
    stack.addArrangedSubview(view)
    stack.setCustomSpacing(spacing, after: view)
  }

  func section(_ title: String, _ text: String) {
    let heading = NSTextField(labelWithString: title)
    heading.font = .boldSystemFont(ofSize: 13)
    heading.setAccessibilityRole(.staticText)
    add(heading, after: 4)
    add(Self.label(text), after: 12)
  }

  func separate() {
    let line = NSBox()
    line.boxType = .separator
    line.widthAnchor.constraint(equalToConstant: Self.textWidth).isActive = true
    stack.setCustomSpacing(16, after: stack.arrangedSubviews.last ?? line)
    add(line, after: 16)
  }

  // A name beside a value or a control.
  func row(_ name: String, _ value: NSView, after spacing: CGFloat = 4) {
    let title = Self.label(name, color: .secondaryLabelColor)
    title.preferredMaxLayoutWidth = 130
    title.widthAnchor.constraint(equalToConstant: 130).isActive = true
    (value as? NSTextField)?.preferredMaxLayoutWidth = Self.textWidth - 138
    let line = NSStackView(views: [title, value])
    line.orientation = .horizontal
    line.alignment = .firstBaseline
    line.spacing = 8
    add(line, after: spacing)
  }

  func indented(_ view: NSView) -> NSView {
    if let label = view as? NSTextField { label.preferredMaxLayoutWidth = Self.textWidth - Self.noteIndent }
    let box = NSStackView(views: [view])
    box.edgeInsets = NSEdgeInsets(top: 0, left: Self.noteIndent, bottom: 0, right: 0)
    return box
  }

  static func label(_ text: String, id: String? = nil, color: NSColor = .secondaryLabelColor, bold: Bool = false) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: text)
    label.font = bold ? .boldSystemFont(ofSize: NSFont.systemFontSize) : .systemFont(ofSize: NSFont.smallSystemFontSize)
    label.textColor = color
    label.isSelectable = false
    label.preferredMaxLayoutWidth = textWidth
    if let id { label.setAccessibilityIdentifier(id) }
    return label
  }

  static func value(id: String) -> NSTextField {
    label("", id: id, color: .labelColor)
  }

  // Keeps a command-line token on one line: AppKit would otherwise end a line
  // with the "--" of "--permission". U+2060 (word joiner) after each hyphen
  // and slash is invisible and is not read aloud.
  static func unbroken(_ token: String) -> String {
    token.replacingOccurrences(of: "-", with: "-\u{2060}").replacingOccurrences(of: "/", with: "/\u{2060}")
  }

  static func identify(_ control: NSControl, _ id: String) {
    control.identifier = NSUserInterfaceItemIdentifier(id)
    control.setAccessibilityIdentifier(id)
  }

  static func checkbox(_ title: String, id: String) -> NSButton {
    let button = KeyboardButton(checkboxWithTitle: title, target: nil, action: nil)
    identify(button, id)
    return button
  }

  static func radio(_ title: String, id: String) -> NSButton {
    let button = KeyboardButton(radioButtonWithTitle: title, target: nil, action: nil)
    identify(button, id)
    return button
  }

  func button(_ title: String, id: String, action: Selector) -> NSButton {
    let button = KeyboardButton(title: title, target: self, action: action)
    Self.identify(button, id)
    return button
  }

  func popup(_ titles: [String], id: String, label: String, action: Selector) -> NSPopUpButton {
    let popup = KeyboardPopUpButton(frame: .zero, pullsDown: false)
    popup.addItems(withTitles: titles)
    popup.target = self
    popup.action = action
    popup.setAccessibilityLabel(label)
    Self.identify(popup, id)
    return popup
  }
}

final class FlippedView: NSView {
  override var isFlipped: Bool { true }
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

final class KeyboardPopUpButton: NSPopUpButton {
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

// Text the pointer can select and copy, outside the Tab order: the Copy button
// is the keyboard's way to it.
final class SelectableText: NSTextField {
  override var canBecomeKeyView: Bool { false }
}
