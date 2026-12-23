import Darwin
import Foundation

// What Settings' Storage pane knows about the sessions folder: which
// entries are recorded sessions, whether one is in use, how much disk each
// takes, and moving ended ones to the Trash. Nothing here unlinks a file, and
// nothing runs on a timer. Symbolic links inside the sessions folder are never
// followed. Foundation only, so tools/check-session-storage.swift compiles it.
enum SessionStorage {
  // The artifact receiver's reserve when REB_ARTIFACT_DISK_RESERVE_MIB is
  // unset (services/artifact-receiver/README.md, Disk reserve).
  static let defaultReserveBytes: Int64 = 4096 * 1_048_576

  // The locks a session's writers, and the backend's exports and clears, hold
  // on its stores, relative to the session folder.
  static let lockPaths = [
    "events.jsonl.reb-lock-v1", "origin-trace.jsonl.reb-lock-v1", "request-signals.jsonl.reb-lock-v1",
    "artifacts/evidence.reb-lock-v1", "recording/recorder.lock",
  ]

  // How long a new session is left alone without a look at its locks. Its
  // writers take them, without waiting, as they start: a lock probed in that
  // moment would refuse one of them and end the session.
  static let startingSeconds: TimeInterval = 60

  enum State: Equatable {
    case ended
    // A writer holds one of the session's locks.
    case inUse
    // Started within `startingSeconds`, so its locks were not probed.
    case justStarted
    // This app has its stores open.
    case openHere
    // A lock could not be checked, so the session is left alone.
    case unchecked
  }

  struct Session: Equatable {
    let folder: URL
    let started: Date
    let hasEvents: Bool
    var state: State
    var name: String { folder.lastPathComponent }
  }

  struct Listing {
    var sessions: [Session] = []
    // Everything else in the sessions folder: counted in the total size,
    // never listed, offered or touched.
    var others: [URL] = []
    var problem: String?
  }

  // What a session's own files say about it.
  struct Details: Equatable {
    var mode = "Not recorded"
    var ending = "No stop record"
    // The host of the first main-frame request that is not a browser page.
    var page: String?
  }

  struct Size: Equatable {
    var bytes: Int64 = 0
    // Something could not be read, so the session takes at least this much.
    var partial = false
  }

  // MARK: Listing

  // Direct children of `root`. `open` holds the paths this app has open.
  static func list(root: URL, open: [URL], starting: TimeInterval = startingSeconds) -> Listing {
    var listing = Listing()
    let root = root.resolvingSymlinksInPath()
    let names: [String]
    do {
      names = try FileManager.default.contentsOfDirectory(atPath: root.path)
    } catch CocoaError.fileReadNoSuchFile {
      return listing
    } catch {
      listing.problem = error.localizedDescription
      return listing
    }
    let openPaths = open.map { $0.resolvingSymlinksInPath().path }
    for name in names {
      let folder = root.appendingPathComponent(name, isDirectory: true)
      if let session = session(at: folder, openPaths: openPaths, starting: starting) {
        listing.sessions.append(session)
      } else {
        listing.others.append(folder)
      }
    }
    listing.sessions.sort { ($0.started, $0.name) > ($1.started, $1.name) }
    return listing
  }

  // A recorded session is a real folder named with the launcher's session
  // number that holds an event store, or the broker's lock for one whose event
  // store is gone. A folder with neither may be a session still starting.
  private static func session(at folder: URL, openPaths: [String], starting: TimeInterval) -> Session? {
    let name = folder.lastPathComponent
    guard !name.isEmpty, name.utf8.allSatisfy({ (48...57).contains($0) }),
      let status = linkStatus(folder.path), status.st_mode & S_IFMT == S_IFDIR
    else { return nil }
    let isFile = { (path: String) in
      linkStatus(folder.appendingPathComponent(path).path).map { $0.st_mode & S_IFMT == S_IFREG } ?? false
    }
    let hasEvents = isFile("events.jsonl")
    guard hasEvents || isFile("events.jsonl.reb-lock-v1") else { return nil }
    let started = Date(
      timeIntervalSince1970: Double(status.st_birthtimespec.tv_sec) + Double(status.st_birthtimespec.tv_nsec) / 1e9)
    let path = folder.path
    let state: State
    if openPaths.contains(where: { $0 == path || $0.hasPrefix(path + "/") }) {
      state = .openHere
    } else if abs(started.timeIntervalSinceNow) < starting {
      state = .justStarted
    } else {
      let locks = Locks(folder: folder, mode: LOCK_SH)
      locks.release()
      state = locks.state
    }
    return Session(folder: folder, started: started, hasEvents: hasEvents, state: state)
  }

