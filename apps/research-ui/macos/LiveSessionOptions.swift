import Foundation

// The start panel's session options beyond the capture mode: the browser
// profile and the native switches the launcher otherwise reads only from the
// environment (scripts/run-live-session.sh). The page sends them as one
// `options` object of booleans, checked here; native turns them into launcher
// switches. A switch whose categories the mask lacks stays off, as the defaults
// always have, instead of failing the launch.
struct LiveSessionOptions: Equatable {
  // A new, empty browser profile for one session instead of the persistent
  // research profile.
  var freshProfile = false
  // Shields' filter lists, from the prepared folder named default
  // (docs/development/brave-filter-lists.md). Off unless chosen, and like Fresh
  // profile a choice for this app run: they change what the pages load.
  var shieldsLists = false
  var requestStacks = true
  // Promise registration stacks, off by default for their cost; they need
  // request stacks (protocol/native-network-v3.md, Promise registrations).
  var promiseStacks = false
  // Wasm br_table and call_indirect sampling. It forces Liftoff-only
  // compilation, so a researcher timing a Wasm-heavy page can turn it off.
  var wasmDispatch = true
  // Every br_table, call_indirect and execution record the Wasm filters
  // admit, with no per-second window or per-function count
  // (protocol/native-wasm-dispatch-v1.md). It needs Wasm dispatch.
  var wasmEveryRecord = false
  var ignoreDebuggerStatements = true
  // The pausing debugger experiment (protocol/native-debugger-pause-v1.md):
  // off unless chosen, for this session only. It arms nothing by itself; a
  // document is allowed later in the Sources debugger or by an agent.
  var nativeDebugger = false
  // Complete recording (SAFETY.md): the experiment that keeps request content,
  // request stacks and every step, and lets the page wait for room. It samples
  // Wasm dispatch only when Every Wasm record asks. Off unless chosen, for this session only, like the pausing
  // debugger: never saved, never read from the app's environment, and dropped
  // by Start Again. It needs Content capture and the options it implies.
  var completeRecording = false
  // Light recording (SAFETY.md): the experiment that keeps request content and
  // what comes into the page's code from outside, and none of its steps, which
  // a replay adds later. It takes no Wasm samples, and never runs beside a
  // complete recording. Held for one session in the same way.
  var lightRecording = false
  // Content-mode capture: a Metadata session records neither.
  var canvasImages = true
  var invocationDigests = true
  // Permission only: arming a document-start Console script stays a separate
  // confirmed action in a live Console connection.
  var documentStart = true
  // Browser-internal pages and extension workers are counted, not recorded,
  // unless these are on (protocol/native-network-v3.md).
  var browserInternal = false
  var extensionTraffic = false

  static let defaults = LiveSessionOptions()

  struct Refusal: Error, Equatable {
    let message: String
  }

