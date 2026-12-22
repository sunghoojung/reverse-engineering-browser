import Cocoa

// The Settings window (SettingsWindow.swift): opening it, the session facts
// it shows, and taking what it saves into this app run.

extension OriginTraceApp {
  @objc func showSettings(_ sender: Any?) {
    openSettings(pane: nil)
  }

  // The workspace's data sharing controls open the pane that has the switch.
  func openSettings(pane: String?) {
    let settings = settingsWindow ?? makeSettingsWindow()
    settingsWindow = settings
    NSApp.activate(ignoringOtherApps: true)
    settings.show(pane: pane)
  }

  private func makeSettingsWindow() -> SettingsWindow {
    let settings = SettingsWindow(
      store: preferences,
      recordings: SettingsRecordings(
        root: RecordedSession.root(
          environment: ProcessInfo.processInfo.environment, originTrace: originTraceSupportURL()),
        openPaths: { [weak self] in self?.openSessionPaths() ?? [] },
        openForReview: { [weak self] folder in
          self?.presentOriginTraceWindow()
          self?.reviewSession(folder)
        })
    ) { [weak self] in self?.settingsContext() ?? SettingsContext() }
    settings.captureChanged = { [weak self] in self?.savedCaptureChanged() }
    settings.sharingChanged = { [weak self] in self?.savedSharingChanged() }
    settings.appearanceChanged = { [weak self] in
      guard let self else { return }
      self.appearance?.apply(self.preferences.settings.appearance)
    }
    return settings
  }

  // The evidence this window shows from files, and an ended live workspace's
  // folder, which Settings never moves to the Trash. A running session holds
  // its own locks.
  private func openSessionPaths() -> [URL] {
    var paths: [URL] = []
    let stored = webView?.url?.scheme == "reb"
    if stored, let stores = contentHandler?.stores {
      paths += [stores.events, stores.trace, stores.signals, stores.artifacts]
    }
    if case .failed(let failure) = liveSessionCoordinator.phase, let folder = failure.sessionDirectory,
      isEndedLiveWorkspace(webView?.url) {
      paths.append(folder)
    }
    return paths
  }

  private func settingsContext() -> SettingsContext {
    let environment = ProcessInfo.processInfo.environment
    let agent = agentBridge?.savedChoices ?? AgentPreferences()
    let provider = agent.provider ?? .claude
    let auth = agent.auth[provider] ?? (provider.supportsKey ? .key : .subscription)
    let profile = LiveSessionOptions.researchProfile(
      environment: environment, originTrace: originTraceSupportURL(), systemKeychain: false)
    return SettingsContext(
      sessionRunning: liveSessionCoordinator.isRunning || (showsExternalSession && webView?.url?.scheme == "http"),
      sessionSharing: sessionSharing.allowed,
      agentDestination: "\(provider.label) (\(provider.vendor)), \(auth == .key ? "API key" : "subscription")"
        + (agent.provider == nil ? ", the agent dock's default" : ""),
      agentLevel: (agent.permission ?? .readOnly).label + (agent.permission == nil ? ", the agent dock's default" : ""),
      researchProfile: (profile.path as NSString).abbreviatingWithTildeInPath,
      systemKeychain: configuredAutomaticSystemKeychain(),
      braveBinary: configuredBraveBinary,
      apiPath: NativeAgentBridge.bundledAPI.path,
      endpointPath: AgentConnection.endpointPath(environment: environment, home: NSHomeDirectory()),
      permissions: .current())
  }

  // Settings saved new capture defaults: the next session starts from them,
  // as the start panel does. Fresh profile is never saved and keeps this
  // run's choice.
  private func savedCaptureChanged() {
    let environment = ProcessInfo.processInfo.environment
    var options = LiveSessionOptions.configured(environment, saved: preferences.savedOptions)
    if LiveSessionOptions.held(environment)["fresh_profile"] == nil { options.freshProfile = selectedOptions.freshProfile }
    selectedOptions = options
    // After a panel choice, Settings is the later choice; before one,
    // REB_AUTOMATIC_CAPTURE_MODE still decides the automatic session.
    selectedCaptureMode = panelChoseMode
      ? (LiveCaptureMode.heldBy(environment) == nil ? preferences.savedMode : .metadata)
      : LiveCaptureMode.configured(environment, saved: preferences.capture.mode)
    sessionPanel?.adoptSavedDefaults(mode: selectedCaptureMode, options: selectedOptions)
  }
}