  private static func linkStatus(_ path: String) -> stat? {
    var status = stat()
    return lstat(path, &status) == 0 ? status : nil
  }

  // Takes every lock the session has, without waiting. LOCK_SH finds a writer;
  // LOCK_EX also finds a reader, and holds writers off while a folder moves.
  private struct Locks {
    private var descriptors: [Int32] = []
    private(set) var state = State.ended

    init(folder: URL, mode: Int32) {
      for path in SessionStorage.lockPaths {
        let url = folder.appendingPathComponent(path)
        // A linked store folder is not this session's to probe or move.
        if path.contains("/"), let parent = SessionStorage.linkStatus(url.deletingLastPathComponent().path),
          parent.st_mode & S_IFMT != S_IFDIR {
          state = .unchecked
          return
        }
        let descriptor = Darwin.open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        if descriptor < 0 {
          if errno == ENOENT { continue }
          state = .unchecked
          return
        }
        descriptors.append(descriptor)
        var status = stat()
        guard fstat(descriptor, &status) == 0, status.st_mode & S_IFMT == S_IFREG else {
          state = .unchecked
          return
        }
        if flock(descriptor, mode | LOCK_NB) != 0 {
          state = errno == EWOULDBLOCK ? .inUse : .unchecked
          return
        }
      }
    }

    func release() {
      for descriptor in descriptors {
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
      }
    }
  }

  // MARK: Size and details

  // The disk space `url` takes: allocated blocks, links counted as themselves
  // and a hard-linked file once, on this volume only. Nil when cancelled.
  static func size(of url: URL, cancelled: () -> Bool = { false }) -> Size? {
    var size = Size()
    guard let path = strdup(url.path) else { return Size(partial: true) }
    defer { free(path) }
    var paths: [UnsafeMutablePointer<CChar>?] = [path, nil]
    guard let tree = fts_open(&paths, FTS_PHYSICAL | FTS_XDEV | FTS_NOCHDIR, nil) else { return Size(partial: true) }
    defer { fts_close(tree) }
    var linked = Set<UInt64>()
    var visited = 0
    while let entry = fts_read(tree) {
      visited += 1
      if visited % 256 == 0 && cancelled() { return nil }
      switch Int32(entry.pointee.fts_info) {
      case FTS_DP:
        continue
      case FTS_DNR, FTS_ERR, FTS_NS:
        size.partial = true
        continue
      default:
        guard let status = entry.pointee.fts_statp?.pointee else { continue }
        if status.st_mode & S_IFMT != S_IFDIR && status.st_nlink > 1 && !linked.insert(status.st_ino).inserted {
          continue
        }
        size.bytes += Int64(status.st_blocks) * 512
      }
    }
    return cancelled() ? nil : size
  }

  static func details(of folder: URL) -> Details {
    var details = Details()
    if let configuration = object(folder.appendingPathComponent("capture-configuration-v1.json")) {
      let captures = configuration["captures"] as? [String: Any]
      if configuration["complete_recording"] as? Bool == true {
        details.mode = "Complete recording"
      } else if configuration["light_recording"] as? Bool == true {
        details.mode = "Light recording"
      } else if let content = captures?["request_content"] as? Bool {
        details.mode = content ? "Content" : "Metadata"
      }
    }
    // The recording verifier's verdict, or how the broker and the receiver say
    // they stopped. Neither is the whole completeness verdict, which only the
    // open session computes, so a clean stop is never called complete.
    if let report = object(folder.appendingPathComponent("recording-verification.json"), limit: 16 << 20),
      let complete = report["complete"] as? Bool {
      // A light recording is never `complete`: it holds the inputs alone.
      let whole = complete || report["inputs_only"] as? Bool == true
      details.ending = !whole ? "Recording incomplete"
        : endedMidTask(report, events: folder.appendingPathComponent("events.jsonl")) ? "Page ended mid-task"
        : "Recording complete"
    } else if let broker = object(folder.appendingPathComponent("events.jsonl.broker-stop-v1.json")) {
      let receiver = object(folder.appendingPathComponent("artifacts/receiver-stop-v1.json"))
      let clean = broker["clean"] as? Bool == true && receiver.map { $0["clean"] as? Bool == true } ?? true
      details.ending = clean ? "Stopped cleanly" : "Unclean stop"
    }
    details.page = firstPage(folder.appendingPathComponent("events.jsonl"))
    return details
  }

