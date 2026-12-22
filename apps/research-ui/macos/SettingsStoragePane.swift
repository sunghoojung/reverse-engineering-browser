import Cocoa

// Settings' Storage section: what the sessions folder takes, the disk left,
// and the recorded sessions, which can be revealed, opened for review or moved
// to the Trash. SessionStorage.swift decides what is a session and what may
// move. Listing and measuring run off the main thread and fill the table as
// they go; nothing is measured while Settings is closed.
final class SettingsStoragePane: NSObject, NSTableViewDataSource, NSTableViewDelegate {
  let view = NSStackView()
  private let width: CGFloat
  private let root: URL
  private let environment: [String: String]
  // The paths this app has open, read each time they matter.
  private let openPaths: () -> [URL]
  private let openForReview: (URL) -> Void

  private let folderValue: NSTextField
  private let totalValue: NSTextField
  private let freeValue: NSTextField
  private let reserveValue: NSTextField
  private let table = SessionTableView()
  private let status: NSTextField
  private let largestButton = KeyboardButton(radioButtonWithTitle: "Largest first", target: nil, action: nil)
  private let newestButton = KeyboardButton(radioButtonWithTitle: "Newest first", target: nil, action: nil)
  private let refreshButton = KeyboardButton(title: "Refresh", target: nil, action: nil)
  private let revealButton = KeyboardButton(title: "Reveal in Finder", target: nil, action: nil)
  private let reviewButton = KeyboardButton(title: "Open for Review", target: nil, action: nil)
  private let trashButton = KeyboardButton(title: "Move to Trash…", target: nil, action: nil)

  private var sessions: [SessionStorage.Session] = []
  // By folder path. Kept while Settings stays open, for ended sessions only.
  private var sizes: [String: SessionStorage.Size] = [:]
  private var details: [String: SessionStorage.Details] = [:]
  private var others = 0
  private var otherSize = SessionStorage.Size()
  private var listProblem: String?
  private var listed = false
  private var measuring = false
  private var trashing = false
  // What the last Move to Trash did.
  private var outcome = ""
  private let queue = DispatchQueue(label: "origin-trace.session-storage", qos: .userInitiated)
  private var scan = Scan()

  // One pass over the folder; a newer pass cancels it.
  private final class Scan {
    private let lock = NSLock()
    private var stopped = false
    var cancelled: Bool { lock.withLock { stopped } }
    func cancel() { lock.withLock { stopped = true } }
  }

  private static let columns: [(id: String, title: String, width: CGFloat)] = [
    ("started", "Started", 108), ("page", "First page", 112), ("size", "Size", 62),
    ("mode", "Capture", 104), ("status", "Status", 122),
  ]

  init(
    width: CGFloat, root: URL, environment: [String: String],
    openPaths: @escaping () -> [URL], openForReview: @escaping (URL) -> Void
  ) {
    self.width = width
    self.root = root.resolvingSymlinksInPath()
    self.environment = environment
    self.openPaths = openPaths
    self.openForReview = openForReview
    folderValue = Self.label("", id: "settings-storage-folder", color: .labelColor)
    totalValue = Self.label("", id: "settings-storage-total", color: .labelColor)
    freeValue = Self.label("", id: "settings-storage-free", color: .labelColor)
    reserveValue = Self.label("", id: "settings-storage-reserve", color: .labelColor)
    status = Self.label("", id: "settings-storage-status")
    super.init()
    build()
    update()
  }

  // MARK: Building

