import Cocoa

// Reviewing an ended session: Open Session, the Open Recent list and the
// session folders, each opening a recorded session folder in the offline
// workspace.

extension OriginTraceApp {
  // Opens an ended session's folder in the offline workspace, asking first
  // about unsaved work in the current document. A running session keeps
  // running; Open Live Workspace returns to it.
  func reviewSession(_ folder: URL) {
    guard let contentHandler, let localApplicationURL else { return }
    guard let session = RecordedSession.at(folder) else {
      presentSessionReviewError(
        "\((folder.path as NSString).abbreviatingWithTildeInPath) holds no event store, so it is not a live session folder.")
      return
    }
    guard !RecordedSession.recording(session.folder) else {
      presentSessionReviewError(
        "This session is still recording. Open Live Workspace shows it while it runs; open it here once it has ended.")
      return
    }
    closeGuard?.replaceDocument(.init(
      question: "Open this session with unsaved or unconfirmed changes?",
      actionTitle: "Open Session"
    ) { [weak self] in
      guard let self else { return }
      self.sessionPanel?.content = .hidden
      // As after Continue Offline, a reopen starts nothing behind the review.
      self.automaticSessionSuppressed = true
      let stores = EvidenceStores.session(session.folder)
      contentHandler.open(stores, backendArguments: self.storedBackendArguments(stores))
      self.load(localApplicationURL)
      self.presentOriginTraceWindow()
    })
  }

  private func presentSessionReviewError(_ message: String) {
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "Origin Trace could not open this session"
    alert.informativeText = message
    if let window { alert.beginSheetModal(for: window) } else { alert.runModal() }
  }

  private var recordedSessionsRoot: URL {
    RecordedSession.root(environment: ProcessInfo.processInfo.environment, originTrace: originTraceSupportURL())
  }

  @objc func openSession(_ sender: Any?) {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.allowsMultipleSelection = false
    panel.canCreateDirectories = false
    panel.directoryURL = recordedSessionsRoot
    panel.prompt = "Open Session"
    panel.message = "Choose a live session folder to open its evidence in the offline workspace."
    let open = { [weak self] (response: NSApplication.ModalResponse) in
      guard response == .OK, let url = panel.url else { return }
      self?.reviewSession(url)
    }
    if let window { panel.beginSheetModal(for: window, completionHandler: open) } else { open(panel.runModal()) }
  }

  @objc private func openRecentSession(_ sender: NSMenuItem) {
    guard let folder = sender.representedObject as? URL else { return }
    reviewSession(folder)
  }

  @objc private func showSessionFolders(_ sender: Any?) {
    try? FileManager.default.createDirectory(
      at: recordedSessionsRoot, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    NSWorkspace.shared.open(recordedSessionsRoot)
  }

  // Open Recent Session lists the newest ended sessions each time it opens.
  func menuNeedsUpdate(_ menu: NSMenu) {
    menu.removeAllItems()
    let sessions = RecordedSession.recent(in: recordedSessionsRoot, limit: 10)
    if sessions.isEmpty {
      menu.addItem(withTitle: "No Ended Sessions", action: nil, keyEquivalent: "").isEnabled = false
    }
    for session in sessions {
      let item = menu.addItem(withTitle: session.title, action: #selector(openRecentSession(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = session.folder
      item.toolTip = (session.folder.path as NSString).abbreviatingWithTildeInPath
    }
    menu.addItem(.separator())
    menu.addItem(withTitle: "Show Session Folders in Finder", action: #selector(showSessionFolders(_:)), keyEquivalent: "")
      .target = self
  }
}