  // Whether a page of the recording crashed, or was closed while its code ran:
  // its stream ends inside page code, and the browser's end record says that the
  // process exited, not that the session stopped. The event store is searched
  // only when a stream ends so, which is rare.
  private static func endedMidTask(_ report: [String: Any], events: URL) -> Bool {
    let streams = report["streams"] as? [[String: Any]] ?? []
    let inside = Set(streams.filter { $0["ended_in_page_code"] as? Bool == true }.compactMap { $0["process_id"] as? Int })
    guard !inside.isEmpty, let store = try? Data(contentsOf: events, options: .alwaysMapped) else { return false }
    let ended = Data("\"type\":\"capture_stream_end\"".utf8)
    var from = store.startIndex
    while let found = store.range(of: ended, in: from..<store.endIndex) {
      let start = store[..<found.lowerBound].lastIndex(of: 10).map { $0 + 1 } ?? store.startIndex
      let end = store[found.upperBound...].firstIndex(of: 10) ?? store.endIndex
      from = end
      // protocol/capture-completeness-v1.md: the reason at byte 4, 2 for a
      // process that exited, and the process at byte 8, both little endian.
      guard let event = try? JSONSerialization.jsonObject(with: store[start..<end]) as? [String: Any],
        let payload = event["payload"] as? String, let bytes = decodeBytes(payload), bytes.count == 64,
        bytes[4] == 2, bytes[5] == 0
      else { continue }
      if inside.contains(bytes[8..<12].reversed().reduce(0) { $0 << 8 | Int($1) }) { return true }
    }
    return false
  }

  // Reads a regular file of at most `limit` bytes without following a link.
  private static func read(_ url: URL, limit: Int, prefix: Bool = false) -> Data? {
    let descriptor = Darwin.open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    guard descriptor >= 0 else { return nil }
    let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
    var status = stat()
    guard fstat(descriptor, &status) == 0, status.st_mode & S_IFMT == S_IFREG,
      prefix || status.st_size <= limit
    else { return nil }
    return try? handle.read(upToCount: limit)
  }

  private static func object(_ url: URL, limit: Int = 256 * 1024) -> [String: Any]? {
    read(url, limit: limit).flatMap { try? JSONSerialization.jsonObject(with: $0) } as? [String: Any]
  }

  // Looks near the start of the event store only, where a session's first page
  // is; a page first visited later is left unnamed. The first navigation that
  // was answered with HTML names it: a download, or an answer without a page,
  // showed nothing. Without one, the first that is not a download does.
  private static func firstPage(_ events: URL) -> String? {
    guard let data = read(events, limit: 2 << 20, prefix: true) else { return nil }
    let mainFrame = Data("\"resource_type\":0,".utf8), started = Data("\"type\":\"request_started\"".utf8)
    // "text/html" in hex, at the start of a response's payload.
    let answered = Data("\"type\":\"response_started\"".utf8), html = Data("\"payload\":\"746578742f68746d6c".utf8)
    var first: String?
    var hosts: [[String]: String] = [:]
    for line in data.split(separator: 10) {
      let starts = line.range(of: started) != nil
      guard line.range(of: mainFrame) != nil,
        starts || line.range(of: answered) != nil && line.range(of: html) != nil,
        let event = try? JSONSerialization.jsonObject(with: line) as? [String: Any]
      else { continue }
      let request = ["process_id", "browser_context_id_high", "browser_context_id_low", "request_id"]
        .map { "\(event[$0] ?? "")" }
      if !starts {
        if let host = hosts[request] { return host }
        continue
      }
      // Loader kind 2 is a download, which carries the main frame's type.
      guard event["loader_kind"] as? Int != 2, let payload = event["payload"] as? String,
        let text = decodeHex(payload)
      else { continue }
      // "METHOD host"; browser pages such as newtab have no dot.
      let parts = text.split(separator: " ")
      guard parts.count == 2 else { continue }
      let host = String(parts[1])
      guard host.contains(".") || host.hasPrefix("localhost") || host.hasPrefix("[") else { continue }
      hosts[request] = host
      first = first ?? host
    }
    return first
  }

