import Foundation

// The four evidence stores the offline workspace reads: the ones the app was
// started with, or an ended live session's folder opened for review.
struct EvidenceStores: Equatable {
  var events: URL
  var trace: URL
  var signals: URL
  var artifacts: URL
  // The ended session folder these are in, or nil for the configured stores.
  var endedSession: URL?

  // The stores at the paths the launcher writes in each session folder
  // (scripts/run-live-session.sh).
  static func session(_ folder: URL) -> EvidenceStores {
    EvidenceStores(
      events: folder.appendingPathComponent("events.jsonl"),
      trace: folder.appendingPathComponent("origin-trace.jsonl"),
      signals: folder.appendingPathComponent("request-signals.jsonl"),
      artifacts: folder.appendingPathComponent("artifacts", isDirectory: true),
      endedSession: folder)
  }
}
