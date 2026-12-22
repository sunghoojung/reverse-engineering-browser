import Foundation

// The settings Origin Trace keeps for later app runs, which the Settings
// window (SettingsWindow.swift) shows and edits. Foundation only, so it
// compiles into tools/check-live-session-failure.swift.
//
// Two small versioned files under Application Support/Origin Trace, both
// user-only (0600, written atomically) and holding no key, token or captured
// value:
// - live-session-preferences-v1.json (LiveSessionPreferences): the capture
//   defaults, the capture mode and the session options other than Fresh
//   profile. The start panel saves its choices here when it starts a session,
//   and Settings edits the same values, so the two never disagree.
// - settings-v1.json (SavedSettings): data sharing, and the appearance when it
//   is not Dark. Provider keys stay in the
//   macOS Keychain (AgentKeychain); the agent dock's provider and level stay
//   in agent-preferences-v1.json (AgentPreferences), which Settings only shows.
//
// Precedence, for each value a session starts with:
//   1. An explicit environment variable the app was opened with, such as
//      REB_NATIVE_QUIET_MODE=0. It holds its setting for every session of
//      that app run; the start panel and Settings show it held and cannot
//      change it, and it is never saved.
//   2. The start panel's choice, for the session the panel starts.
//   3. The saved setting: Settings, or the start panel's last Start.
//   4. The built-in default (LiveSessionOptions.defaults, Content mode, data
//      sharing off).
// REB_AUTOMATIC_CAPTURE_MODE is the one switch with a narrower reach: as its
// name says, it decides the automatic session at launch and reopen, and the
// start panel only preselects it, so Metadata only stays one choice away in
// every panel (SAFETY.md, Sensitive capture). REB_CAPTURE_REQUEST_CONTENT=0
// holds Metadata only everywhere. Data sharing has no environment variable
// and no start-panel option: only Settings turns it on.
//
// A file that exists but cannot be used falls back to the defaults, and
// Settings says which file and why. A change saved while a session runs
// applies when the next session starts, with one exception: turning data
// sharing off applies at once (SessionSharing).

// Reads one preference file's JSON object, saying what is wrong with a file
// that exists but cannot be used. A missing file is no problem.
enum PreferenceFile {
  static func object(at url: URL) -> (object: [String: Any]?, problem: String?) {
    guard FileManager.default.fileExists(atPath: url.path) else { return (nil, nil) }
    guard let data = try? Data(contentsOf: url) else { return (nil, "it could not be read") }
    guard let value = try? JSONSerialization.jsonObject(with: data), let object = value as? [String: Any] else {
      return (nil, "it is not a JSON object")
    }
    guard let version = object["version"] as? NSNumber, !isBoolean(version), version.doubleValue == 1 else {
      return (nil, "it is not version 1")
    }
    return (object, nil)
  }

  // JSON numbers and booleans both arrive as NSNumber, so a number is never
  // read as a choice.
  static func isBoolean(_ value: Any?) -> Bool {
    guard let number = value as? NSNumber else { return false }
    return CFGetTypeID(number) == CFBooleanGetTypeID()
  }
}

// The app's colors: Settings' Appearance pane and the sidebar's button.
enum AppearanceChoice: String, CaseIterable {
  case system, light, dark

  var title: String { rawValue.capitalized }
}

// What only Settings sets, and the appearance.
struct SavedSettings: Equatable {
  // Whether captured evidence may leave this Mac: the in-app agent's model
  // provider is the only destination the app controls. Off by default, as
  // SAFETY.md keeps evidence on the machine.
  var dataSharing = false
  // Dark unless chosen, as before the setting existed; only a choice is written.
  var appearance = AppearanceChoice.dark

  static let fileName = "settings-v1.json"

  // An explicit REB_SETTINGS_STORE wins, as for the other app stores.
  static func storeURL(environment: [String: String], applicationSupport: URL) -> URL {
    if let path = environment["REB_SETTINGS_STORE"], !path.isEmpty {
      return URL(fileURLWithPath: path).standardizedFileURL
    }
    return applicationSupport.appendingPathComponent(fileName)
  }

  // Anything but a version 1 file whose data_sharing, when present, is true
  // or false keeps sharing off and names the problem.
  static func read(_ url: URL) -> (settings: SavedSettings, problem: String?) {
    let (found, problem) = PreferenceFile.object(at: url)
    guard let object = found else { return (SavedSettings(), problem) }
    let appearance = (object["appearance"] as? String).flatMap(AppearanceChoice.init) ?? .dark
    guard let raw = object["data_sharing"] else { return (SavedSettings(appearance: appearance), nil) }
    guard PreferenceFile.isBoolean(raw), let number = raw as? NSNumber else {
      return (SavedSettings(appearance: appearance), "its data_sharing is not true or false")
    }
    return (SavedSettings(dataSharing: number.boolValue, appearance: appearance), nil)
  }

  // Why a saved appearance cannot be used; it does not affect data sharing.
  static func appearanceProblem(_ url: URL) -> String? {
    guard let raw = PreferenceFile.object(at: url).object?["appearance"] else { return nil }
    return (raw as? String).flatMap(AppearanceChoice.init) == nil ? "its appearance is not system, light or dark" : nil
  }

