import Cocoa

// Live sessions: the automatic session at launch and reopen, the start panel's
// choices, New Live Session, finding the Brave build to run, and the live
// workspace the app opens once the session publishes it.

extension OriginTraceApp {
  // The panel shows a start or failure decision. Nothing starts a session
  // behind it, so a reopen while it is open changes nothing.
  private var liveSessionDecisionOpen: Bool { sessionPanel?.decisionOpen ?? false }

  // Launch, and a reopen that Continue Offline has not suppressed, start a
  // session with this run's choices and no panel. An open decision in the
  // panel refuses it in startAutomaticLiveSession.
  func requestAutomaticLiveSession() {
    guard !liveSessionCoordinator.isRunning else { return }
    // REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1 is the advanced route to the macOS
    // Keychain for these automatic sessions; the panel never offers it.
    startAutomaticLiveSession(
      LiveCaptureContent.resolve(
        environment: ProcessInfo.processInfo.environment, mode: selectedCaptureMode, modeChosen: panelChoseMode),
      options: selectedOptions,
      useSystemKeychain: configuredAutomaticSystemKeychain()
    )
  }

  // Opens the start panel in the window for New Live Session. The choices
  // start from this run's last ones; the panel lists the saved invocation
  // sites the capture arms.
  private func presentLiveSessionSetup() {
    guard !liveSessionCoordinator.isRunning, let sessionPanel else { return }
    presentOriginTraceWindow()
    // An inherited REB_CAPTURE_REQUEST_CONTENT=0 holds Metadata only for the
    // app run (LiveCaptureMode.heldBy), and the panel says so.
    let environment = ProcessInfo.processInfo.environment
    sessionPanel.modeNote = LiveCaptureMode.heldBy(environment) != nil ? LiveCaptureMode.optOutNote : nil
    sessionPanel.options = selectedOptions
    sessionPanel.researchProfile = LiveSessionOptions.researchProfile(
      environment: environment, originTrace: originTraceSupportURL(), systemKeychain: false)
    sessionPanel.content = .choose(mode: selectedCaptureMode)
  }

  // The panel already accepted this choice for the decision on screen; it is
  // checked again because the decision can change before this runs.
  func answerLiveSessionPanel(_ choice: NativeSessionPanel.Choice) {
    guard let sessionPanel else { return }
    switch (choice, sessionPanel.content) {
    // A session the panel starts or retries uses the prompt-free mock
    // Keychain; the page cannot ask for the macOS Keychain.
    case (.start(let mode, let chosen), .choose):
      automaticSessionSuppressed = false
      selectedCaptureMode = mode
      // What the environment holds wins over the panel's choice.
      let options = LiveSessionOptions.configured(ProcessInfo.processInfo.environment, saved: chosen)
      // The pausing debugger and complete recording experiments, with what the
      // latter turned on, hold for this session only, and a Retry of its start;
      // the next panel and any reopen start without them.
      selectedOptions = options.afterStart(previous: selectedOptions)
      panelChoseMode = true
      saveLiveSessionPreferences()
      let content = LiveCaptureContent.resolve(
        environment: ProcessInfo.processInfo.environment, mode: mode, modeChosen: true)
      // Not a decision, so the start below is not refused as one behind it.
      sessionPanel.content = .starting(content)
      startAutomaticLiveSession(content, options: options, useSystemKeychain: false)
    // Exactly the failed start's content switches and options, never a new
    // reading of the environment, so the session is the one the panel names;
    // Start Again after a session that ran drops the pausing debugger and
    // complete recording.
    case (.retry, .failed(let failure, let content)):
      let options = sessionPanel.options.retried(afterStartup: failure.afterStartup)
      // Held before the start, which can fail before it records them: a
      // later Retry must not bring the dropped experiment back.
      sessionPanel.options = options
      sessionPanel.content = .starting(content)
      liveSessionCoordinator.stop()
      startAutomaticLiveSession(content, options: options, useSystemKeychain: false)
    case (.offline, .choose), (.offline, .failed):
      sessionPanel.content = .hidden
      automaticSessionSuppressed = true
      presentOriginTraceWindow()
      leaveEndedLiveWorkspace()
    case (.new, .hidden):
      guard !liveSessionCoordinator.isRunning else { return }
      newLiveSession(nil)
    case (.review(let folder), .failed):
      reviewSession(folder)
    default:
      break
    }
  }