  private static func decodeHex(_ hex: String) -> String? {
    decodeBytes(hex).flatMap { String(bytes: $0, encoding: .utf8) }
  }

  private static func decodeBytes(_ hex: String) -> [UInt8]? {
    let digits = Array(hex.utf8)
    guard digits.count % 2 == 0 else { return nil }
    var bytes: [UInt8] = []
    for index in stride(from: 0, to: digits.count, by: 2) {
      guard let byte = UInt8(String(decoding: digits[index...index + 1], as: UTF8.self), radix: 16) else { return nil }
      bytes.append(byte)
    }
    return bytes
  }

  // MARK: Disk

  // What this user can still write on the volume holding `url`, as the
  // receiver counts it for its reserve.
  static func freeBytes(at url: URL) -> Int64? {
    var url = url
    var volume = statvfs()
    while statvfs(url.path, &volume) != 0 {
      if errno != ENOENT || url.path == "/" { return nil }
      url.deleteLastPathComponent()
    }
    return Int64(volume.f_bavail) * Int64(volume.f_frsize)
  }

  // Nil when the variable holds something the launcher refuses.
  static func reserveBytes(environment: [String: String]) -> Int64? {
    guard let value = environment["REB_ARTIFACT_DISK_RESERVE_MIB"], !value.isEmpty else { return defaultReserveBytes }
    guard value.count <= 10, value.utf8.allSatisfy({ (48...57).contains($0) }), let mib = Int64(value) else { return nil }
    return mib * 1_048_576
  }

  // Binary units, as the start panel, the workspace and the reserve's own
  // variable name them. ByteCountFormatter calls 1,024-based sizes GB too.
  static func sizeText(_ count: Int64) -> String {
    let units = ["KiB", "MiB", "GiB", "TiB"]
    var value = Double(count) / 1024
    guard value >= 1 else { return "\(count) byte\(count == 1 ? "" : "s")" }
    var unit = 0
    while value >= 1023.95, unit < units.count - 1 { value /= 1024; unit += 1 }
    let text = String(format: "%.1f", value)
    return "\(text.hasSuffix(".0") ? String(text.dropLast(2)) : text) \(units[unit])"
  }

  // MARK: Trash

  struct Refusal: Equatable {
    let folder: URL
    let reason: String
  }

  // Why a session is left alone, or nil when it can move to the Trash.
  static func keptReason(_ state: State) -> String? {
    switch state {
    case .ended: return nil
    case .inUse: return "another process is using it"
    case .justStarted: return "it started less than a minute ago"
    case .openHere: return "it is open in Origin Trace"
    case .unchecked: return "its lock could not be checked"
    }
  }

  // Moves each folder to the Trash, checking it again first and holding its
  // locks while it moves. There is no other way to remove a session.
  static func trash(
    _ folders: [URL], root: URL, open: [URL], starting: TimeInterval = startingSeconds,
    move: (URL) throws -> Void = { try FileManager.default.trashItem(at: $0, resultingItemURL: nil) }
  ) -> (moved: [URL], refused: [Refusal]) {
    var moved: [URL] = []
    var refused: [Refusal] = []
    let root = root.resolvingSymlinksInPath()
    let openPaths = open.map { $0.resolvingSymlinksInPath().path }
    for folder in folders {
      guard folder.deletingLastPathComponent().path == root.path,
        let current = session(at: folder, openPaths: openPaths, starting: starting)
      else {
        refused.append(Refusal(folder: folder, reason: "it is no longer a session folder here"))
        continue
      }
      if let reason = keptReason(current.state) {
        refused.append(Refusal(folder: folder, reason: reason))
        continue
      }
      let locks = Locks(folder: current.folder, mode: LOCK_EX)
      defer { locks.release() }
      if let reason = keptReason(locks.state) {
        refused.append(Refusal(folder: folder, reason: reason))
        continue
      }
      do {
        try move(current.folder)
        moved.append(folder)
      } catch {
        refused.append(Refusal(folder: folder, reason: error.localizedDescription))
      }
    }
    return (moved, refused)
  }
}