  private func build() {
    view.orientation = .vertical
    view.alignment = .leading
    view.spacing = 6

    let heading = NSTextField(labelWithString: "Storage")
    heading.font = .boldSystemFont(ofSize: 13)
    add(heading, after: 4)
    add(wrapped(Self.label(
      "Recorded sessions stay on this Mac until you remove them. Origin Trace never deletes one by itself.")), after: 12)
    for (name, value) in [
      ("Sessions folder", folderValue), ("Size on disk", totalValue),
      ("Free disk space", freeValue), ("Kept free", reserveValue),
    ] {
      let title = Self.label(name, color: .secondaryLabelColor)
      title.preferredMaxLayoutWidth = 130
      title.widthAnchor.constraint(equalToConstant: 130).isActive = true
      value.preferredMaxLayoutWidth = width - 138
      value.isSelectable = true
      let line = NSStackView(views: [title, value])
      line.alignment = .firstBaseline
      line.spacing = 8
      add(line, after: 4)
    }
    folderValue.stringValue = (root.path as NSString).abbreviatingWithTildeInPath

    for (button, id, action) in [
      (largestButton, "sort-size", #selector(sortChosen(_:))), (newestButton, "sort-date", #selector(sortChosen(_:))),
      (refreshButton, "refresh", #selector(refreshClicked(_:))), (revealButton, "reveal", #selector(revealClicked(_:))),
      (reviewButton, "review", #selector(reviewClicked(_:))), (trashButton, "trash", #selector(trashClicked(_:))),
    ] {
      button.target = self
      button.action = action
      button.identifier = NSUserInterfaceItemIdentifier("settings-storage-\(id)")
      button.setAccessibilityIdentifier("settings-storage-\(id)")
    }
    largestButton.state = .on
    let sorting = NSStackView(views: [largestButton, newestButton, NSView(), refreshButton])
    sorting.spacing = 12
    sorting.widthAnchor.constraint(equalToConstant: width).isActive = true
    view.setCustomSpacing(12, after: view.arrangedSubviews.last ?? sorting)
    add(sorting, after: 6)

    for column in Self.columns {
      let tableColumn = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(column.id))
      tableColumn.title = column.title
      tableColumn.width = column.width
      tableColumn.minWidth = 40
      table.addTableColumn(tableColumn)
    }
    table.style = .plain
    table.intercellSpacing = NSSize(width: 6, height: 2)
    table.allowsMultipleSelection = true
    table.usesAlternatingRowBackgroundColors = true
    table.dataSource = self
    table.delegate = self
    table.identifier = NSUserInterfaceItemIdentifier("settings-storage-sessions")
    table.setAccessibilityIdentifier("settings-storage-sessions")
    table.setAccessibilityLabel("Recorded sessions")
    table.target = self
    table.doubleAction = #selector(reviewClicked(_:))
    let scroll = NSScrollView()
    scroll.documentView = table
    scroll.hasVerticalScroller = true
    scroll.hasHorizontalScroller = true
    scroll.autohidesScrollers = true
    scroll.borderType = .bezelBorder
    scroll.widthAnchor.constraint(equalToConstant: width).isActive = true
    scroll.heightAnchor.constraint(equalToConstant: 232).isActive = true
    add(scroll, after: 8)

    let actions = NSStackView(views: [revealButton, reviewButton, NSView(), trashButton])
    actions.spacing = 8
    actions.widthAnchor.constraint(equalToConstant: width).isActive = true
    add(actions, after: 6)
    status.isSelectable = true
    add(wrapped(status), after: 4)
  }

  private func add(_ child: NSView, after spacing: CGFloat) {
    view.addArrangedSubview(child)
    view.setCustomSpacing(spacing, after: child)
  }

  private func wrapped(_ label: NSTextField) -> NSTextField {
    label.preferredMaxLayoutWidth = width
    return label
  }

  private static func label(_ text: String, id: String? = nil, color: NSColor = .secondaryLabelColor) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: text)
    label.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
    label.textColor = color
    label.isSelectable = false
    if let id {
      label.identifier = NSUserInterfaceItemIdentifier(id)
      label.setAccessibilityIdentifier(id)
    }
    return label
  }

  // MARK: Scanning

  // Lists the folder again and measures what is not yet known.
  func reload(measuringAgain: Bool = false) {
    scan.cancel()
    let scan = Scan()
    self.scan = scan
    if measuringAgain {
      sizes = [:]
      details = [:]
    }
    let root = self.root, open = openPaths()
    let known = Set(sizes.keys)
    measuring = true
    update()
    queue.async { [weak self] in
      let listing = SessionStorage.list(root: root, open: open)
      let publish = { (change: @escaping (SettingsStoragePane) -> Void) in
        DispatchQueue.main.async {
          guard let self, !scan.cancelled else { return }
          change(self)
        }
      }
      publish { $0.show(listing) }
      // An unfinished session is measured on every pass: it may have grown.
      let pending = listing.sessions.filter { $0.state != .ended || !known.contains($0.folder.path) }
      // What each row says comes first; it is much quicker than the sizes.
      for session in pending {
        if scan.cancelled { return }
        let found = SessionStorage.details(of: session.folder)
        publish { $0.details[session.folder.path] = found; $0.redraw(session.folder) }
      }
      var other = SessionStorage.Size()
      for url in listing.others {
        guard let size = SessionStorage.size(of: url, cancelled: { scan.cancelled }) else { return }
        other.bytes += size.bytes
        other.partial = other.partial || size.partial
      }
      publish { $0.otherSize = other; $0.update() }
      for session in pending {
        guard let size = SessionStorage.size(of: session.folder, cancelled: { scan.cancelled }) else { return }
        publish { $0.sizes[session.folder.path] = size; $0.redraw(session.folder); $0.update() }
      }
      publish { pane in
        pane.measuring = false
        pane.sort()
        pane.update()
      }
    }
  }