  // What Settings adds when a sharing change could not be written. The change
  // holds for this app run, but the next launch reads the file as it is, so
  // a failed off says that launch shares again.
  static func unsavedNote(chosen on: Bool, file url: URL) -> String {
    let next = read(url).settings.dataSharing
    if !on && next {
      return "Data sharing is off for the rest of this app run, but the file still has it on: the next launch shares again."
    }
    if on && !next {
      return "Data sharing applies from the next session of this app run only: the next launch starts with it off."
    }
    return "The change holds for this app run."
  }

  func write(to url: URL) throws {
    var object: [String: Any] = ["version": 1, "data_sharing": dataSharing]
    if appearance != .dark { object["appearance"] = appearance.rawValue }
    try InvocationSiteSet.writePrivate(
      try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), to: url)
  }
}

extension LiveCaptureMode {
  // The switch that holds Metadata only for every session of this app run,
  // or nil. REB_AUTOMATIC_CAPTURE_MODE is not one: it decides the automatic
  // session only (Preferences.swift, Precedence).
  static func heldBy(_ environment: [String: String]) -> String? {
    requestContentOptedOut(environment) ? "REB_CAPTURE_REQUEST_CONTENT" : nil
  }

  // The explicit automatic-session mode, as the launcher reads it, or nil.
  static func automatic(_ environment: [String: String]) -> (value: String, mode: LiveCaptureMode)? {
    guard let value = environment["REB_AUTOMATIC_CAPTURE_MODE"], !value.isEmpty else { return nil }
    return (value, LiveCaptureMode(rawValue: value) ?? .metadata)
  }
}

// Whether the running session may send captured evidence off this Mac. Each
// session takes the saved setting when it starts and keeps it, so turning
// sharing on applies from the next session. Turning it off applies at once,
// so a researcher who stops sharing never waits for a session to end.
struct SessionSharing: Equatable {
  private(set) var allowed = false

  mutating func sessionStarted(saved: Bool) {
    allowed = saved
  }

  // True when this change took sharing away from the running session.
  @discardableResult
  mutating func savedChanged(to saved: Bool) -> Bool {
    guard !saved, allowed else { return false }
    allowed = false
    return true
  }
}

// The two files, read once per app run and written on each change. Main
// thread only: the app delegate, the start panel and Settings use it.
final class PreferencesStore {
  let environment: [String: String]
  let captureURL: URL
  let settingsURL: URL
  private(set) var capture: LiveSessionPreferences
  private(set) var captureProblem: String?
  private(set) var settings: SavedSettings
  private(set) var settingsProblem: String?
  private(set) var appearanceProblem: String?
  private(set) var appearanceSaveError: String?

  init(environment: [String: String], applicationSupport: URL) {
    self.environment = environment
    captureURL = LiveSessionPreferences.storeURL(environment: environment, applicationSupport: applicationSupport)
    settingsURL = SavedSettings.storeURL(environment: environment, applicationSupport: applicationSupport)
    (capture, captureProblem) = LiveSessionPreferences.read(captureURL)
    (settings, settingsProblem) = SavedSettings.read(settingsURL)
    appearanceProblem = SavedSettings.appearanceProblem(settingsURL)
  }

  var savedMode: LiveCaptureMode { capture.mode ?? .content }
  var savedOptions: LiveSessionOptions { capture.options ?? .defaults }

  // Saves a session's mode and options as the capture defaults. What the
  // environment holds keeps its saved value: a launch setting decides only its
  // own app run. Fresh profile is never saved. A choice that cannot be written
  // still holds for this app run, and the error says why.
  func saveCapture(mode: LiveCaptureMode, options: LiveSessionOptions) throws {
    var stored = options.keepingSaved(capture.options, environment: environment)
    stored.freshProfile = false
    let next = LiveSessionPreferences(
      mode: LiveCaptureMode.heldBy(environment) == nil ? mode : capture.mode, options: stored)
    guard next != capture || captureProblem != nil else { return }
    capture = next
    try next.write(to: captureURL)
    captureProblem = nil
  }

  // Off always applies, written or not; the error says why it was not kept.
  func saveDataSharing(_ on: Bool) throws {
    var next = settings
    next.dataSharing = on
    guard next != settings || settingsProblem != nil else { return }
    settings = next
    try write()
  }

  // The choice applies at once, written or not; appearanceSaveError says why
  // it was not kept.
  func saveAppearance(_ choice: AppearanceChoice) {
    var next = settings
    next.appearance = choice
    guard next != settings || appearanceProblem != nil else { return }
    settings = next
    do {
      try write()
      appearanceSaveError = nil
    } catch {
      appearanceSaveError = "Origin Trace could not save \((settingsURL.path as NSString).abbreviatingWithTildeInPath): "
        + "\(error.localizedDescription). The appearance holds for this app run."
    }
  }

  private func write() throws {
    try settings.write(to: settingsURL)
    settingsProblem = nil
    appearanceProblem = nil
  }
}
