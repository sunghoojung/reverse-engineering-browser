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

  /// Every kind and every capture origin the artifact receiver writes, as
  /// ARTIFACT_KINDS and CAPTURE_ORIGINS of evidence.rs list them. One record of
  /// a kind or an origin this file does not know refuses the whole manifest,
  /// so check-origin-trace-package.mjs holds the two files to the same lists.
  private static let artifactKinds: Set<String> = [
    "javascript", "wasm", "source_map", "response_body", "canvas_data_url", "bytecode_buffer",
    "wasm_guest_adapter", "request_body", "request_target", "request_headers",
    "response_headers", "cookie_list", "stack", "wasm_error", "websocket_messages",
  ]
  private static let captureOrigins: Set<String> = [
    "unknown", "network_response", "dynamic_javascript", "webassembly_compile",
    "webassembly_module", "webassembly_instantiate", "canvas_to_data_url",
    "runtime_typed_array", "runtime_allocating_script", "native_wasm_guest",
    "network_request", "request_stack", "stack_script", "compiled_script",
    "webassembly_streaming", "webassembly_embedder_compile", "webassembly_imported",
    "webassembly_deserialized", "webassembly_validate", "shields_injected", "websocket",
  ]

  private func isValidArtifact(_ artifact: [String: Any]) -> Bool {
    guard let protocolVersion = artifact["protocol_version"] as? NSNumber,
      CFGetTypeID(protocolVersion) != CFBooleanGetTypeID(),
      protocolVersion.stringValue == "1",
      let kind = artifact["kind"] as? String,
      Self.artifactKinds.contains(kind),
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
      // A WebSocket log is sensitive only when it holds what the messages said.
      kind == "websocket_messages"
        || sensitive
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
    guard hasExecutionContext == hasCaptureOrigin else { return false }
    guard hasExecutionContext else {
      return !networkRequest
        && !["wasm_guest_adapter", "stack", "wasm_error", "websocket_messages"].contains(kind)
    }
    guard let executionContextID = artifact["execution_context_id"] as? String,
      executionContextID.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      UInt64(executionContextID) != nil,
      let captureOrigin = artifact["capture_origin"] as? String,
      Self.captureOrigins.contains(captureOrigin)
    else {
      return false
    }
    let context = executionContextID != "0"
    let named = { (field: String) in artifact[field] as? String != "0" }
    let webAssembly = captureOrigin.hasPrefix("webassembly_")
    guard networkRequest == (captureOrigin == "network_request"),
      (kind == "stack") == (captureOrigin == "request_stack"),
      (kind == "websocket_messages") == (captureOrigin == "websocket"),
      kind != "wasm_guest_adapter" || captureOrigin == "native_wasm_guest",
      kind != "wasm_error" || (webAssembly && named("creator_event_id"))
    else {
      return false
    }
    switch captureOrigin {
    case "native_wasm_guest":
      return ["bytecode_buffer", "wasm_guest_adapter"].contains(kind) && context
        && ["frame_id", "parent_artifact_id", "creator_event_id"].allSatisfy(named)
    case "stack_script":
      return kind == "javascript" && context && named("creator_event_id")
    case "dynamic_javascript", "runtime_allocating_script", "compiled_script", "shields_injected":
      return kind == "javascript" && context
    case "request_stack":
      return context && named("creator_event_id")
    case "canvas_to_data_url":
      return kind == "canvas_data_url" && !context
    case "runtime_typed_array":
      return kind == "bytecode_buffer" && context
    case "network_request", "websocket":
      return !context && named("creator_event_id")
    default:
      return !webAssembly || (["wasm", "wasm_error"].contains(kind) && context)
    }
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
}
