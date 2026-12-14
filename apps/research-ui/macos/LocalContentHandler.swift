import CoreFoundation
import CryptoKit
import Darwin
import Foundation
import WebKit

// The offline workspace's reb:// scheme handler. It serves the packaged
// research-ui files and answers stored-evidence reads from the stores it was
// opened with. The routes are in OriginTraceApp.swift, and each group of
// answers is an extension in a LocalContentHandler+<Area>.swift file.

final class LocalContentHandler: NSObject, WKURLSchemeHandler {
  let indexURL: URL
  // Open Session replaces the stores while scheme tasks read them on
  // background queues, so every read takes them under this lock.
  private let storesLock = NSLock()
  private var openStores: EvidenceStores
  var stores: EvidenceStores {
    storesLock.lock()
    defer { storesLock.unlock() }
    return openStores
  }
  private var eventStoreURL: URL { stores.events }
  private var traceStoreURL: URL { stores.trace }
  private var signalStoreURL: URL { stores.signals }
  private var artifactStoreURL: URL { stores.artifacts }
  let apiCollectionStoreURL: URL
  let localAnalystStoreURL: URL
  let analystRunnerURL: URL
  let analystRunnerCoreURL: URL
  var tasks = SchemeTaskRegistry()
  // Forwarded reads still in flight, by request. Each entry's reply holds its
  // request, so the identifier is not reused while the entry exists. Main thread only.
  var forwarded: [ObjectIdentifier: StoredEvidenceBackend.Forwarding] = [:]
  let decoderService: NativeDecoderService
  private let brokerSocketURL: URL?
  let storedBackend: StoredEvidenceBackend
  private let demoEvidenceEnabled: Bool
  let analystRunnerLock = NSLock()
  var activeAnalystProcess: Process?
  var activeAnalystRunID: Int?
  var activeAnalystTask: ObjectIdentifier?
  var analystCancelRequested = false

  init(
    indexURL: URL,
    stores: EvidenceStores,
    apiCollectionStoreURL: URL,
    localAnalystStoreURL: URL,
    analystRunnerURL: URL,
    analystRunnerCoreURL: URL,
    decoderExecutableURL: URL,
    brokerSocketURL: URL?,
    storedBackend: StoredEvidenceBackend,
    demoEvidenceEnabled: Bool
  ) {
    self.indexURL = indexURL
    openStores = stores
    self.apiCollectionStoreURL = apiCollectionStoreURL
    self.localAnalystStoreURL = localAnalystStoreURL
    self.analystRunnerURL = analystRunnerURL
    self.analystRunnerCoreURL = analystRunnerCoreURL
    decoderService = NativeDecoderService(executableURL: decoderExecutableURL)
    self.brokerSocketURL = brokerSocketURL
    self.storedBackend = storedBackend
    self.demoEvidenceEnabled = demoEvidenceEnabled
  }

  func stopStoredBackend() {
    storedBackend.stop()
  }

  // Points the offline workspace, and the bundled backend's Rust-only reads,
  // at other stores. The caller then loads the page again.
  func open(_ stores: EvidenceStores, backendArguments: [String]) {
    storesLock.lock()
    openStores = stores
    storesLock.unlock()
    storedBackend.replace(arguments: backendArguments)
  }

  deinit {
    analystRunnerLock.lock()
    activeAnalystProcess?.terminate()
    activeAnalystProcess = nil
    activeAnalystRunID = nil
    activeAnalystTask = nil
    analystRunnerLock.unlock()
  }

  func healthResponse() throws -> Data {
    try JSONSerialization.data(
      withJSONObject: [
        "status": "ok",
        "store": eventStoreURL.path,
        "store_exists": FileManager.default.fileExists(atPath: eventStoreURL.path),
        "trace_store": traceStoreURL.path,
        "trace_store_exists": FileManager.default.fileExists(atPath: traceStoreURL.path),
        "signal_store": signalStoreURL.path,
        "signal_store_exists": FileManager.default.fileExists(atPath: signalStoreURL.path),
        "artifact_store": artifactStoreURL.path,
        "artifact_store_exists": FileManager.default.fileExists(atPath: artifactStoreURL.path),
        "api_collection_store": apiCollectionStoreURL.path,
        "api_collection_store_exists": FileManager.default.fileExists(
          atPath: apiCollectionStoreURL.path
        ),
        "local_analyst_store": localAnalystStoreURL.path,
        "local_analyst_store_exists": FileManager.default.fileExists(
          atPath: localAnalystStoreURL.path
        ),
        "local_analyst_runner_available": FileManager.default.isExecutableFile(
          atPath: analystRunnerURL.path
        ),
        "decoder_available": decoderService.available,
        "broker_connected": brokerConnected(),
      ],
      options: []
    )
  }

