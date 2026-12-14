import CoreFoundation
import Darwin
import Foundation

// The API Collection on reb://: the researcher's saved request templates, one
// versioned JSON document read whole and replaced under the workspace lease
// (NativeWorkspaceLease.swift). Its field checks also validate the analyst
// workspace and runner documents.

extension LocalContentHandler {
  /// The collection holds the researcher's own request templates, as many,
  /// as deep and as large as they make, so it records no limits, as in the
  /// Rust backend's workspace::Kind::Collection.
  private func apiCollectionLimits() -> [String: Int] {
    [:]
  }

  private func emptyApiCollection() -> [String: Any] {
    [
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": 0,
      "updated_at_ms": 0,
      "folders": [[
        "id": 1,
        "name": "API Collection",
        "parent_id": NSNull(),
        "variables": [],
      ]],
      "requests": [],
      "limits": apiCollectionLimits(),
    ]
  }

  func apiCollectionExactKeys(_ value: [String: Any], _ keys: Set<String>) -> Bool {
    Set(value.keys) == keys
  }

  func apiCollectionInteger(
    _ value: Any?,
    label: String,
    minimum: Int = 0
  ) throws -> Int {
    guard let number = value as? NSNumber,
      CFGetTypeID(number) != CFBooleanGetTypeID(),
      number.doubleValue.isFinite,
      number.doubleValue.rounded(.towardZero) == number.doubleValue,
      number.doubleValue >= Double(minimum),
      number.doubleValue <= 9_007_199_254_740_991
    else {
      throw LocalHTTPError(status: 400, message: "\(label) is invalid")
    }
    return number.intValue
  }

  func apiCollectionText(
    _ value: Any?,
    label: String,
    maximumBytes: Int,
    allowEmpty: Bool = false,
    trim: Bool = false
  ) throws -> String {
    guard let raw = value as? String else {
      throw LocalHTTPError(status: 400, message: "\(label) must be text")
    }
    let result = trim ? raw.trimmingCharacters(in: .whitespacesAndNewlines) : raw
    let containsControls = result.unicodeScalars.contains { $0.value < 0x20 || $0.value == 0x7f }
    guard (allowEmpty || !result.isEmpty), result.utf8.count <= maximumBytes, !containsControls
    else {
      throw LocalHTTPError(
        status: 400,
        message: "\(label) is empty, oversized, or contains controls"
      )
    }
    return result
  }

