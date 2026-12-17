import CoreFoundation
import CryptoKit
import Foundation

// Stored artifacts on reb://: the manifest records, the content a record
// names (checked against its size and kept inside the artifact store), and the
// VM analysis document stored beside them.

extension LocalContentHandler {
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
        "request_headers", "response_headers", "cookie_list", "stack", "wasm_error",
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
          "compiled_script", "webassembly_streaming", "webassembly_embedder_compile",
          "webassembly_imported", "webassembly_deserialized", "webassembly_validate",
        ]).contains(captureOrigin),
        networkRequest == (captureOrigin == "network_request"),
        (kind == "stack") == (captureOrigin == "request_stack"),
        captureOrigin != "stack_script" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "network_request"
          || (executionContextID == "0" && artifact["creator_event_id"] as? String != "0"),
        captureOrigin != "dynamic_javascript" || (kind == "javascript" && executionContextID != "0"),
        captureOrigin != "compiled_script" || (kind == "javascript" && executionContextID != "0"),
        !captureOrigin.hasPrefix("webassembly_")
          || ((kind == "wasm" || kind == "wasm_error") && executionContextID != "0"),
        kind != "wasm_error"
          || (captureOrigin.hasPrefix("webassembly_") && artifact["creator_event_id"] as? String != "0")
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

  func artifactError(_ message: String) -> NSError {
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
}