  func stop() {
    scan.cancel()
    measuring = false
  }

  private func show(_ listing: SessionStorage.Listing) {
    listed = true
    listProblem = listing.problem
    others = listing.others.filter { !$0.lastPathComponent.hasPrefix(".") }.count
    replaceSessions(listing.sessions)
    update()
  }

  // Rows keep their selection by folder through a new listing or order.
  private func replaceSessions(_ next: [SessionStorage.Session]) {
    let selected = Set(selection.map(\.folder.path))
    sessions = ordered(next)
    table.reloadData()
    table.selectRowIndexes(
      IndexSet(sessions.indices.filter { selected.contains(sessions[$0].folder.path) }), byExtendingSelection: false)
  }

  private func ordered(_ next: [SessionStorage.Session]) -> [SessionStorage.Session] {
    let newest = next.sorted { ($0.started, $0.name) > ($1.started, $1.name) }
    guard largestButton.state == .on else { return newest }
    return newest.sorted { (sizes[$0.folder.path]?.bytes ?? -1) > (sizes[$1.folder.path]?.bytes ?? -1) }
  }

  // Sizes arrive one by one without moving rows; the order follows once all are
  // known, or when asked.
  private func sort() {
    replaceSessions(sessions)
  }

  private func redraw(_ folder: URL) {
    guard let row = sessions.firstIndex(where: { $0.folder.path == folder.path }) else { return }
    table.reloadData(forRowIndexes: [row], columnIndexes: IndexSet(integersIn: 0..<table.numberOfColumns))
  }

  private var selection: [SessionStorage.Session] {
    table.selectedRowIndexes.compactMap { sessions.indices.contains($0) ? sessions[$0] : nil }
  }

  // MARK: Drawing

  private func update() {
    let free = SessionStorage.freeBytes(at: root)
    freeValue.stringValue = free.map(Self.bytes) ?? "Unknown"
    reserveValue.stringValue = SessionStorage.reserveBytes(environment: environment).map { reserve in
      "Capture keeps \(Self.bytes(reserve)) free and names each body it does not store."
        + (free.map { $0 < reserve } ?? false ? " The disk is below that now." : "")
    } ?? "REB_ARTIFACT_DISK_RESERVE_MIB is not a whole number, so capture will not start."

    let measured = sessions.compactMap { sizes[$0.folder.path] }
    let total = measured.reduce(otherSize.bytes) { $0 + $1.bytes }
    let partial = otherSize.partial || measured.contains(where: \.partial)
    if !listed {
      totalValue.stringValue = "Reading…"
    } else if let problem = listProblem {
      totalValue.stringValue = "The sessions folder could not be read: \(problem)"
    } else {
      var text = "\(partial ? "At least " : "")\(Self.bytes(total)) in \(Self.count(sessions.count, "session"))"
      if others > 0 { text += ", including \(Self.count(others, "other item")) not listed" }
      if measuring { text += " (measuring \(measured.count) of \(sessions.count))" }
      totalValue.stringValue = text
    }

    let chosen = selection
    let movable = chosen.filter { $0.state == .ended }
    let kept = chosen.count - movable.count
    revealButton.isEnabled = !chosen.isEmpty
    reviewButton.isEnabled = chosen.count == 1 && chosen[0].state == .ended && chosen[0].hasEvents
    trashButton.isEnabled = !trashing && !movable.isEmpty && movable.allSatisfy { sizes[$0.folder.path] != nil }
    var lines: [String] = []
    if !chosen.isEmpty {
      var line = "\(Self.count(chosen.count, "session")) selected."
      if kept > 0 { line += " \(kept) in use or open cannot be moved to the Trash." }
      lines.append(line)
    } else if listed && sessions.isEmpty && listProblem == nil {
      lines.append("No recorded sessions.")
    }
    if trashing { lines.append("Moving to the Trash…") }
    if !outcome.isEmpty { lines.append(outcome) }
    status.stringValue = lines.joined(separator: "\n")
    status.isHidden = lines.isEmpty
  }