  private func normalizeApiCollectionVariables(_ value: Any?) throws -> [[String: Any]] {
    guard let values = value as? [[String: Any]] else {
      throw LocalHTTPError(status: 400, message: "API Collection variables are invalid")
    }
    var names = Set<String>()
    var normalized: [[String: Any]] = []
    normalized.reserveCapacity(values.count)
    for variable in values {
      guard apiCollectionExactKeys(variable, ["name", "value"]) else {
        throw LocalHTTPError(status: 400, message: "API Collection variable shape is invalid")
      }
      let name = try apiCollectionText(
        variable["name"],
        label: "API Collection variable name",
        maximumBytes: Int.max
      )
      let variableValue = try apiCollectionText(
        variable["value"],
        label: "API Collection variable value",
        maximumBytes: Int.max,
        allowEmpty: true
      )
      guard name.range(of: #"^[A-Za-z_][A-Za-z0-9_.-]*$"#, options: .regularExpression) != nil,
        names.insert(name).inserted
      else {
        throw LocalHTTPError(
          status: 400,
          message: "API Collection variable name is invalid or duplicated"
        )
      }
      normalized.append(["name": name, "value": variableValue])
    }
    return normalized.sorted { ($0["name"] as? String ?? "") < ($1["name"] as? String ?? "") }
  }

  private func normalizeApiCollectionHeaders(_ value: Any?) throws -> [[String: Any]] {
    guard let values = value as? [[String: Any]] else {
      throw LocalHTTPError(status: 400, message: "API Collection request headers are invalid")
    }
    // The HTTP client computes framing and connection headers; credentials and
    // cookies are kept as the researcher wrote them.
    let framing = Set([
      "connection", "content-length", "host", "keep-alive", "proxy-connection",
      "te", "trailer", "transfer-encoding", "upgrade",
    ])
    var names = Set<String>()
    var normalized: [[String: Any]] = []
    normalized.reserveCapacity(values.count)
    for header in values {
      guard apiCollectionExactKeys(header, ["name", "value"]) else {
        throw LocalHTTPError(status: 400, message: "API Collection request header shape is invalid")
      }
      let name = try apiCollectionText(
        header["name"],
        label: "API Collection request header name",
        maximumBytes: 128
      )
      let headerValue = try apiCollectionText(
        header["value"],
        label: "API Collection request header value",
        maximumBytes: Int.max,
        allowEmpty: true
      )
      let lowerName = name.lowercased()
      guard name.range(of: #"^[!#$%&'*+.^_`|~0-9A-Za-z-]+$"#, options: .regularExpression) != nil,
        !framing.contains(lowerName), names.insert(lowerName).inserted
      else {
        throw LocalHTTPError(status: 400, message: "API Collection request header is a framing header or invalid")
      }
      normalized.append(["name": name, "value": headerValue])
    }
    return normalized
  }

  private func normalizeApiCollectionFolder(_ value: Any?) throws -> [String: Any] {
    guard let folder = value as? [String: Any],
      apiCollectionExactKeys(folder, ["id", "name", "parent_id", "variables"])
    else {
      throw LocalHTTPError(status: 400, message: "API Collection folder shape is invalid")
    }
    let identifier = try apiCollectionInteger(folder["id"], label: "API Collection folder ID", minimum: 1)
    let parent: Any
    if folder["parent_id"] is NSNull {
      parent = NSNull()
    } else {
      parent = try apiCollectionInteger(
        folder["parent_id"],
        label: "API Collection parent folder ID",
        minimum: 1
      )
    }
    let name = try apiCollectionText(
      folder["name"],
      label: "API Collection folder name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "API Collection folder names cannot contain slashes")
    }
    return [
      "id": identifier,
      "name": name,
      "parent_id": parent,
      "variables": try normalizeApiCollectionVariables(folder["variables"]),
    ]
  }

  private func normalizeApiCollectionRequest(
    _ value: Any?,
    requireMetadata: Bool
  ) throws -> [String: Any] {
    guard let request = value as? [String: Any] else {
      throw LocalHTTPError(status: 400, message: "API Collection request shape is invalid")
    }
    var expected = Set([
      "id", "folder_id", "name", "url", "method", "headers", "body", "timeout_ms", "variables",
    ])
    if requireMetadata {
      expected.formUnion(["created_at_ms", "updated_at_ms"])
    }
    guard apiCollectionExactKeys(request, expected) else {
      throw LocalHTTPError(status: 400, message: "API Collection request shape is invalid")
    }
    let name = try apiCollectionText(
      request["name"],
      label: "API Collection request name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "API Collection request names cannot contain slashes")
    }
    guard let body = request["body"] as? String else {
      throw LocalHTTPError(status: 400, message: "API Collection request body must be text")
    }
    let timeout = try apiCollectionInteger(
      request["timeout_ms"],
      label: "API Collection request timeout",
      minimum: 100
    )
    guard timeout <= 30_000 else {
      throw LocalHTTPError(status: 400, message: "API Collection request timeout exceeds 30 seconds")
    }
    var normalized: [String: Any] = [
      "id": try apiCollectionInteger(request["id"], label: "API Collection request ID", minimum: 1),
      "folder_id": try apiCollectionInteger(
        request["folder_id"],
        label: "API Collection request folder ID",
        minimum: 1
      ),
      "name": name,
      "url": try apiCollectionText(
        request["url"],
        label: "API Collection request URL template",
        maximumBytes: Int.max,
        trim: true
      ),
      "method": try apiCollectionText(
        request["method"],
        label: "API Collection request method template",
        maximumBytes: 256,
        trim: true
      ),
      "headers": try normalizeApiCollectionHeaders(request["headers"]),
      "body": body,
      "timeout_ms": timeout,
      "variables": try normalizeApiCollectionVariables(request["variables"]),
    ]
    if requireMetadata {
      let created = try apiCollectionInteger(
        request["created_at_ms"],
        label: "API Collection request creation time"
      )
      let updated = try apiCollectionInteger(
        request["updated_at_ms"],
        label: "API Collection request update time"
      )
      guard updated >= created else {
        throw LocalHTTPError(status: 400, message: "API Collection request timestamps are invalid")
      }
      normalized["created_at_ms"] = created
      normalized["updated_at_ms"] = updated
    }
    return normalized
  }

  private func normalizeApiCollection(_ value: Any?) throws -> [String: Any] {
    guard let collection = value as? [String: Any],
      apiCollectionExactKeys(
        collection,
        ["contract_version", "document_kind", "generation", "updated_at_ms", "folders", "requests", "limits"]
      ),
      try apiCollectionInteger(collection["contract_version"], label: "API Collection contract") == 1,
      collection["document_kind"] as? String == "api-collection",
      // A document written under other limits still reads; the next save
      // records these.
      collection["limits"] is [String: Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection document contract is unsupported")
    }
    let generation = try apiCollectionInteger(collection["generation"], label: "API Collection generation")
    let updatedAt = try apiCollectionInteger(collection["updated_at_ms"], label: "API Collection update time")
    guard let rawFolders = collection["folders"] as? [Any], !rawFolders.isEmpty,
      let rawRequests = collection["requests"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection counts are invalid")
    }
    let folders = try rawFolders.map(normalizeApiCollectionFolder)
    let requests = try rawRequests.map { try normalizeApiCollectionRequest($0, requireMetadata: true) }
    var foldersByID: [Int: [String: Any]] = [:]
    for folder in folders {
      let identifier = folder["id"] as! Int
      guard foldersByID.updateValue(folder, forKey: identifier) == nil else {
        throw LocalHTTPError(status: 400, message: "API Collection folder IDs are duplicated")
      }
    }
    guard let root = foldersByID[1], root["name"] as? String == "API Collection",
      root["parent_id"] is NSNull,
      !folders.contains(where: { ($0["id"] as! Int) != 1 && $0["parent_id"] is NSNull })
    else {
      throw LocalHTTPError(status: 400, message: "API Collection root folder is invalid")
    }
    // A walk toward the root stops at a folder already known to reach it, so
    // a hierarchy of any depth is checked in linear time and a cycle is found
    // on the walk that enters it.
    var reached: Set<Int> = [1]
    var siblingNames = Set<String>()
    for folder in folders {
      let parent = folder["parent_id"] as? Int
      let siblingKey = "\(parent.map(String.init) ?? "root")\u{0}\((folder["name"] as! String).lowercased())"
      guard siblingNames.insert(siblingKey).inserted else {
        throw LocalHTTPError(status: 400, message: "API Collection folder name is duplicated")
      }
      var walked: Set<Int> = []
      var current = folder
      while !reached.contains(current["id"] as! Int) {
        guard walked.insert(current["id"] as! Int).inserted,
          let parentID = current["parent_id"] as? Int, let parentFolder = foldersByID[parentID]
        else {
          throw LocalHTTPError(status: 400, message: "API Collection folder hierarchy is invalid")
        }
        current = parentFolder
      }
      reached.formUnion(walked)
    }
    var requestIDs = Set<Int>()
    var requestNames = Set<String>()
    for request in requests {
      let identifier = request["id"] as! Int
      let folderID = request["folder_id"] as! Int
      let nameKey = "\(folderID)\u{0}\((request["name"] as! String).lowercased())"
      guard requestIDs.insert(identifier).inserted, foldersByID[folderID] != nil,
        requestNames.insert(nameKey).inserted
      else {
        throw LocalHTTPError(status: 400, message: "API Collection request ID, folder, or name is invalid")
      }
    }
    let normalized: [String: Any] = [
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": generation,
      "updated_at_ms": updatedAt,
      "folders": folders.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "requests": requests.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "limits": apiCollectionLimits(),
    ]
    if generation == 0 {
      guard updatedAt == 0, folders.count == 1,
        (root["variables"] as? [Any])?.isEmpty == true, requests.isEmpty
      else {
        throw LocalHTTPError(status: 400, message: "API Collection generation zero must be empty")
      }
    }
    return normalized
  }

  private func decodeApiCollection(_ data: Data?) throws -> [String: Any] {
    guard let data else { return emptyApiCollection() }
    do {
      return try normalizeApiCollection(JSONSerialization.jsonObject(with: data, options: []))
    } catch {
      throw LocalHTTPError(status: 500, message: "API Collection store is malformed")
    }
  }

  private func loadApiCollection() throws -> [String: Any] {
    let descriptor = Darwin.open(apiCollectionStoreURL.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    if descriptor < 0 {
      if errno == ENOENT { return emptyApiCollection() }
      throw LocalHTTPError(status: 500, message: "API Collection store could not be opened safely")
    }
    defer { Darwin.close(descriptor) }
    var metadata = stat()
    guard fstat(descriptor, &metadata) == 0,
      (metadata.st_mode & S_IFMT) == S_IFREG
    else {
      throw LocalHTTPError(status: 500, message: "API Collection store must be a regular file")
    }
    do {
      var data = Data()
      data.reserveCapacity(Int(metadata.st_size))
      var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
      while true {
        let count = Darwin.read(descriptor, &buffer, buffer.count)
        if count < 0 {
          if errno == EINTR { continue }
          throw LocalHTTPError(status: 500, message: "API Collection store could not be read")
        }
        if count == 0 { break }
        data.append(buffer, count: count)
      }
      return try decodeApiCollection(data)
    } catch let error as LocalHTTPError where error.status == 500 {
      throw error
    } catch {
      throw LocalHTTPError(status: 500, message: "API Collection store is malformed")
    }
  }

  private func apiCollectionData(_ collection: [String: Any]) throws -> Data {
    try JSONSerialization.data(withJSONObject: collection, options: [])
  }

  func apiCollectionResponse(ifNoneMatch: String?) throws -> (Data, Int, [String: String]) {
    let collection = try loadApiCollection()
    let generation = collection["generation"] as! Int
    let etag = "\"api-collection-\(generation)\""
    if ifNoneMatch == etag {
      return (Data(), 304, ["ETag": etag])
    }
    return (try apiCollectionData(collection), 200, ["ETag": etag])
  }

  private func apiCollectionRequestBody(_ request: URLRequest) throws -> Data {
    try requestBody(request, label: "API Collection action", maximumBytes: nil)
  }

  private func apiCollectionContent(_ collection: [String: Any]) -> [String: Any] {
    let requests = (collection["requests"] as? [[String: Any]] ?? []).map { request in
      request.filter { !["created_at_ms", "updated_at_ms"].contains($0.key) }
    }
    return ["folders": collection["folders"] ?? [], "requests": requests]
  }

  private func writeApiCollection(_ collection: [String: Any], lease: NativeWorkspaceLease) throws {
    var data = try apiCollectionData(collection)
    data.append(0x0a)
    try lease.write(data)
  }

  func replaceApiCollection(request: URLRequest) throws -> (Data, Int, [String: String]) {
    let body: Any
    do {
      body = try JSONSerialization.jsonObject(with: apiCollectionRequestBody(request), options: [])
    } catch let error as LocalHTTPError {
      throw error
    } catch {
      throw LocalHTTPError(status: 400, message: "API Collection action body is malformed")
    }
    guard let action = body as? [String: Any],
      apiCollectionExactKeys(action, ["action", "expected_generation", "folders", "requests"]),
      action["action"] as? String == "replace_api_collection",
      let rawFolders = action["folders"] as? [Any],
      let rawRequests = action["requests"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "API Collection action is invalid")
    }
    let expectedGeneration = try apiCollectionInteger(
      action["expected_generation"],
      label: "Expected API Collection generation"
    )
    let lease = try NativeWorkspaceLease(
      at: apiCollectionStoreURL, label: "API Collection", maximumBytes: nil
    )
    defer { lease.close() }
    let current = try decodeApiCollection(lease.read())
    guard current["generation"] as? Int == expectedGeneration else {
      throw LocalHTTPError(
        status: 409,
        message: "API Collection changed in another window; refresh before saving"
      )
    }
    let folders = try rawFolders.map(normalizeApiCollectionFolder)
    let requestContents = try rawRequests.map {
      try normalizeApiCollectionRequest($0, requireMetadata: false)
    }
    let currentRequests = Dictionary(uniqueKeysWithValues:
      (current["requests"] as? [[String: Any]] ?? []).map { ($0["id"] as! Int, $0) }
    )
    let now = Int(Date().timeIntervalSince1970 * 1_000)
    let requests = requestContents.map { content -> [String: Any] in
      var result = content
      if let previous = currentRequests[content["id"] as! Int] {
        result["created_at_ms"] = previous["created_at_ms"]
        let previousContent = previous.filter { !["created_at_ms", "updated_at_ms"].contains($0.key) }
        result["updated_at_ms"] = NSDictionary(dictionary: previousContent).isEqual(to: content)
          ? previous["updated_at_ms"] : now
      } else {
        result["created_at_ms"] = now
        result["updated_at_ms"] = now
      }
      return result
    }
    let candidate = try normalizeApiCollection([
      "contract_version": 1,
      "document_kind": "api-collection",
      "generation": expectedGeneration + 1,
      "updated_at_ms": now,
      "folders": folders,
      "requests": requests,
      "limits": apiCollectionLimits(),
    ])
    let result: [String: Any]
    if NSDictionary(dictionary: apiCollectionContent(candidate)).isEqual(to: apiCollectionContent(current)) {
      result = current
    } else {
      try writeApiCollection(candidate, lease: lease)
      result = candidate
    }
    let generation = result["generation"] as! Int
    return (
      try apiCollectionData(result),
      200,
      ["ETag": "\"api-collection-\(generation)\""]
    )
  }
}
