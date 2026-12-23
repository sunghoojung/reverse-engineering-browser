import Darwin
import Foundation

// Runs the production SessionStorage.swift against made-up session folders.
// Trash is replaced by a move into the temporary directory, so nothing reaches
// the user's Trash.
@main
enum SessionStorageChecks {
  static let files = FileManager.default

  static func main() throws {
    let temporary = files.temporaryDirectory
      .appendingPathComponent("reb-session-storage-\(UUID().uuidString)", isDirectory: true)
      .resolvingSymlinksInPath()
    defer { try? files.removeItem(at: temporary) }
    let root = temporary.appendingPathComponent("live", isDirectory: true)
    let bin = temporary.appendingPathComponent("trash", isDirectory: true)
    try files.createDirectory(at: root, withIntermediateDirectories: true)
    try files.createDirectory(at: bin, withIntermediateDirectories: true)

    func write(_ path: String, _ text: String = "x") throws {
      let url = root.appendingPathComponent(path)
      try files.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
      try Data(text.utf8).write(to: url)
    }
    func url(_ name: String) -> URL { root.appendingPathComponent(name, isDirectory: true) }
    let move = { (folder: URL) in try files.moveItem(at: folder, to: bin.appendingPathComponent(folder.lastPathComponent)) }

    // An ended content session with thousands of files and a link out of it.
    let outside = temporary.appendingPathComponent("outside", isDirectory: true)
    try files.createDirectory(at: outside, withIntermediateDirectories: true)
    try Data(count: 8 << 20).write(to: outside.appendingPathComponent("large"))
    let hex = { (text: String) in text.utf8.map { String(format: "%02x", $0) }.joined() }
    let request = { (host: String, type: Int, id: Int, loader: Int) in
      "{\"process_id\":7,\"request_id\":\"\(id)\",\"type\":\"request_started\",\"resource_type\":\(type),\"loader_kind\":\(loader),"
        + "\"payload\":\"\(hex("GET " + host))\"}\n"
    }
    let response = { (id: Int, status: Int, mime: String) in
      "{\"process_id\":7,\"request_id\":\"\(id)\",\"type\":\"response_started\",\"resource_type\":0,\"status_code\":\(status),"
        + "\"payload\":\"\(hex(mime))\"}\n"
    }
    // A page of the browser, a script, a download, a navigation answered
    // without a page and one saved to disk come before the first page shown.
    try write(
      "100/events.jsonl",
      request("newtab", 0, 1, 1) + response(1, 200, "text/html") + request("cdn.example.com", 2, 2, 3)
        + request("files.example.com", 0, 3, 2) + response(3, 200, "text/html") + request("beacon.example.com", 0, 4, 1)
        + response(4, 204, "") + request("zip.example.com", 0, 5, 1) + response(5, 200, "application/zip")
        + request("example.com", 0, 6, 1) + response(6, 200, "text/html; protocol=h2"))
    try write("100/events.jsonl.reb-lock-v1")
    try write("100/capture-configuration-v1.json", "{\"captures\":{\"request_content\":true}}")
    try write("100/events.jsonl.broker-stop-v1.json", "{\"clean\":true}   ")
    try write("100/artifacts/receiver-stop-v1.json", "{\"clean\":true}")
    try write("100/artifacts/evidence.reb-lock-v1")
    for index in 0..<3000 { try write("100/artifacts/blobs/\(index).bin") }
    try files.createSymbolicLink(at: url("100/linked"), withDestinationURL: outside)
    // Running, read by another process, half deleted, and open in the app.
    for name in ["200", "300", "500"] {
      try write("\(name)/events.jsonl")
      try write("\(name)/events.jsonl.reb-lock-v1")
    }
    // Nothing answered yet: the first navigation that is no download.
    try write("300/events.jsonl", request("files.example.com", 0, 1, 2) + request("slow.example.com", 0, 2, 1))
    try write("400/events.jsonl.reb-lock-v1")
    try write("400/recording-verification.json", "{\"complete\":false}")
    // Recordings: a light one, and one with a page that went away in its own
    // code, by the browser's word before the session stopped or as it did.
    try write("../recordings/light/recording-verification.json", "{\"complete\":false,\"inputs_only\":true}")
    let ends = { (reason: Int, process: Int) in
      let bytes = [1, 0, 64, 0, reason, 0, 0, 0, process & 255, process >> 8, 0, 0] + Array(repeating: 0, count: 52)
      return "{\"type\":\"capture_stream_end\",\"payload\":\"\(bytes.map { String(format: "%02x", $0) }.joined())\"}\n"
    }
    for (name, reason) in [("crashed", 2), ("stopped", 4)] {
      try write("../recordings/\(name)/recording-verification.json",
        "{\"complete\":true,\"streams\":[{\"process_id\":901,\"ended_in_page_code\":false},{\"process_id\":902,\"ended_in_page_code\":true}]}")
      try write("../recordings/\(name)/events.jsonl", request("example.com", 0, 1, 1) + ends(2, 901) + ends(reason, 902) + request("example.org", 0, 2, 1))
    }
    try write("600/events.jsonl")
    try write("600/recording/recorder.lock")
    try write("700/events.jsonl")
    try files.createSymbolicLink(at: url("700/artifacts"), withDestinationURL: outside)
    // Nothing here is recognizably a session.
    try write("800/notes.txt")
    try write("not-a-number/events.jsonl")
    try write("900/events.jsonl/child")
    try files.createDirectory(at: url("901"), withIntermediateDirectories: true)
    try files.createSymbolicLink(at: url("901/events.jsonl"), withDestinationURL: url("100/events.jsonl"))
    let elsewhere = temporary.appendingPathComponent("elsewhere", isDirectory: true)
    try files.createDirectory(at: elsewhere, withIntermediateDirectories: true)
    try Data().write(to: elsewhere.appendingPathComponent("events.jsonl"))
    try files.createSymbolicLink(at: url("902"), withDestinationURL: elsewhere)
    try write("stray.txt")

    func hold(_ path: String, _ mode: Int32) -> Int32 {
      let descriptor = Darwin.open(root.appendingPathComponent(path).path, O_RDONLY)
      precondition(descriptor >= 0 && flock(descriptor, mode | LOCK_NB) == 0, "could not hold \(path)")
      return descriptor
    }
    let writer = hold("200/events.jsonl.reb-lock-v1", LOCK_EX)
    let reader = hold("300/events.jsonl.reb-lock-v1", LOCK_SH)
    let recorder = hold("600/recording/recorder.lock", LOCK_EX)
    defer { close(writer); close(reader); close(recorder) }

    // Through a linked root, which the researcher may configure.
    let linkedRoot = temporary.appendingPathComponent("linked-root")
    try files.createSymbolicLink(at: linkedRoot, withDestinationURL: root)
    let open = [url("500").appendingPathComponent("events.jsonl")]
    // Every folder here is new, so by default no lock is probed: a broker that
    // is just starting would find it held and end its session.
    let fresh = SessionStorage.list(root: linkedRoot, open: open)
    precondition(fresh.sessions.count == 7 && fresh.sessions.allSatisfy { $0.state == ($0.name == "500" ? .openHere : .justStarted) },
      "fresh: \(fresh.sessions)")
    let untouched = SessionStorage.trash([url("100")], root: root, open: open) { _ in preconditionFailure("moved a new session") }
    precondition(untouched.refused == [.init(folder: url("100"), reason: "it started less than a minute ago")])
    let listing = SessionStorage.list(root: linkedRoot, open: open, starting: 0)
    let states = Dictionary(uniqueKeysWithValues: listing.sessions.map { ($0.name, $0.state) })
    precondition(states == [
      "100": .ended, "200": .inUse, "300": .ended, "400": .ended, "500": .openHere, "600": .inUse, "700": .unchecked,
    ], "states: \(states)")
    precondition(Set(listing.others.map(\.lastPathComponent)) == ["800", "not-a-number", "900", "901", "902", "stray.txt"],
      "others: \(listing.others)")
    precondition(listing.sessions.first { $0.name == "400" }?.hasEvents == false, "half deleted")
    precondition(SessionStorage.list(root: temporary.appendingPathComponent("none"), open: []).problem == nil, "no root yet")
    print("PASS session storage listing: new, running, locked, open, half-deleted, malformed and linked folders")

    let size = SessionStorage.size(of: url("100"))!
    precondition(!size.partial && size.bytes >= 3000 * 4096 && size.bytes < 8 << 20 + 3000 * 4096,
      "3,000 files, without the linked 8 MiB: \(size)")
    precondition(SessionStorage.size(of: url("100"), cancelled: { true }) == nil, "a cancelled measure gives nothing")
    try write("locked/inner/file")
    chmod(url("locked/inner").path, 0)
    precondition(SessionStorage.size(of: url("locked"))!.partial, "an unreadable folder makes the size a floor")
    chmod(url("locked/inner").path, 0o700)

    precondition(SessionStorage.details(of: url("100")) == .init(mode: "Content", ending: "Stopped cleanly", page: "example.com"),
      "\(SessionStorage.details(of: url("100")))")
    precondition(SessionStorage.details(of: url("300")).page == "slow.example.com")
    precondition(SessionStorage.details(of: url("400")) == .init(mode: "Not recorded", ending: "Recording incomplete"))
    for (name, ending) in [("light", "Recording complete"), ("crashed", "Page ended mid-task"), ("stopped", "Recording complete")] {
      let found = SessionStorage.details(of: url("../recordings/\(name)")).ending
      precondition(found == ending, "\(name): \(found)")
    }
    precondition(SessionStorage.details(of: url("200")) == .init(mode: "Not recorded", ending: "No stop record"))
    precondition(SessionStorage.reserveBytes(environment: [:]) == 4 << 30)
    precondition(SessionStorage.reserveBytes(environment: ["REB_ARTIFACT_DISK_RESERVE_MIB": "1"]) == 1 << 20)
    precondition(SessionStorage.reserveBytes(environment: ["REB_ARTIFACT_DISK_RESERVE_MIB": "4G"]) == nil)
    // The start panel calls the same reserve 4 GiB.
    for (bytes, text) in [(0, "0 bytes"), (1, "1 byte"), (1023, "1023 bytes"), (1024, "1 KiB"), (1536, "1.5 KiB"),
      (1_048_575, "1 MiB"), (4 << 30, "4 GiB"), (97_470_000_000, "90.8 GiB"), (3 << 50, "3072 TiB")] as [(Int64, String)] {
      precondition(SessionStorage.sizeText(bytes) == text, "\(bytes): \(SessionStorage.sizeText(bytes)), not \(text)")
    }
    precondition((SessionStorage.freeBytes(at: temporary.appendingPathComponent("none")) ?? 0) > 0)
    print("PASS session storage sizes and details: thousands of files, no linked bytes, partial sizes, mode and stop state")

    // A lock taken after the listing still keeps its session.
    let late = hold("400/events.jsonl.reb-lock-v1", LOCK_EX)
    let folders = ["100", "200", "300", "400", "500", "600", "700", "800", "902", "gone"].map(url) + [elsewhere]
    var heldWhileMoving = false
    let result = SessionStorage.trash(folders, root: root, open: open, starting: 0) { folder in
      let probe = Darwin.open(folder.appendingPathComponent("events.jsonl.reb-lock-v1").path, O_RDONLY)
      defer { close(probe) }
      heldWhileMoving = flock(probe, LOCK_SH | LOCK_NB) != 0 && errno == EWOULDBLOCK
      try move(folder)
    }
    close(late)
    precondition(result.moved == [url("100")], "moved: \(result.moved)")
    precondition(heldWhileMoving, "its lock is held while it moves")
    precondition(files.fileExists(atPath: bin.appendingPathComponent("100/events.jsonl").path), "moved, not deleted")
    precondition(files.fileExists(atPath: outside.appendingPathComponent("large").path), "a link's target stays")
    let reasons = Dictionary(uniqueKeysWithValues: result.refused.map { ($0.folder.lastPathComponent, $0.reason) })
    precondition(reasons.count == folders.count - 1, "every refusal is named: \(reasons)")
    precondition(reasons["200"] == "another process is using it" && reasons["300"] == "another process is using it"
      && reasons["400"] == "another process is using it" && reasons["500"] == "it is open in Origin Trace"
      && reasons["700"] == "its lock could not be checked" && reasons["902"] == "it is no longer a session folder here"
      && reasons["elsewhere"] == "it is no longer a session folder here", "reasons: \(reasons)")

    // A volume without a Trash: the folder stays and the error is named.
    close(Darwin.open(url("400/kept").path, O_CREAT | O_WRONLY, 0o600))
    let failed = SessionStorage.trash([url("400")], root: root, open: [], starting: 0) { _ in
      throw NSError(domain: "check", code: 1, userInfo: [NSLocalizedDescriptionKey: "no Trash here"])
    }
    precondition(failed.moved.isEmpty && failed.refused == [.init(folder: url("400"), reason: "no Trash here")])
    precondition(files.fileExists(atPath: url("400/kept").path))
    print("PASS session storage trash: only ended sessions move, under their locks; each refusal is named")
  }
}