  // The page's names, in the order the panel lists them, with the field each
  // one sets, the environment switch that holds it, and the name the start
  // panel and Settings both show (session_panel.js, SettingsWindow.swift).
  // The pausing debugger has no switch: an inherited REB_NATIVE_DEBUGGER would
  // turn the experiment on for the automatic launch with no panel on screen
  // (SAFETY.md), so only the panel turns it on, for one session. The two
  // recordings are held the same way for the same reason
  // (REB_LIGHT_RECORDING, REB_COMPLETE_RECORDING).
  private static let fields: [(key: String, path: WritableKeyPath<LiveSessionOptions, Bool>, seed: String?, title: String)] = [
    ("fresh_profile", \.freshProfile, "REB_FRESH_PROFILE", "Fresh profile"),
    ("shields_lists", \.shieldsLists, nil, "Shields filter lists"),
    ("request_stacks", \.requestStacks, "REB_NATIVE_REQUEST_STACKS", "Request stacks"),
    ("promise_stacks", \.promiseStacks, "REB_NATIVE_PROMISE_STACKS", "Promise stacks"),
    ("wasm_dispatch", \.wasmDispatch, "REB_NATIVE_WASM_DISPATCH", "Wasm dispatch sampling"),
    ("wasm_every_record", \.wasmEveryRecord, "REB_NATIVE_WASM_EVERY_RECORD", "Every Wasm record"),
    ("ignore_debugger_statements", \.ignoreDebuggerStatements, "REB_NATIVE_QUIET_MODE", "Ignore debugger statements"),
    ("native_debugger", \.nativeDebugger, nil, "Pausing debugger (experiment)"),
    ("light_recording", \.lightRecording, nil, "Light recording (experiment)"),
    ("complete_recording", \.completeRecording, nil, "Complete recording (experiment)"),
    ("canvas_images", \.canvasImages, "REB_CAPTURE_CANVAS_IMAGES", "Canvas images"),
    ("invocation_digests", \.invocationDigests, "REB_NATIVE_JS_INVOCATION_DIGESTS", "Record settled-value digests"),
    ("document_start", \.documentStart, "REB_CONSOLE_DOCUMENT_START", "Allow document-start Console scripts"),
    ("browser_internal", \.browserInternal, "REB_CAPTURE_BROWSER_INTERNAL", "Browser-internal traffic"),
    ("extension_traffic", \.extensionTraffic, "REB_CAPTURE_EXTENSION_TRAFFIC", "Extension traffic"),
  ]
  static let keys = fields.map(\.key)

  // An option that needs another one on: turning it on turns that one on, and
  // turning that one off turns it off, in the start panel and in Settings.
  static let needs = ["promise_stacks": "request_stacks", "wasm_every_record": "wasm_dispatch"]

  // What each saved option does, in the start panel's own words
  // (session_panel.js), which tools/check-session-panel.mjs compares.
  static let details: [String: String] = [
    "request_stacks": "Record the JavaScript stack that started each request.",
    "promise_stacks": "Also record where each promise a request awaited was created. Slower; turns on request stacks.",
    "wasm_dispatch": "Sample br_table and call_indirect targets. Wasm then compiles with Liftoff only, so Wasm-heavy "
      + "pages run slower.",
    "wasm_every_record": "Keep every br_table, call_indirect and execution record instead of up to 1024 a second. A hot loop "
      + "can write millions; turns on Wasm dispatch sampling.",
    "ignore_debugger_statements": "Pages cannot pause the browser with a debugger statement.",
    "canvas_images": "Keep the pixels a page reads back from a canvas.",
    "invocation_digests": "SHA-256 digests of the string and byte results of tracked calls. They can confirm a known value, so "
      + "they are sensitive capture.",
    "document_start": "A live Console may arm a script that runs before page scripts, after you confirm it there.",
    "browser_internal": "Record requests of browser pages such as brave://settings and DevTools. Otherwise they are counted, "
      + "not recorded.",
    "extension_traffic": "Record requests of extension workers. Otherwise they are counted, not recorded.",
  ]

  // What Settings lists for each saved option: its name and its switch.
  static var savedDescriptors: [(key: String, title: String, variable: String)] {
    savedFields.compactMap { field in field.seed.map { (field.key, field.title, $0) } }
  }

  // An explicit 0 or 1 in the app's environment holds that option for every
  // session of the app run, above the start panel's choice and the saved one
  // (Preferences.swift has the whole order). Any other value holds nothing.
  static func held(_ environment: [String: String]) -> [String: (variable: String, value: Bool)] {
    var held: [String: (variable: String, value: Bool)] = [:]
    for field in fields {
      guard let seed = field.seed else { continue }
      switch environment[seed] {
      case "1": held[field.key] = (seed, true)
      case "0": held[field.key] = (seed, false)
      default: break
      }
    }
    return held
  }

  // A switch narrower than an option, held the same way: an explicit
  // REB_NATIVE_WASM_CALL_INDIRECT=0 turns off call_indirect sampling only,
  // under Wasm dispatch sampling, for every session of the app run
  // (LiveSessionCoordinator.captureDefaults). It has no saved setting of its
  // own; Settings names it beside that option. Any other value holds nothing,
  // because Wasm dispatch off turns call_indirect sampling off with it.
  static let callIndirectVariable = "REB_NATIVE_WASM_CALL_INDIRECT"