  private static func bytes(_ count: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: count, countStyle: .file)
  }

  private static func count(_ count: Int, _ noun: String) -> String {
    "\(count) \(noun)\(count == 1 ? "" : "s")"
  }

  private static func statusText(_ session: SessionStorage.Session, _ details: SessionStorage.Details?) -> String {
    switch session.state {
    case .inUse: return "In use"
    case .openHere: return "Open here"
    case .unchecked: return "Lock unreadable"
    case .ended:
      if !session.hasEvents { return "Events missing" }
      return details?.ending ?? "…"
    }
  }

  func numberOfRows(in tableView: NSTableView) -> Int { sessions.count }

  func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
    guard let column, sessions.indices.contains(row) else { return nil }
    let session = sessions[row]
    let found = details[session.folder.path]
    let text: String
    switch column.identifier.rawValue {
    case "started": text = Self.date(session.started)
    case "page": text = found.map { $0.page ?? "Not known" } ?? "…"
    case "size": text = sizes[session.folder.path].map { ($0.partial ? "≥ " : "") + Self.bytes($0.bytes) } ?? "…"
    case "mode": text = found?.mode ?? "…"
    default: text = Self.statusText(session, found)
    }
    let cell = tableView.makeView(withIdentifier: column.identifier, owner: self) as? NSTextField ?? {
      let cell = NSTextField(labelWithString: "")
      cell.identifier = column.identifier
      cell.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
      cell.lineBreakMode = column.identifier.rawValue == "page" ? .byTruncatingMiddle : .byTruncatingTail
      cell.alignment = column.identifier.rawValue == "size" ? .right : .natural
      return cell
    }()
    // Captured hosts are shown as plain text only.
    cell.stringValue = text
    cell.toolTip = column.identifier.rawValue == "started"
      ? (session.folder.path as NSString).abbreviatingWithTildeInPath : text
    return cell
  }

  func tableViewSelectionDidChange(_ notification: Notification) {
    update()
  }

  private static func date(_ date: Date) -> String {
    let formatter = DateFormatter()
    let thisYear = Calendar.current.isDate(date, equalTo: Date(), toGranularity: .year)
    formatter.setLocalizedDateFormatFromTemplate(thisYear ? "MMMd jmm" : "yMMMd")
    return formatter.string(from: date)
  }

  // MARK: Actions

  @objc private func sortChosen(_ sender: NSButton) {
    largestButton.state = sender === largestButton ? .on : .off
    newestButton.state = sender === newestButton ? .on : .off
    sort()
    if table.numberOfRows > 0 { table.scrollRowToVisible(0) }
  }

  @objc private func refreshClicked(_ sender: Any?) {
    outcome = ""
    reload(measuringAgain: true)
  }

  @objc private func revealClicked(_ sender: Any?) {
    NSWorkspace.shared.activateFileViewerSelecting(selection.map(\.folder))
  }

  @objc private func reviewClicked(_ sender: Any?) {
    let chosen = selection
    guard chosen.count == 1, chosen[0].state == .ended, chosen[0].hasEvents else { return }
    openForReview(chosen[0].folder)
  }

  @objc private func trashClicked(_ sender: Any?) {
    let movable = selection.filter { $0.state == .ended }
    guard !movable.isEmpty, let window = view.window else { return }
    let measured = movable.compactMap { sizes[$0.folder.path] }
    let size = (measured.contains(where: \.partial) ? "at least " : "") + Self.bytes(measured.reduce(0) { $0 + $1.bytes })
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "Move \(Self.count(movable.count, "session")) (\(size)) to the Trash?"
    alert.informativeText = "The disk space is freed when you empty the Trash."
      + (selection.count > movable.count ? " Sessions in use or open stay where they are." : "")
    alert.addButton(withTitle: "Move to Trash").hasDestructiveAction = true
    alert.addButton(withTitle: "Cancel")
    alert.beginSheetModal(for: window) { [weak self] response in
      if response == .alertFirstButtonReturn { self?.moveToTrash(movable.map(\.folder)) }
    }
  }

  private func moveToTrash(_ folders: [URL]) {
    trashing = true
    outcome = ""
    update()
    // Read after the confirmation, so a session opened meanwhile stays.
    let root = self.root, open = openPaths()
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      let result = SessionStorage.trash(folders, root: root, open: open)
      DispatchQueue.main.async {
        guard let self else { return }
        self.trashing = false
        var lines = ["Moved \(Self.count(result.moved.count, "session")) to the Trash."]
        lines += result.refused.map { "Not moved: \($0.folder.lastPathComponent), because \($0.reason)." }
        self.outcome = lines.joined(separator: "\n")
        self.reload()
      }
    }
  }
}

// Tab reaches the list, and leaves it, as it does every other control here.
private final class SessionTableView: NSTableView {
  override var canBecomeKeyView: Bool { !isHiddenOrHasHiddenAncestor }

  override func keyDown(with event: NSEvent) {
    guard event.keyCode == 48 else { return super.keyDown(with: event) }
    if event.modifierFlags.contains(.shift) {
      window?.selectPreviousKeyView(self)
    } else {
      window?.selectNextKeyView(self)
    }
  }
}