  /// A request body read whole; nil `maximumBytes` reads one of any size.
  func requestBody(_ request: URLRequest, label: String, maximumBytes: Int?) throws -> Data {
    let fits = { (count: Int) in maximumBytes.map { count <= $0 } ?? true }
    if let body = request.httpBody {
      guard fits(body.count) else {
        throw LocalHTTPError(status: 413, message: "\(label) is oversized")
      }
      return body
    }
    guard let stream = request.httpBodyStream else {
      throw LocalHTTPError(status: 400, message: "\(label) body is missing")
    }
    stream.open()
    defer { stream.close() }
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
    while stream.hasBytesAvailable {
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count < 0 {
        throw LocalHTTPError(status: 400, message: "\(label) body could not be read")
      }
      if count == 0 { break }
      data.append(buffer, count: count)
      guard fits(data.count) else {
        throw LocalHTTPError(status: 413, message: "\(label) is oversized")
      }
    }
    return data
  }

  /// A stored artifact's whole content, checked against its manifest's byte
  /// size and SHA-256 before anything reads it.
  func verifiedArtifactBytes(_ artifact: [String: Any]) throws -> Data {
    guard let byteSize = artifact["byte_size"] as? Int,
      let sha256 = artifact["sha256"] as? String
    else {
      throw LocalHTTPError(status: 500, message: "Artifact manifest record is malformed")
    }
    let data = try Data(contentsOf: artifactContentURL(artifact), options: .mappedIfSafe)
    guard data.count == byteSize,
      SHA256.hash(data: data).map({ String(format: "%02x", $0) }).joined() == sha256
    else {
      throw LocalHTTPError(status: 500, message: "Artifact content does not match its manifest")
    }
    return data
  }