  static func callIndirectHeldOff(_ environment: [String: String]) -> Bool {
    environment[callIndirectVariable] == "0"
  }

  // What a session starts with: `saved`, which is the start panel's choice for
  // the session it starts, else the saved choices, else the defaults, with
  // each option the environment holds in its place.
  static func configured(_ environment: [String: String], saved: LiveSessionOptions? = nil) -> LiveSessionOptions {
    var options = saved ?? defaults
    for (key, hold) in held(environment) {
      options.set(key, hold.value)
    }
    return options
  }

  func value(_ key: String) -> Bool? {
    Self.fields.first { $0.key == key }.map { self[keyPath: $0.path] }
  }

  mutating func set(_ key: String, _ value: Bool) {
    guard let field = Self.fields.first(where: { $0.key == key }) else { return }
    self[keyPath: field.path] = value
  }

  // What to save from a session's options: an option the environment holds
  // keeps the value saved before, so a launch setting decides only its own
  // app run and never becomes the researcher's saved choice.
  func keepingSaved(_ saved: LiveSessionOptions?, environment: [String: String]) -> LiveSessionOptions {
    var stored = self
    let previous = saved ?? Self.defaults
    for key in Self.held(environment).keys {
      if let value = previous.value(key) { stored.set(key, value) }
    }
    return stored
  }

  // A start message's options: exactly the known names, each true or false.
  // JSON numbers and booleans both arrive as NSNumber, so a number is never
  // read as a choice.
  static func parse(_ value: Any?) -> Result<LiveSessionOptions, Refusal> {
    guard let object = value as? [String: Any], Set(object.keys) == Set(keys) else {
      return .failure(Refusal(message: "The start panel must name every session option."))
    }
    var options = defaults
    for field in fields {
      guard let number = object[field.key] as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else {
        return .failure(Refusal(message: "Each session option must be on or off."))
      }
      options[keyPath: field.path] = number.boolValue
    }
    // Complete recording keeps these, so a start that turns one off names a
    // recording it could not be.
    if options.completeRecording, !options.requestStacks {
      return .failure(Refusal(message: "Complete recording keeps request stacks, so they cannot be off."))
    }
    if options.completeRecording, options.lightRecording {
      return .failure(Refusal(message: "Light and complete recording are two recordings of one session. Choose one."))
    }
    if options.lightRecording, options.wasmDispatch || options.wasmEveryRecord {
      return .failure(Refusal(message: "Light recording takes no Wasm samples, so Wasm dispatch sampling cannot be on."))
    }
    return .success(options)
  }

  // What the page draws: each value with its default, and whether the
  // environment holds it, which the panel shows without naming the switch.
  var panelState: [String: Any] { panelState(held: []) }

  // `saved` false marks a choice that is not saved (Fresh profile, the filter
  // lists, the experiments), which an open panel keeps when Settings sends new
  // defaults.
  func panelState(held: Set<String>) -> [String: Any] {
    let saved = Set(Self.savedFields.map(\.key))
    return Dictionary(uniqueKeysWithValues: Self.fields.map {
      ($0.key, [
        "value": self[keyPath: $0.path], "default": Self.defaults[keyPath: $0.path], "held": held.contains($0.key),
        "saved": saved.contains($0.key),
      ] as [String: Any])
    })
  }

  // What complete recording keeps on, whatever was chosen for them
  // (session_panel.js).
  private static let impliedByComplete = ["request_stacks"]
  // Under a recording the Wasm switches say whether to sample beside it, and
  // the panel sends them off when nothing asked, so neither is a choice about
  // later sessions.
  private static let samplers = ["wasm_dispatch", "wasm_every_record"]

  // What a start leaves as the choice for later sessions. The pausing debugger
  // and the recordings hold for that session only, and so does what a
  // recording turned on or off: `previous` still says what was chosen.
  func afterStart(previous: LiveSessionOptions) -> LiveSessionOptions {
    var kept = self
    let heldForRecording = completeRecording ? Self.impliedByComplete + Self.samplers : lightRecording ? Self.samplers : []
    for key in heldForRecording {
      if let value = previous.value(key) { kept.set(key, value) }
    }
    kept.nativeDebugger = false
    kept.completeRecording = false
    kept.lightRecording = false
    return kept
  }

