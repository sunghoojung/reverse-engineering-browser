import Cocoa

// Settings' Browser pane: the profile, Keychain and Brave that sessions use,
// shown only, and the macOS permissions the browser tools need.

// What macOS grants this app. A session Origin Trace starts is judged the same
// way, because its backend is this app's child (native_input/grant.rs). A
// session an agent starts itself is judged on the agent's app, which this app
// cannot ask about.
struct BrowserPermissions: Equatable {
  var accessibility = false
  var screenRecording = false
  // The other program macOS judges this app's requests on, when it is not the
  // app itself: one that was started by a terminal or another app.
  var judgedOn: String?

  static func current() -> BrowserPermissions {
    BrowserPermissions(
      accessibility: AXIsProcessTrusted(), screenRecording: CGPreflightScreenCaptureAccess(),
      judgedOn: responsibleProgram())
  }

  // The lookup grant.rs makes. Without the symbol macOS is taken to judge the app.
  private static func responsibleProgram() -> String? {
    typealias Responsible = @convention(c) (pid_t) -> pid_t
    guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "responsibility_get_pid_responsible_for_pid")
    else { return nil }
    let pid = unsafeBitCast(symbol, to: Responsible.self)(getpid())
    guard pid > 0, pid != getpid() else { return nil }
    return NSRunningApplication(processIdentifier: pid)?.localizedName ?? "the program that started Origin Trace"
  }

  func status(_ granted: Bool) -> String {
    let word = granted ? "Granted" : "Not granted"
    return judgedOn.map { "\(word) to \($0)" } ?? word
  }
}

final class SettingsBrowserPane: SettingsPane {
  private let profileValue = SettingsPane.value(id: "settings-research-profile")
  private let keychainValue = SettingsPane.value(id: "settings-keychain")
  private let braveValue = SettingsPane.value(id: "settings-brave")
  private let accessibilityValue = SettingsPane.value(id: "settings-accessibility")
  private let screenValue = SettingsPane.value(id: "settings-screen-recording")
  private let judgedNote = SettingsPane.label("", id: "settings-permission-judged", color: .labelColor)
  private var accessibilityButton: NSButton!

  init(settings: SettingsWindow) {
    super.init(key: "browser", title: "Browser", symbol: "globe", settings: settings)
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

    section("macOS permissions for browser tools",
      "An agent's browser tools need these to act in a session's browser. Capture itself needs neither.")
    row("Accessibility", accessibilityValue)
    add(Self.label("Lets the tools read the page (snapshot), and click, type and scroll."), after: 4)
    accessibilityButton = button("Open Accessibility Settings…", id: "settings-open-accessibility", action: #selector(openAccessibility(_:)))
    add(accessibilityButton, after: 14)
    row("Screen Recording", screenValue)
    add(Self.label("Lets the screenshot tool photograph the session's browser window."), after: 4)
    add(button("Open Screen Recording Settings…", id: "settings-open-screen-recording", action: #selector(openScreenRecording(_:))), after: 14)
    add(judgedNote, after: 8)
    add(Self.label(
      "These are Origin Trace's own grants, used by sessions Origin Trace starts. A session a coding agent starts "
        + "itself is judged on that agent's app, which Origin Trace cannot check. Quit and reopen Origin Trace after "
        + "changing a grant.", id: "settings-permission-scope"))
  }

  override var firstControl: NSView? { accessibilityButton }

  override func refresh(_ current: SettingsContext) {
    profileValue.stringValue = current.researchProfile
    keychainValue.stringValue = current.systemKeychain
      ? "Used by the session started at launch or reopen, set by REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1"
      : "Not used: sessions use the mock Keychain"
    braveValue.stringValue = current.braveBinary.map {
      "\($0), from REB_BRAVE_BINARY. It is used exactly: a path that is not Brave Browser Development fails the session "
        + "instead of falling back."
    } ?? "Brave Browser Development beside Origin Trace. REB_BRAVE_BINARY, when set, names the one browser to use."
    let permissions = current.permissions
    accessibilityValue.stringValue = permissions.status(permissions.accessibility)
    screenValue.stringValue = permissions.status(permissions.screenRecording)
    judgedNote.stringValue = permissions.judgedOn.map {
      "Origin Trace was started by \($0), so macOS judges it on that program's grants. Open Origin Trace from Finder to grant it on its own."
    } ?? ""
    judgedNote.isHidden = permissions.judgedOn == nil
  }

  @objc private func openAccessibility(_ sender: Any?) { openPrivacy("Privacy_Accessibility") }
  @objc private func openScreenRecording(_ sender: Any?) { openPrivacy("Privacy_ScreenCapture") }

  private func openPrivacy(_ anchor: String) {
    guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(anchor)") else { return }
    if !NSWorkspace.shared.open(url) {
      settings.saveError = "System Settings did not open. Open Privacy & Security in System Settings."
      settings.refresh()
    }
  }
}