  func handleDecoderAction(
    _ request: URLRequest,
    to task: WKURLSchemeTask
  ) {
    let action: [String: Any]
    do {
      let body = try requestBody(request, label: "Decoder action", maximumBytes: nil)
      guard let parsed = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
        throw LocalHTTPError(status: 400, message: "Decoder action body is malformed")
      }
      action = parsed
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, to: task)
      return
    } catch {
      sendError("Decoder action body is malformed", status: 400, to: task)
      return
    }
    decoderService.action(action, task: ObjectIdentifier(task)) { result in
      switch result {
      case .success(let data):
        self.send(
          data,
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
      case .failure(let error as NativeDecoderError):
        self.sendError(error.message, status: error.status, to: task)
      case .failure(let error):
        self.sendError(error.localizedDescription, status: 500, to: task)
      }
    }
  }

  func eventPollOverlay() -> StoredEvidenceBackend.Overlay {
    let connected = brokerConnected()
    let mode = captureMode()
    // An ended session opened for review captures nothing more.
    let ended = stores.endedSession != nil
    return StoredEvidenceBackend.Overlay(
      fields: ["broker_connected": connected, "capture_mode": mode, "session_ended": ended],
      tag: "\(mode)-\(connected ? 1 : 0)-\(ended ? 1 : 0)")
  }

  func artifactEntries() throws -> [[String: Any]] {
    let manifestURL = artifactStoreURL.appendingPathComponent("manifest.jsonl")
    guard FileManager.default.fileExists(atPath: manifestURL.path) else {
      return []
    }
    let contents = try String(contentsOf: manifestURL, encoding: .utf8)
    var artifacts: [[String: Any]] = []
    var artifactIDs = Set<String>()
    for line in contents.split(whereSeparator: \Character.isNewline) {
      let value = try JSONSerialization.jsonObject(with: Data(line.utf8), options: [])
      guard let artifact = value as? [String: Any], isValidArtifact(artifact) else {
        throw artifactError("The artifact manifest contains a malformed record")
      }
      guard let artifactID = artifact["artifact_id"] as? String,
        artifactIDs.insert(artifactID).inserted
      else {
        throw artifactError("The artifact manifest contains a duplicate artifact ID")
      }
      artifacts.append(artifact)
    }
    return artifacts
  }

  private func isValidArtifact(_ artifact: [String: Any]) -> Bool {
    guard let protocolVersion = artifact["protocol_version"] as? NSNumber,
      CFGetTypeID(protocolVersion) != CFBooleanGetTypeID(),
      protocolVersion.stringValue == "1",
      let kind = artifact["kind"] as? String,
      Set([
        "javascript", "wasm", "source_map", "response_body", "canvas_data_url", "request_body",
        "request_target",
        "request_headers", "response_headers", "cookie_list", "stack",
      ]).contains(kind),
      let url = artifact["url"] as? String,
      !url.isEmpty,
      let mimeType = artifact["mime_type"] as? String,
      !mimeType.isEmpty,
      let byteSize = artifact["byte_size"] as? NSNumber,
      CFGetTypeID(byteSize) != CFBooleanGetTypeID(),
      byteSize.stringValue.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      Int(byteSize.stringValue) != nil,
      let sha256 = artifact["sha256"] as? String,
      sha256.range(of: #"^[0-9a-f]{64}$"#, options: .regularExpression) != nil,
      let sensitive = artifact["sensitive"] as? Bool,
      sensitive
        == [
          "response_body", "canvas_data_url", "request_body", "request_target", "request_headers",
          "response_headers", "cookie_list",
        ].contains(kind),
      artifact["content_path"] as? String == "blobs/\(sha256).bin"
    else {
      return false
    }
    let identifiersValid = [
      "artifact_id", "session_id", "navigation_id", "frame_id", "parent_artifact_id",
      "creator_event_id",
    ].allSatisfy { field in
      guard let value = artifact[field] as? String,
        value.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil
      else {
        return false
      }
      return UInt64(value) != nil
    }
    guard identifiersValid else { return false }
    let hasExecutionContext = artifact["execution_context_id"] != nil
    let hasCaptureOrigin = artifact["capture_origin"] != nil
    // Request content, header blocks and cookie lists exist only as the native
    // network v2 and v3 artifacts their browser network record created;
    // validate_artifact in evidence.rs applies the same rules.
    let networkRequest = [
      "request_body", "request_target", "request_headers", "response_headers", "cookie_list",
    ].contains(kind)
    guard hasExecutionContext == hasCaptureOrigin, hasCaptureOrigin || !networkRequest else {
      return false
    }
    if hasExecutionContext {
      guard let executionContextID = artifact["execution_context_id"] as? String,
        executionContextID.range(
          of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
        UInt64(executionContextID) != nil,
        let captureOrigin = artifact["capture_origin"] as? String,
        Set([
          "unknown", "network_response", "dynamic_javascript", "webassembly_compile",
          "webassembly_module", "webassembly_instantiate",
          "canvas_to_data_url", "network_request", "request_stack", "stack_script",
          "compiled_script",
        ]).contains(captureOrigin),
        networkRequest == (captureOrigin == "network_request"),
        (kind == "stack") == (captureOrigin == "request_stack"),
        captureOrigin != "stack_script" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "network_request"
          || (executionContextID == "0" && artifact["creator_event_id"] as? String != "0"),
        captureOrigin != "dynamic_javascript" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "compiled_script" || (kind == "javascript" && executionContextID != "0"),
        !captureOrigin.hasPrefix("webassembly_") || (kind == "wasm" && executionContextID != "0")
      else {
        return false
      }
      if captureOrigin == "canvas_to_data_url"
        && (kind != "canvas_data_url" || executionContextID != "0")
      {
        return false
      }
    }
    return true
  }

  private func artifactError(_ message: String) -> NSError {
    NSError(
      domain: "OriginTrace",
      code: 3,
      userInfo: [NSLocalizedDescriptionKey: message]
    )
  }

  func artifactContentResponse(for requestURL: URL) throws -> (Data, [String: String]) {
    let components = requestURL.path.split(separator: "/")
    guard components.count == 4,
      components[0] == "api",
      components[1] == "artifacts",
      components[3] == "content"
    else {
      throw NSError(
        domain: "OriginTrace",
        code: 4,
        userInfo: [NSLocalizedDescriptionKey: "Invalid artifact content path"]
      )
    }
    let artifactID = String(components[2])
    guard artifactID.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let artifact = try artifactEntries().first(where: { ($0["artifact_id"] as? String) == artifactID }),
      let byteSize = artifact["byte_size"] as? Int,
      byteSize >= 0
    else {
      throw NSError(
        domain: "OriginTrace",
        code: 5,
        userInfo: [NSLocalizedDescriptionKey: "Artifact not found"]
      )
    }

    let contentURL = try artifactContentURL(artifact)
    let attributes = try FileManager.default.attributesOfItem(atPath: contentURL.path)
    guard let storedSize = attributes[.size] as? NSNumber, storedSize.intValue == byteSize else {
      throw NSError(
        domain: "OriginTrace",
        code: 7,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content does not match its manifest"]
      )
    }

    let query = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    let requestedOffset = query.first(where: { $0.name == "offset" })?.value.flatMap(Int.init) ?? 0
    let requestedLimit = query.first(where: { $0.name == "limit" })?.value.flatMap(Int.init) ?? 2 * 1024 * 1024
    let offset = max(0, requestedOffset)
    // Any range, as the Rust backend serves it: Sources reads a whole artifact in one request.
    let limit = max(requestedLimit, 1)
    guard offset <= byteSize else {
      throw NSError(
        domain: "OriginTrace",
        code: 8,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content offset exceeds byte size"]
      )
    }
    let handle = try FileHandle(forReadingFrom: contentURL)
    defer { try? handle.close() }
    try handle.seek(toOffset: UInt64(offset))
    let data = try handle.read(upToCount: min(limit, byteSize - offset)) ?? Data()
    return (
      data,
      [
        "Content-Security-Policy": "sandbox",
        "Content-Disposition": "attachment; filename=artifact.bin",
        "X-Content-Type-Options": "nosniff",
        "X-Artifact-Total-Bytes": String(byteSize),
        "X-Artifact-Offset": String(offset),
        "X-Artifact-Truncated": offset + data.count < byteSize ? "1" : "0",
      ]
    )
  }

  /// The stored file a manifest record names, refused when its path leaves
  /// the artifact store.
  private func artifactContentURL(_ artifact: [String: Any]) throws -> URL {
    guard let relativePath = artifact["content_path"] as? String else {
      throw NSError(
        domain: "OriginTrace",
        code: 5,
        userInfo: [NSLocalizedDescriptionKey: "Artifact not found"]
      )
    }
    let root = artifactStoreURL.resolvingSymlinksInPath().standardizedFileURL
    let contentURL = root.appendingPathComponent(relativePath).resolvingSymlinksInPath().standardizedFileURL
    guard contentURL.path.hasPrefix(root.path + "/") else {
      throw NSError(
        domain: "OriginTrace",
        code: 6,
        userInfo: [NSLocalizedDescriptionKey: "Artifact content path escapes the artifact store"]
      )
    }
    return contentURL
  }

  func vmAnalysisResponse(for requestURL: URL) throws -> Data {
    let analysisURL = artifactStoreURL
      .appendingPathComponent("analysis")
      .appendingPathComponent("vm-analysis-v1.json")
    let data = try Data(contentsOf: analysisURL)
    guard var document = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      (document["contract_version"] as? NSNumber)?.intValue == 1,
      document["document_kind"] as? String == "vm-analysis",
      var results = document["results"] as? [[String: Any]],
      var mixedFindings = document["mixed_findings"] as? [[String: Any]]
    else {
      throw artifactError("The VM analysis store contains a malformed document")
    }
    let items = URLComponents(url: requestURL, resolvingAgainstBaseURL: false)?.queryItems ?? []
    let names = ["request_id", "session_id", "root_process_id", "root_sequence_number"]
    for name in names {
      let matches = items.filter { $0.name == name }
      guard matches.count <= 1, matches.allSatisfy({ $0.value != nil }) else {
        throw artifactError("Specify \(name) only once with a value")
      }
    }
    if names.contains(where: { name in items.contains(where: { $0.name == name }) }) {
      guard let requestID = items.first(where: { $0.name == "request_id" })?.value,
        let sessionID = items.first(where: { $0.name == "session_id" })?.value,
        let processText = items.first(where: { $0.name == "root_process_id" })?.value,
        let sequence = items.first(where: { $0.name == "root_sequence_number" })?.value,
        isCanonicalUInt64(requestID, nonzero: true),
        isCanonicalUInt64(sessionID, nonzero: true),
        isCanonicalUInt64(sequence, nonzero: true),
        isCanonicalUInt64(processText, nonzero: true), let processID = UInt32(processText)
      else {
        throw artifactError("Exact VM request selection requires request_id, session_id, root_process_id and root_sequence_number")
      }
      results = results.filter { result in
        guard let links = result["exact_request_links"] as? [[String: Any]] else { return false }
        return links.contains { link in
          guard let root = link["root_event"] as? [String: Any] else { return false }
          return link["request_id"] as? String == requestID
            && root["session_id"] as? String == sessionID
            && (root["process_id"] as? NSNumber)?.uint64Value == UInt64(processID)
            && root["sequence_number"] as? String == sequence
        }
      }
      // A linked constituent does not establish a mixed-artifact request link.
      mixedFindings = []
      document["summary"] = [
        "analyzed_artifacts": results.count,
        "candidate_count": results.filter { $0["tier"] as? String == "candidate" }.count,
        "likely_vm_count": results.filter { $0["tier"] as? String == "likely-vm" }.count,
        "failed_count": 0, "mixed_count": 0,
      ]
      document["selection"] = [
        "kind": "request", "request_id": requestID,
        "root_event": ["session_id": sessionID, "process_id": processID, "sequence_number": sequence],
        "edge_semantics": "exact-captured-response-body",
      ]
    }
    document["results"] = results
    document["mixed_findings"] = mixedFindings
    return try JSONSerialization.data(withJSONObject: document, options: [])
  }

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

  private func isCanonicalUInt64(_ value: String, nonzero: Bool = false) -> Bool {
    guard value.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let parsed = UInt64(value)
    else { return false }
    return !nonzero || parsed != 0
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

  private func brokerConnected() -> Bool {
    guard let brokerSocketURL else { return true }
    guard
      let attributes = try? FileManager.default.attributesOfItem(atPath: brokerSocketURL.path),
      let type = attributes[.type] as? FileAttributeType
    else { return false }
    return type == .typeSocket
  }

  private func captureMode() -> String {
    if brokerSocketURL != nil || stores.endedSession != nil { return "live" }
    if demoEvidenceEnabled { return "demo" }
    return FileManager.default.fileExists(atPath: eventStoreURL.path) ? "live" : "idle"
  }

  func sendError(_ message: String, status: Int, to task: WKURLSchemeTask) {
    let body = (try? JSONSerialization.data(withJSONObject: ["error": message], options: []))
      ?? Data("{\"error\":\"Application error\"}".utf8)
    send(body, contentType: "application/json; charset=utf-8", status: status, headers: [:], to: task)
  }

  // Every reply goes through here, from any thread. It reaches WebKit on the
  // main thread, and only while WebKit has not stopped the request.
  func send(
    _ body: Data,
    contentType: String,
    status: Int,
    headers: [String: String],
    to task: WKURLSchemeTask
  ) {
    guard Thread.isMainThread else {
      DispatchQueue.main.async {
        self.send(body, contentType: contentType, status: status, headers: headers, to: task)
      }
      return
    }
    guard tasks.finish(task) else { return }
    forwarded.removeValue(forKey: ObjectIdentifier(task))
    guard let requestURL = task.request.url,
      let response = HTTPURLResponse(
        url: requestURL,
        statusCode: status,
        httpVersion: "HTTP/1.1",
        headerFields: [
          "Content-Type": contentType,
          "Content-Length": String(body.count),
          "Cache-Control": "no-store",
        ].merging(headers) { _, requested in requested }
      )
    else {
      task.didFailWithError(
        NSError(
          domain: "OriginTrace",
          code: 2,
          userInfo: [NSLocalizedDescriptionKey: "Could not create an application response"]
        )
      )
      return
    }
    task.didReceive(response)
    task.didReceive(body)
    task.didFinish()
  }
}
