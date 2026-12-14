import CoreFoundation
import Foundation

// Request signal profiles on reb://: the profile of one native request, read
// from the newest records of the signal store with each record checked, and
// answered with an ETag so an unchanged profile is not sent again.

extension LocalContentHandler {
  func requestSignalProfileResponse(
    for requestURL: URL,
    ifNoneMatch: String?
  ) throws -> (Data, Int, [String: String]) {
    let items = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    guard let sessionID = items.first(where: { $0.name == "session_id" })?.value,
      isCanonicalUInt64(sessionID, nonzero: true),
      let requestID = items.first(where: { $0.name == "request_id" })?.value,
      isCanonicalUInt64(requestID, nonzero: true),
      let processText = items.first(where: { $0.name == "root_process_id" })?.value,
      processText.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let processID = UInt32(processText),
      let sequenceNumber = items.first(where: { $0.name == "root_sequence_number" })?.value,
      isCanonicalUInt64(sequenceNumber, nonzero: true)
    else {
      throw LocalHTTPError(
        status: 400,
        message: "Complete canonical request signal profile identity is required"
      )
    }
    let etag = resourceETag(
      at: signalStoreURL,
      state: "\(sessionID):\(requestID):\(processID):\(sequenceNumber)"
    )
    if ifNoneMatch == etag {
      return (Data(), 304, ["ETag": etag])
    }
    let profiles = try recentJSONObjects(
      at: signalStoreURL,
      limit: 10_000,
      maxRecordBytes: 8 * 1024,
      recordName: "request signal profile"
    )
    guard profiles.allSatisfy(isValidRequestSignalProfile) else {
      throw artifactError("The request signal profile store contains a malformed record")
    }
    guard let document = profiles.reversed().first(where: { profile in
      guard let root = profile["root_event"] as? [String: Any],
        let rootProcessID = root["process_id"] as? NSNumber,
        CFGetTypeID(rootProcessID) != CFBooleanGetTypeID()
      else { return false }
      return profile["session_id"] as? String == sessionID
        && profile["request_id"] as? String == requestID
        && rootProcessID.stringValue == String(processID)
        && root["sequence_number"] as? String == sequenceNumber
    }) else {
      let body = try JSONSerialization.data(
        withJSONObject: [
          "error": "No request signal profile matches the selected request"
        ],
        options: []
      )
      return (body, 404, ["ETag": etag])
    }
    let body = try JSONSerialization.data(withJSONObject: document, options: [])
    return (body, 200, ["ETag": etag])
  }

  private func resourceETag(at url: URL, state: String) -> String {
    guard
      let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
      let size = attributes[.size] as? NSNumber,
      let modified = attributes[.modificationDate] as? Date
    else {
      return "\"missing-\(state)\""
    }
    let fileNumber = (attributes[.systemFileNumber] as? NSNumber)?.uint64Value ?? 0
    return "\"\(fileNumber)-\(size.uint64Value)-\(modified.timeIntervalSince1970.bitPattern)-\(state)\""
  }

  private func isSignalEventReference(_ value: Any?) -> Bool {
    guard let reference = value as? [String: Any],
      Set(reference.keys) == Set(["process_id", "sequence_number"]),
      let processID = reference["process_id"] as? NSNumber,
      CFGetTypeID(processID) != CFBooleanGetTypeID(),
      processID.stringValue.range(
        of: #"^(?:0|[1-9][0-9]*)$"#,
        options: .regularExpression
      ) != nil,
      UInt32(processID.stringValue) != nil,
      let sequenceNumber = reference["sequence_number"] as? String
    else { return false }
    return isCanonicalUInt64(sequenceNumber, nonzero: true)
  }