  // The panel's choices become the saved capture defaults, which Settings
  // shows; what the environment holds keeps its saved value.
  private func saveLiveSessionPreferences() {
    do {
      try preferences.saveCapture(mode: selectedCaptureMode, options: selectedOptions)
    } catch {
      // The session still starts with these choices; only the next app run
      // offers the earlier ones.
      NSLog("Origin Trace could not save the start panel choices to %@: %@", preferences.captureURL.path, error.localizedDescription)
    }
    settingsWindow?.refresh()
  }

  private func startAutomaticLiveSession(
    _ content: LiveCaptureContent, options: LiveSessionOptions, useSystemKeychain: Bool
  ) {
    guard !liveSessionCoordinator.isRunning, !liveSessionDecisionOpen else { return }
    guard let braveURL = customBraveApplicationURL(),
      let braveBundle = Bundle(url: braveURL),
      let braveExecutableURL = braveBundle.executableURL
    else {
      presentLiveSessionError(
        .init(
          message: configuredBraveBinary.map {
            "REB_BRAVE_BINARY names \($0), which is not the executable inside a Brave Browser Development app. "
              + "Correct it, or unset it to use the Brave beside Origin Trace."
          } ?? "Origin Trace could not find Brave Browser Development. "
            + "Place it beside Origin Trace or set REB_BRAVE_BINARY.",
          afterStartup: false),
        content: content
      )
      return
    }
    // The panel holds the options of the session starting, so Retry and Start
    // Again repeat them.
    sessionPanel?.options = options
    sessionStarted()
    liveSessionCoordinator.start(
      braveExecutableURL: braveExecutableURL,
      content: content,
      options: options,
      useSystemKeychain: useSystemKeychain,
      ready: { [weak self] liveURL in
        guard let self else { return }
        self.sessionPanel?.content = .hidden
        self.settingsWindow?.refresh()
        guard nativeUIURL(liveURL.absoluteString) != nil else {
          self.presentLiveSessionError(
            .init(message: "Origin Trace received an invalid loopback UI URL.", afterStartup: false),
            content: content
          )
          return
        }
        self.openLiveWorkspace(nil)
      },
      failed: { [weak self] failure in
        self?.settingsWindow?.refresh()
        self?.presentLiveSessionError(failure, content: content)
      }
    )
  }

  private var readyLiveWorkspaceURL: URL? {
    guard case .ready(let published) = liveSessionCoordinator.phase else { return nil }
    return nativeUIURL(published.absoluteString)
  }

  // The workspace of a session that has ended, which can no longer load.
  func isEndedLiveWorkspace(_ url: URL?) -> Bool {
    url != nil && url == liveWorkspaceURL && url != readyLiveWorkspaceURL
  }

  // Shows the running session's workspace, asking first about unsaved work in
  // the current document. After Stay the session keeps running and this menu
  // item opens its workspace later.
  @objc func openLiveWorkspace(_ sender: Any?) {
    guard let url = readyLiveWorkspaceURL, let webView, webView.url != url else { return }
    guard !webView.isLoading else {
      // Ask about the current document once it has loaded.
      openLiveWorkspaceWhenLoaded = true
      return
    }
    closeGuard?.replaceDocument(.init(
      question: "Open the live workspace with unsaved or unconfirmed changes?",
      actionTitle: "Open Live Workspace"
    ) { [weak self] in
      guard let self, self.readyLiveWorkspaceURL == url else { return }
      self.liveWorkspaceURL = url
      self.load(url)
      self.presentOriginTraceWindow()
    })
  }