  // A Retry repeats a start that never ran, so it keeps every choice. Start
  // Again after a session that ran starts a new one, and the pausing debugger
  // and recording experiments hold only for the session they were chosen for.
  func retried(afterStartup: Bool) -> LiveSessionOptions {
    var options = self
    if afterStartup {
      options.nativeDebugger = false
      options.completeRecording = false
      options.lightRecording = false
    }
    return options
  }

  // Fresh profile and the filter lists are choices for this app run and the
  // experiments for one session, so none is saved. Saved, the first would start
  // every later run's automatic session signed out, and the others would block
  // scripts or turn an experiment on with no panel on screen to show it was
  // chosen (SAFETY.md).
  private static let savedFields = fields.filter {
    !["fresh_profile", "shields_lists", "native_debugger", "light_recording", "complete_recording"].contains($0.key)
  }

  var stored: [String: Bool] {
    Dictionary(uniqueKeysWithValues: Self.savedFields.map { ($0.key, self[keyPath: $0.path]) })
  }

  // A saved record: a known name with a boolean value is taken, anything else
  // keeps its default, so a file from another version still loads.
  init(stored: [String: Any]) {
    for field in Self.savedFields {
      if let number = stored[field.key] as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() {
        self[keyPath: field.path] = number.boolValue
      }
    }
  }

  init() {}

  // The launcher switches for these choices, other than the two content
  // switches (canvas images and invocation digests), which need the mode and
  // the armed sites and are set by LiveSessionCoordinator.captureDefaults.
  // `mask` is the session's category mask. Each value replaces any inherited
  // one, so the session is what the panel names.
  func launcherEnvironment(mask: UInt32) -> [String: String] {
    let allows = { (required: UInt32) in mask & required == required }
    let on = { (value: Bool) in value ? "1" : "0" }
    // Request stacks need Network (256) and Artifact (1024). A Brave that
    // predates the flag drops it with a launch log line, since the panel
    // cannot change the browser.
    // Complete recording turns on what it keeps whatever the mask holds, so the
    // launcher refuses a mask that lacks those categories instead of starting a
    // lesser recording, and its request stacks are strict: a Brave without them
    // refuses the start.
    let stacks = (requestStacks && allows(1280)) || completeRecording
    // Wasm dispatch needs VM (512) and Artifact (1024). A complete recording
    // holds every branch, so there only "Every Wasm record" asks for samples,
    // and a light one takes none, which the launcher checks.
    let wasm = completeRecording ? wasmEveryRecord : !lightRecording && wasmDispatch && allows(1536)
    let everyRecord = wasm && wasmEveryRecord
    var switches = [
      "REB_FRESH_PROFILE": on(freshProfile),
      "REB_NATIVE_REQUEST_STACKS": on(stacks),
      "REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED": completeRecording ? "0" : "1",
      "REB_NATIVE_PROMISE_STACKS": on(stacks && promiseStacks),
      "REB_NATIVE_WASM_DISPATCH": on(wasm),
      "REB_NATIVE_WASM_CALL_INDIRECT": on(wasm),
      "REB_NATIVE_WASM_EVERY_RECORD": on(everyRecord),
      "REB_NATIVE_QUIET_MODE": on(ignoreDebuggerStatements),
      "REB_NATIVE_DEBUGGER": on(nativeDebugger),
      "REB_COMPLETE_RECORDING": on(completeRecording),
      "REB_LIGHT_RECORDING": on(lightRecording),
      "REB_CONSOLE_DOCUMENT_START": on(documentStart),
      "REB_CAPTURE_BROWSER_INTERNAL": on(browserInternal),
      "REB_CAPTURE_EXTENSION_TRAFFIC": on(extensionTraffic),
    ]
    // Every record takes no per-function or per-site count, which the
    // launcher refuses together with it, so the panel's choice clears any
    // inherited one.
    if everyRecord {
      switches["REB_NATIVE_WASM_SAMPLES_PER_FUNCTION"] = ""
      switches["REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE"] = ""
    }
    // Nor does a light recording take any inherited choice of what to sample.
    if lightRecording {
      for name in [
        "SAMPLES_PER_FUNCTION", "SAMPLES_PER_INDIRECT_SITE", "FUNCTION_ALLOW", "FUNCTION_DENY", "MODULE_ALLOWLIST",
      ] {
        switches["REB_NATIVE_WASM_\(name)"] = ""
      }
    }
    return switches
  }