  private func isValidRequestSignalProfile(_ profile: [String: Any]) -> Bool {
    let expectedKeys = Set([
      "protocol_version", "document_kind", "session_id", "request_id", "root_event",
      "initiator_event", "navigation_id", "frame_id", "signals", "coverage",
    ])
    let categories = Set([
      "canvas", "webgl", "web_audio", "navigator", "permissions", "storage", "webrtc", "runtime",
    ])
    guard Set(profile.keys) == expectedKeys,
      let protocolVersion = profile["protocol_version"] as? NSNumber,
      CFGetTypeID(protocolVersion) != CFBooleanGetTypeID(),
      protocolVersion.stringValue == "1",
      profile["document_kind"] as? String == "request-signal-profile",
      let sessionID = profile["session_id"] as? String,
      isCanonicalUInt64(sessionID, nonzero: true),
      let requestID = profile["request_id"] as? String,
      isCanonicalUInt64(requestID, nonzero: true),
      let navigationID = profile["navigation_id"] as? String,
      isCanonicalUInt64(navigationID),
      let frameID = profile["frame_id"] as? String,
      isCanonicalUInt64(frameID),
      isSignalEventReference(profile["root_event"]),
      profile["initiator_event"] is NSNull || isSignalEventReference(profile["initiator_event"]),
      let signals = profile["signals"] as? [[String: Any]],
      signals.count <= categories.count,
      let coverage = profile["coverage"] as? [String: Any]
    else { return false }

    var seenCategories = Set<String>()
    guard let rootEvent = profile["root_event"] as? [String: Any],
      let rootProcessID = rootEvent["process_id"] as? NSNumber
    else { return false }
    let expectedProcessID: String
    if let initiator = profile["initiator_event"] as? [String: Any],
      let initiatorProcessID = initiator["process_id"] as? NSNumber
    {
      expectedProcessID = initiatorProcessID.stringValue
    } else {
      expectedProcessID = rootProcessID.stringValue
    }
    var hasSaturatedCount = false
    for signal in signals {
      let expectedSignalKeys = Set([
        "category", "relation", "confidence", "event_count", "first_event", "last_event",
      ])
      guard Set(signal.keys) == expectedSignalKeys,
        let category = signal["category"] as? String,
        categories.contains(category),
        seenCategories.insert(category).inserted,
        let relation = signal["relation"] as? String,
        Set(["parent_chain", "same_context"]).contains(relation),
        signal["confidence"] as? String == (relation == "parent_chain" ? "observed" : "correlated"),
        let eventCount = signal["event_count"] as? String,
        isCanonicalUInt64(eventCount, nonzero: true),
        isSignalEventReference(signal["first_event"]),
        isSignalEventReference(signal["last_event"]),
        let firstEvent = signal["first_event"] as? [String: Any],
        let firstProcessID = firstEvent["process_id"] as? NSNumber,
        firstProcessID.stringValue == expectedProcessID,
        let lastEvent = signal["last_event"] as? [String: Any],
        let lastProcessID = lastEvent["process_id"] as? NSNumber,
        lastProcessID.stringValue == expectedProcessID
      else { return false }
      hasSaturatedCount = hasSaturatedCount || eventCount == String(UInt64.max)
    }

    let expectedCoverageKeys = Set([
      "parent_depth", "parent_depth_limit", "copied_from_initiator", "retention_truncated",
      "parent_depth_limited", "count_saturated",
    ])
    guard Set(coverage.keys) == expectedCoverageKeys,
      let parentDepth = coverage["parent_depth"] as? NSNumber,
      CFGetTypeID(parentDepth) != CFBooleanGetTypeID(),
      parentDepth.stringValue.range(
        of: #"^(?:0|[1-9][0-9]*)$"#,
        options: .regularExpression
      ) != nil,
      let parsedParentDepth = Int(parentDepth.stringValue),
      parsedParentDepth <= 32,
      let parentDepthLimit = coverage["parent_depth_limit"] as? NSNumber,
      CFGetTypeID(parentDepthLimit) != CFBooleanGetTypeID(),
      parentDepthLimit.stringValue == "32",
      let copied = coverage["copied_from_initiator"] as? Bool,
      coverage["retention_truncated"] is Bool,
      let parentDepthLimited = coverage["parent_depth_limited"] as? Bool,
      let countSaturated = coverage["count_saturated"] as? Bool,
      copied == !(profile["initiator_event"] is NSNull),
      !countSaturated || hasSaturatedCount,
      !parentDepthLimited || parsedParentDepth == 32
    else { return false }
    return true
  }

  private func recentJSONObjects(
    at url: URL,
    limit: Int,
    maxRecordBytes: Int,
    recordName: String
  ) throws -> [[String: Any]] {
    guard FileManager.default.fileExists(atPath: url.path), limit > 0 else { return [] }
    let handle = try FileHandle(forReadingFrom: url)
    defer { try? handle.close() }
    let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
    guard let fileSize = (attributes[.size] as? NSNumber)?.uint64Value else {
      throw artifactError("The evidence store size is unavailable")
    }

    var position = fileSize
    var suffix = Data()
    var lines: [Data] = []
    let chunkBytes = UInt64(64 * 1024)
    while position > 0 && lines.count < limit {
      let count = min(position, chunkBytes)
      position -= count
      try handle.seek(toOffset: position)
      guard var block = try handle.read(upToCount: Int(count)) else { break }
      block.append(suffix)
      let parts = block.split(separator: 10, omittingEmptySubsequences: false)
      for part in parts.dropFirst().reversed() where !isBlank(part) {
        guard part.count <= maxRecordBytes else {
          throw artifactError("The evidence store contains an oversized \(recordName)")
        }
        lines.append(Data(part))
        if lines.count == limit { break }
      }
      suffix = parts.first.map { Data($0) } ?? Data()
      if suffix.count > maxRecordBytes {
        throw artifactError("The evidence store contains an oversized \(recordName)")
      }
    }
    if position == 0 && lines.count < limit && !isBlank(suffix) {
      lines.append(suffix)
    }
    lines.reverse()
    return try lines.map { line in
      let value = try JSONSerialization.jsonObject(with: line, options: [])
      guard let object = value as? [String: Any] else {
        throw artifactError("The evidence store contains a malformed \(recordName)")
      }
      return object
    }
  }

  private func isBlank<T: DataProtocol>(_ data: T) -> Bool {
    data.allSatisfy { byte in byte == 9 || byte == 10 || byte == 13 || byte == 32 }
  }
}