  func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
    guard menuItem.action == #selector(openLiveWorkspace(_:)) else { return true }
    guard let url = readyLiveWorkspaceURL else { return false }
    return webView?.url != url
  }

  // An ended session's page can no longer load or save anything. Continue
  // Offline replaces it with the offline workspace, asking first when it still
  // holds unsaved work the researcher may want to copy.
  private func leaveEndedLiveWorkspace() {
    guard isEndedLiveWorkspace(webView?.url), let localApplicationURL else { return }
    closeGuard?.replaceDocument(.init(
      question: "Open the offline workspace with unsaved or unconfirmed changes?",
      actionTitle: "Open Offline Workspace"
    ) { [weak self] in
      self?.load(localApplicationURL)
    })
  }

  func configuredAutomaticSystemKeychain() -> Bool {
    ProcessInfo.processInfo.environment["REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN"] == "1"
  }

  // Nothing changes, including a running session, until unsaved work in the
  // current document is settled.
  @objc func newLiveSession(_ sender: Any?) {
    closeGuard?.replaceDocument(.init(
      question: "Start a new live session with unsaved or unconfirmed changes?",
      actionTitle: "Start New Session"
    ) { [weak self] in
      guard let self else { return }
      self.automaticSessionSuppressed = false
      self.liveSessionCoordinator.stop()
      self.sessionPanel?.content = .hidden
      if let contentHandler = self.contentHandler, let configured = self.configuredStores, contentHandler.stores != configured {
        contentHandler.open(configured, backendArguments: self.storedBackendArguments(configured))
      }
      if let localApplicationURL = self.localApplicationURL { self.load(localApplicationURL) }
      self.presentLiveSessionSetup()
    })
  }

  func automaticLiveSessionEnabled() -> Bool {
    if ProcessInfo.processInfo.environment["REB_DISABLE_AUTOMATIC_LIVE_SESSION"] == "1" {
      return false
    }
    let explicitSessionArguments = Set([
      "--store", "--trace-store", "--signal-store", "--artifacts", "--broker-socket",
      "--ui-url", "--demo-evidence",
    ])
    return explicitSessionArguments.isDisjoint(with: CommandLine.arguments)
  }

  var configuredBraveBinary: String? {
    ProcessInfo.processInfo.environment["REB_BRAVE_BINARY"].flatMap { $0.isEmpty ? nil : $0 }
  }

  // An explicit REB_BRAVE_BINARY names the one browser to use, as it does for
  // the launcher: one that is not Brave Browser Development fails the start
  // instead of quietly starting another build found elsewhere.
  private func customBraveApplicationURL() -> URL? {
    if let configuredBinary = configuredBraveBinary {
      let application = URL(fileURLWithPath: configuredBinary).standardizedFileURL
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
      return isCustomBraveApplication(application) ? application : nil
    }

    var candidates: [URL] = []
    let applicationDirectory = Bundle.main.bundleURL.deletingLastPathComponent()
    let siblingApplication = applicationDirectory.appendingPathComponent(
      customBraveApplicationName,
      isDirectory: true
    )
    candidates.append(siblingApplication)

    // Local packaging records the reused output, which may live outside this checkout.
    if let configurationURL = Bundle.main.url(forResource: "BraveBuild", withExtension: "plist"),
      let configuration = NSDictionary(contentsOf: configurationURL),
      let applicationPath = configuration["ApplicationPath"] as? String
    {
      candidates.append(URL(fileURLWithPath: applicationPath, isDirectory: true))
    }

    let repositoryRoot = applicationDirectory.deletingLastPathComponent()
    candidates.append(
      repositoryRoot.appendingPathComponent(
        "browser/worktree/src/out/Component_arm64/\(customBraveApplicationName)",
        isDirectory: true
      )
    )
    candidates.append(
      repositoryRoot.appendingPathComponent(
        "build/releases/staging/\(customBraveApplicationName)",
        isDirectory: true
      )
    )

    for candidate in candidates where isCustomBraveApplication(candidate) {
      return candidate
    }

    guard let registeredApplication = NSWorkspace.shared.urlForApplication(
      withBundleIdentifier: customBraveBundleIdentifier
    ), isCustomBraveApplication(registeredApplication) else {
      return nil
    }
    return registeredApplication
  }

  private func isCustomBraveApplication(_ applicationURL: URL) -> Bool {
    guard applicationURL.pathExtension == "app",
      let bundle = Bundle(url: applicationURL),
      bundle.bundleIdentifier == customBraveBundleIdentifier,
      let executableURL = bundle.executableURL
    else {
      return false
    }
    return FileManager.default.isExecutableFile(atPath: executableURL.path)
  }

  // A failed or ended session is a decision in the start panel over whichever
  // workspace the window shows: Retry or Continue Offline for a failed start,
  // Start Again or Review Session for an ended session.
  func presentLiveSessionError(_ failure: LiveSessionCoordinator.Failure, content: LiveCaptureContent) {
    // No modal any more, so a failure at launch, before the event loop runs,
    // is held by the panel and drawn once the page loads.
    if smokeTest {
      print("SMOKE_LIVE_FAILURE \(failure.message)")
      automaticSessionSuppressed = true
      return
    }
    presentOriginTraceWindow()
    sessionPanel?.content = .failed(failure, content)
  }
}
