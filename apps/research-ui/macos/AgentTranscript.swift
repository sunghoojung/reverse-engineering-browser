import Foundation

// The agent conversation's local transcript file. Foundation only, so it
// compiles into tools/check-agent-core.swift.

// The local record of a conversation: one JSON row per line, user-only, outside
// the evidence store. It is interpretation, so it never mixes with capture.
// Every row is kept, however long the conversation runs or a row grows: the
// panel reads it back a page at a time, so its size costs only disk.
final class AgentTranscript {
  private let url: URL
  private var size: Int

  init(directory: URL, sessionKey: String) throws {
    let manager = FileManager.default
    try manager.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
    url = directory.appendingPathComponent("session-\(sessionKey).jsonl")
    if !manager.fileExists(atPath: url.path) {
      manager.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600])
    }
    try manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    size = (try? manager.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
  }

  // Throws when the row did not reach the file, so the panel can say so.
  func append(_ row: [String: Any]) throws {
    var line = try JSONSerialization.data(withJSONObject: row, options: [.sortedKeys])
    line.append(0x0A)
    let handle = try FileHandle(forWritingTo: url)
    defer { try? handle.close() }
    try handle.seekToEnd()
    try handle.write(contentsOf: line)
    size += line.count
  }

  // Reads backwards from `before` in a chunk, on row boundaries. A row longer
  // than the chunk is still read whole: the read steps back a chunk at a time
  // to the newline before it, so every page moves `before` back. A line that is not a JSON object, as a torn
  // write leaves, is counted rather than dropped without a word.
  func page(before: Int?, chunk: Int = 1024 * 1024) -> (rows: [[String: Any]], before: Int?, unreadable: Int) {
    guard let handle = try? FileHandle(forReadingFrom: url) else { return ([], nil, 0) }
    defer { try? handle.close() }
    func read(_ from: Int, _ to: Int) -> Data? {
      guard (try? handle.seek(toOffset: UInt64(from))) != nil, let data = try? handle.read(upToCount: to - from),
        data.count == to - from
      else { return nil }
      return data
    }
    let end = min(before ?? size, size)
    var start = max(0, end - chunk)
    guard end > 0, var data = read(start, end) else { return ([], nil, 0) }
    if start > 0 {
      // The newline that ends the last row is not a boundary inside the chunk.
      if let newline = data.dropLast().firstIndex(of: 0x0A) {
        start += data.distance(from: data.startIndex, to: newline) + 1
        data = Data(data[data.index(after: newline)...])
      } else {
        // One row fills the chunk and ends at `end`.
        var cursor = start
        start = 0
        while cursor > 0 {
          let back = max(0, cursor - chunk)
          guard let piece = read(back, cursor) else { return ([], nil, 0) }
          if let newline = piece.lastIndex(of: 0x0A) {
            start = back + piece.distance(from: piece.startIndex, to: newline) + 1
            break
          }
          cursor = back
        }
        guard let whole = read(start, end) else { return ([], nil, 0) }
        data = whole
      }
    }
    let lines = data.split(separator: 0x0A)
    let rows = lines.compactMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }
    return (rows, start > 0 ? start : nil, lines.count - rows.count)
  }

  func clear() {
    try? Data().write(to: url, options: .atomic)
    try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    size = 0
  }
}