  // Where the launcher keeps the persistent research profiles for app
  // sessions: one per Keychain mode, because cookies encrypted under one
  // cannot be read under the other. An explicit REB_RESEARCH_PROFILE_ROOT
  // wins, as it does for the launcher.
  static func researchProfileRoot(environment: [String: String], originTrace: URL) -> URL {
    if let path = environment["REB_RESEARCH_PROFILE_ROOT"], !path.isEmpty {
      return URL(fileURLWithPath: path, isDirectory: true).standardizedFileURL
    }
    return originTrace.appendingPathComponent("research-profiles", isDirectory: true)
  }

  static func researchProfile(environment: [String: String], originTrace: URL, systemKeychain: Bool) -> URL {
    researchProfileRoot(environment: environment, originTrace: originTrace)
      .appendingPathComponent(systemKeychain ? "system-keychain" : "default", isDirectory: true)
  }
}

// The capture defaults, saved for the next app run: the capture mode and the
// session options other than Fresh profile. The start panel saves its choices
// here when it starts a session, and Settings edits the same values
// (PreferencesStore). A file the app cannot read is ignored, the panel starts
// from the environment and the defaults instead, and Settings says why.
struct LiveSessionPreferences: Equatable {
  var mode: LiveCaptureMode?
  var options: LiveSessionOptions?

  static let fileName = "live-session-preferences-v1.json"

  // An explicit REB_LIVE_SESSION_PREFERENCES wins, as for the other app stores.
  static func storeURL(environment: [String: String], applicationSupport: URL) -> URL {
    if let path = environment["REB_LIVE_SESSION_PREFERENCES"], !path.isEmpty {
      return URL(fileURLWithPath: path).standardizedFileURL
    }
    return applicationSupport.appendingPathComponent(fileName)
  }

  static func load(_ url: URL) -> LiveSessionPreferences { read(url).preferences }

  // The saved choices and, when the file exists but cannot be used as it is,
  // what is wrong with it, which Settings shows. A value it cannot use keeps
  // its default; a file it cannot read at all leaves every default.
  static func read(_ url: URL) -> (preferences: LiveSessionPreferences, problem: String?) {
    let (found, problem) = PreferenceFile.object(at: url)
    guard let object = found else { return (LiveSessionPreferences(), problem) }
    var problems: [String] = []
    var mode: LiveCaptureMode?
    if let raw = object["mode"] {
      mode = (raw as? String).flatMap(LiveCaptureMode.init(rawValue:))
      if mode == nil { problems.append("its capture mode is not content or metadata") }
    }
    var options: LiveSessionOptions?
    if let raw = object["options"] {
      if let stored = raw as? [String: Any] {
        options = LiveSessionOptions(stored: stored)
        let unusable = LiveSessionOptions.savedDescriptors.map(\.key).filter {
          stored[$0] != nil && !PreferenceFile.isBoolean(stored[$0])
        }
        if !unusable.isEmpty { problems.append("\(unusable.joined(separator: ", ")) is not true or false") }
      } else {
        problems.append("its options are not a list of names")
      }
    }
    return (LiveSessionPreferences(mode: mode, options: options), problems.isEmpty ? nil : problems.joined(separator: "; "))
  }

  func write(to url: URL) throws {
    var object: [String: Any] = ["version": 1]
    if let mode { object["mode"] = mode.rawValue }
    if let options { object["options"] = options.stored }
    try InvocationSiteSet.writePrivate(
      try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), to: url)
  }
}
