import CoreFoundation
import CryptoKit
import Darwin
import Foundation
import WebKit

// The offline workspace's reb:// scheme handler. It serves the packaged
// research-ui files and answers stored-evidence reads from the stores it was
// opened with; the routes are in OriginTraceApp.swift.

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
  private let apiCollectionStoreURL: URL
  private let localAnalystStoreURL: URL
  private let analystRunnerURL: URL
  private let analystRunnerCoreURL: URL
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
  private var activeAnalystRunID: Int?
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

  private func apiCollectionExactKeys(_ value: [String: Any], _ keys: Set<String>) -> Bool {
    Set(value.keys) == keys
  }

  private func apiCollectionInteger(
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

  private func apiCollectionText(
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

  /// A request body read whole; nil `maximumBytes` reads one of any size.
  private func requestBody(_ request: URLRequest, label: String, maximumBytes: Int?) throws -> Data {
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

  // The library has no byte limit and a run no deadline or size limit, as in
  // the Rust backend's workspace::Kind::Analyst.
  /// The library holds the researcher's own folders, files and variables,
  /// as many and as large as they make, so it records no limits.
  private func localAnalystLimits() -> [String: Int] {
    [:]
  }

  private func emptyLocalAnalystWorkspace() -> [String: Any] {
    [
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": 0,
      "updated_at_ms": 0,
      "folders": [[
        "id": 1,
        "name": "Analyst Workspace",
        "parent_id": NSNull(),
      ]],
      "files": [],
      "limits": localAnalystLimits(),
    ]
  }

  private func localAnalystContent(_ value: Any?) throws -> (String, Int) {
    guard let content = value as? String else {
      throw LocalHTTPError(status: 400, message: "Analyst file content must be text")
    }
    let controls = content.unicodeScalars.contains {
      $0.value < 0x20 && ![0x09, 0x0a, 0x0d].contains($0.value)
    }
    guard !controls else {
      throw LocalHTTPError(status: 400, message: "Analyst file content contains controls")
    }
    return (content, content.utf8.count)
  }

  private func normalizeLocalAnalystFolder(_ value: Any?) throws -> [String: Any] {
    guard let folder = value as? [String: Any],
      apiCollectionExactKeys(folder, ["id", "name", "parent_id"])
    else {
      throw LocalHTTPError(status: 400, message: "Analyst folder shape is invalid")
    }
    let parent: Any
    if folder["parent_id"] is NSNull {
      parent = NSNull()
    } else {
      parent = try apiCollectionInteger(
        folder["parent_id"],
        label: "Analyst parent folder ID",
        minimum: 1
      )
    }
    let name = try apiCollectionText(
      folder["name"],
      label: "Analyst folder name",
      maximumBytes: 128,
      trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "Analyst folder names cannot contain slashes")
    }
    return [
      "id": try apiCollectionInteger(folder["id"], label: "Analyst folder ID", minimum: 1),
      "name": name,
      "parent_id": parent,
    ]
  }

  private func normalizeLocalAnalystFile(
    _ value: Any?,
    requireMetadata: Bool
  ) throws -> [String: Any] {
    guard let file = value as? [String: Any] else {
      throw LocalHTTPError(status: 400, message: "Analyst file shape is invalid")
    }
    var keys: Set<String> = ["id", "folder_id", "name", "kind", "language", "content"]
    if requireMetadata {
      keys.formUnion(["content_bytes", "created_at_ms", "updated_at_ms"])
    }
    guard apiCollectionExactKeys(file, keys) else {
      throw LocalHTTPError(status: 400, message: "Analyst file shape is invalid")
    }
    let kind = try apiCollectionText(
      file["kind"], label: "Analyst file kind", maximumBytes: 32
    )
    let language = try apiCollectionText(
      file["language"], label: "Analyst file language", maximumBytes: 32
    )
    guard ["analyst-script", "scratchpad"].contains(kind),
      ["javascript", "json", "markdown", "text"].contains(language),
      kind != "analyst-script" || language == "javascript"
    else {
      throw LocalHTTPError(status: 400, message: "Analyst file kind or language is invalid")
    }
    let name = try apiCollectionText(
      file["name"], label: "Analyst file name", maximumBytes: 128, trim: true
    )
    guard !name.contains("/") else {
      throw LocalHTTPError(status: 400, message: "Analyst file names cannot contain slashes")
    }
    let content = try localAnalystContent(file["content"])
    var result: [String: Any] = [
      "id": try apiCollectionInteger(file["id"], label: "Analyst file ID", minimum: 1),
      "folder_id": try apiCollectionInteger(
        file["folder_id"], label: "Analyst file folder ID", minimum: 1
      ),
      "name": name,
      "kind": kind,
      "language": language,
      "content": content.0,
      "content_bytes": content.1,
    ]
    if requireMetadata {
      guard try apiCollectionInteger(
        file["content_bytes"], label: "Analyst file byte count"
      ) == content.1 else {
        throw LocalHTTPError(status: 400, message: "Analyst file byte count is invalid")
      }
      let created = try apiCollectionInteger(
        file["created_at_ms"], label: "Analyst file creation time"
      )
      let updated = try apiCollectionInteger(
        file["updated_at_ms"], label: "Analyst file update time"
      )
      guard updated >= created else {
        throw LocalHTTPError(status: 400, message: "Analyst file timestamps are invalid")
      }
      result["created_at_ms"] = created
      result["updated_at_ms"] = updated
    }
    return result
  }

  private func normalizeLocalAnalystWorkspace(_ value: Any?) throws -> [String: Any] {
    guard let document = value as? [String: Any],
      apiCollectionExactKeys(
        document,
        ["contract_version", "document_kind", "generation", "updated_at_ms", "folders", "files", "limits"]
      ),
      try apiCollectionInteger(document["contract_version"], label: "Analyst contract version") == 1,
      document["document_kind"] as? String == "local-analyst-workspace",
      // A document written under other limits still reads; the next save
      // records these.
      document["limits"] is [String: Any],
      let rawFolders = document["folders"] as? [Any],
      !rawFolders.isEmpty,
      let rawFiles = document["files"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst workspace document contract is invalid")
    }
    let generation = try apiCollectionInteger(
      document["generation"], label: "Analyst workspace generation"
    )
    let updatedAt = try apiCollectionInteger(
      document["updated_at_ms"], label: "Analyst workspace update time"
    )
    let folders = try rawFolders.map(normalizeLocalAnalystFolder)
    let files = try rawFiles.map { try normalizeLocalAnalystFile($0, requireMetadata: true) }
    var foldersByID: [Int: [String: Any]] = [:]
    for folder in folders {
      let identifier = folder["id"] as! Int
      guard foldersByID[identifier] == nil else {
        throw LocalHTTPError(status: 400, message: "Analyst folder IDs are duplicated")
      }
      foldersByID[identifier] = folder
    }
    guard let root = foldersByID[1], root["parent_id"] is NSNull,
      root["name"] as? String == "Analyst Workspace",
      !folders.contains(where: { ($0["id"] as! Int) != 1 && $0["parent_id"] is NSNull })
    else {
      throw LocalHTTPError(status: 400, message: "Analyst root folder is invalid")
    }
    // A folder reaches the root without a cycle once; a walk stops at a
    // folder already reached, so a hierarchy of any depth is checked in
    // linear time and a cycle is found on the walk that enters it.
    var reached: Set<Int> = []
    for folder in folders {
      var walked: Set<Int> = []
      var path: [Int] = []
      var current = folder
      while !reached.contains(current["id"] as! Int) {
        let identifier = current["id"] as! Int
        guard walked.insert(identifier).inserted else {
          throw LocalHTTPError(status: 400, message: "Analyst folder hierarchy is invalid")
        }
        path.append(identifier)
        if current["parent_id"] is NSNull { break }
        guard let parent = foldersByID[current["parent_id"] as! Int] else {
          throw LocalHTTPError(status: 400, message: "Analyst folder hierarchy is invalid")
        }
        current = parent
      }
      reached.formUnion(path)
    }
    var siblingNames = Set<String>()
    for folder in folders {
      let parent = folder["parent_id"] is NSNull ? "root" : String(folder["parent_id"] as! Int)
      let key = "\(parent)\u{0}\((folder["name"] as! String).lowercased())"
      guard siblingNames.insert(key).inserted else {
        throw LocalHTTPError(status: 400, message: "Analyst sibling name is duplicated")
      }
    }
    var fileIDs = Set<Int>()
    for file in files {
      let identifier = file["id"] as! Int
      let folderID = file["folder_id"] as! Int
      let key = "\(folderID)\u{0}\((file["name"] as! String).lowercased())"
      guard fileIDs.insert(identifier).inserted, foldersByID[folderID] != nil,
        siblingNames.insert(key).inserted
      else {
        throw LocalHTTPError(status: 400, message: "Analyst file ID, folder, or name is invalid")
      }
    }
    let normalized: [String: Any] = [
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": generation,
      "updated_at_ms": updatedAt,
      "folders": folders.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "files": files.sorted { ($0["id"] as! Int) < ($1["id"] as! Int) },
      "limits": localAnalystLimits(),
    ]
    if generation == 0 {
      guard updatedAt == 0, folders.count == 1, files.isEmpty else {
        throw LocalHTTPError(status: 400, message: "Analyst workspace generation zero must be empty")
      }
    }
    return normalized
  }

  private func decodeLocalAnalyst(_ data: Data?) throws -> [String: Any] {
    guard let data else { return emptyLocalAnalystWorkspace() }
    do {
      return try normalizeLocalAnalystWorkspace(JSONSerialization.jsonObject(with: data))
    } catch {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store is malformed")
    }
  }

  private func loadLocalAnalyst() throws -> [String: Any] {
    let descriptor = Darwin.open(localAnalystStoreURL.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
    if descriptor < 0 {
      if errno == ENOENT { return emptyLocalAnalystWorkspace() }
      throw LocalHTTPError(status: 500, message: "Analyst workspace store could not be opened safely")
    }
    defer { Darwin.close(descriptor) }
    var metadata = stat()
    guard fstat(descriptor, &metadata) == 0,
      (metadata.st_mode & S_IFMT) == S_IFREG
    else {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store must be a regular file")
    }
    do {
      var data = Data()
      data.reserveCapacity(Int(metadata.st_size))
      var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
      while true {
        let count = Darwin.read(descriptor, &buffer, buffer.count)
        if count < 0 {
          if errno == EINTR { continue }
          throw LocalHTTPError(status: 500, message: "Analyst workspace store could not be read")
        }
        if count == 0 { break }
        data.append(buffer, count: count)
      }
      return try decodeLocalAnalyst(data)
    } catch let error as LocalHTTPError where error.status == 500 {
      throw error
    } catch {
      throw LocalHTTPError(status: 500, message: "Analyst workspace store is malformed")
    }
  }

  func localAnalystResponse(ifNoneMatch: String?) throws -> (Data, Int, [String: String]) {
    let workspace = try loadLocalAnalyst()
    let generation = workspace["generation"] as! Int
    let etag = "\"local-analyst-\(generation)\""
    if ifNoneMatch == etag { return (Data(), 304, ["ETag": etag]) }
    return (
      try JSONSerialization.data(withJSONObject: workspace),
      200,
      ["ETag": etag]
    )
  }

  private func writeLocalAnalyst(_ workspace: [String: Any], lease: NativeWorkspaceLease) throws {
    var data = try JSONSerialization.data(withJSONObject: workspace)
    data.append(0x0a)
    try lease.write(data)
  }

  private func replaceLocalAnalyst(_ action: [String: Any]) throws -> (Data, Int, [String: String]) {
    guard apiCollectionExactKeys(action, ["action", "expected_generation", "folders", "files"]),
      action["action"] as? String == "replace_local_analyst_workspace",
      let rawFolders = action["folders"] as? [Any],
      let rawFiles = action["files"] as? [Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst workspace action is invalid")
    }
    let expected = try apiCollectionInteger(
      action["expected_generation"], label: "Expected analyst workspace generation"
    )
    let lease = try NativeWorkspaceLease(
      at: localAnalystStoreURL, label: "Analyst workspace", maximumBytes: nil
    )
    defer { lease.close() }
    let current = try decodeLocalAnalyst(lease.read())
    guard current["generation"] as? Int == expected else {
      throw LocalHTTPError(
        status: 409,
        message: "Analyst workspace changed in another window; refresh before saving"
      )
    }
    let folders = try rawFolders.map(normalizeLocalAnalystFolder)
    let contents = try rawFiles.map { try normalizeLocalAnalystFile($0, requireMetadata: false) }
    let existing = Dictionary(uniqueKeysWithValues:
      (current["files"] as? [[String: Any]] ?? []).map { ($0["id"] as! Int, $0) }
    )
    let now = Int(Date().timeIntervalSince1970 * 1_000)
    let files = contents.map { content -> [String: Any] in
      var result = content
      if let previous = existing[content["id"] as! Int] {
        result["created_at_ms"] = previous["created_at_ms"]
        let previousContent = previous.filter {
          !["content_bytes", "created_at_ms", "updated_at_ms"].contains($0.key)
        }
        let currentContent = content.filter { $0.key != "content_bytes" }
        result["updated_at_ms"] = NSDictionary(dictionary: previousContent).isEqual(to: currentContent)
          ? previous["updated_at_ms"] : now
      } else {
        result["created_at_ms"] = now
        result["updated_at_ms"] = now
      }
      return result
    }
    let candidate = try normalizeLocalAnalystWorkspace([
      "contract_version": 1,
      "document_kind": "local-analyst-workspace",
      "generation": expected + 1,
      "updated_at_ms": now,
      "folders": folders,
      "files": files,
      "limits": localAnalystLimits(),
    ])
    let candidateContent = ["folders": candidate["folders"]!, "files": candidate["files"]!]
    let currentContent = ["folders": current["folders"]!, "files": current["files"]!]
    let result: [String: Any]
    if NSDictionary(dictionary: candidateContent).isEqual(to: currentContent) {
      result = current
    } else {
      try writeLocalAnalyst(candidate, lease: lease)
      result = candidate
    }
    let generation = result["generation"] as! Int
    return (
      try JSONSerialization.data(withJSONObject: result),
      200,
      ["ETag": "\"local-analyst-\(generation)\""]
    )
  }

  func localAnalystRunnerState() throws -> Data {
    analystRunnerLock.lock()
    let activeRunID: Any = activeAnalystRunID ?? NSNull()
    analystRunnerLock.unlock()
    return try JSONSerialization.data(
      withJSONObject: [
        "protocol_version": 1,
        "available": FileManager.default.isExecutableFile(atPath: analystRunnerURL.path)
          && FileManager.default.isReadableFile(atPath: analystRunnerCoreURL.path),
        "active_run_id": activeRunID,
        "limits": localAnalystLimits(),
      ]
    )
  }

  private func normalizeLocalAnalystRun(_ action: [String: Any]) throws -> (Data, Int) {
    guard try apiCollectionInteger(action["protocol_version"], label: "Analyst protocol version") == 2
    else {
      throw LocalHTTPError(
        status: 400,
        message: "Analyst runs use protocol 2, which names the selected artifact by artifact_id and sha256"
      )
    }
    guard apiCollectionExactKeys(
      action,
      [
        "action", "protocol_version", "run_id", "script_id", "library_generation",
        "source", "variables", "evidence", "confirmed", "confirmed_sensitive",
      ]
    ), action["action"] as? String == "run_local_analyst_script",
      action["confirmed"] as? Bool == true,
      let confirmedSensitive = action["confirmed_sensitive"] as? Bool,
      let source = action["source"] as? String,
      !source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      let variables = action["variables"] as? [String: Any],
      var evidence = action["evidence"] as? [String: Any],
      apiCollectionExactKeys(
        evidence,
        [
          "events", "artifacts", "trace_edges", "signal_profiles", "vm_analysis",
          "selected_artifact", "summary",
        ]
      ),
      evidence["events"] is [Any], evidence["artifacts"] is [Any],
      evidence["trace_edges"] is [Any], evidence["signal_profiles"] is [Any],
      evidence["vm_analysis"] is NSNull || evidence["vm_analysis"] is [String: Any],
      evidence["selected_artifact"] is NSNull || evidence["selected_artifact"] is [String: Any],
      evidence["summary"] is [String: Any]
    else {
      throw LocalHTTPError(status: 400, message: "Analyst run action is malformed")
    }
    let runID = try apiCollectionInteger(action["run_id"], label: "Analyst run ID", minimum: 1)
    let scriptID = try apiCollectionInteger(
      action["script_id"], label: "Analyst script ID", minimum: 1
    )
    let generation = try apiCollectionInteger(
      action["library_generation"], label: "Analyst library generation"
    )
    // Private variables are the researcher's own values, of any number and
    // size; each is a named text value.
    for (name, rawValue) in variables {
      guard name.range(of: #"^[A-Za-z_][A-Za-z0-9_.-]*$"#, options: .regularExpression) != nil,
        rawValue is String
      else {
        throw LocalHTTPError(status: 400, message: "Analyst variable name or value is invalid")
      }
    }
    let workspace = try loadLocalAnalyst()
    guard workspace["generation"] as? Int == generation,
      let script = (workspace["files"] as? [[String: Any]])?.first(where: {
        $0["id"] as? Int == scriptID
      }),
      script["kind"] as? String == "analyst-script",
      script["language"] as? String == "javascript",
      script["content"] as? String == source
    else {
      throw LocalHTTPError(
        status: 409,
        message: "Only the current saved JavaScript analyst script can execute"
      )
    }
    // The script reads the stored, SHA-256 verified bytes of the artifact the
    // page selected, whatever their size, and its manifest record.
    var selectedBytes = Data()
    if let reference = evidence["selected_artifact"] as? [String: Any] {
      guard apiCollectionExactKeys(reference, ["artifact_id", "sha256"]),
        let artifactID = reference["artifact_id"] as? String,
        let sha256 = reference["sha256"] as? String,
        sha256.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil
      else {
        throw LocalHTTPError(status: 400, message: "Analyst selected artifact reference is invalid")
      }
      guard let artifact = try artifactEntries().first(where: {
        $0["artifact_id"] as? String == artifactID
      }) else {
        throw LocalHTTPError(status: 404, message: "Artifact not found")
      }
      // The kinds Sources never lists are read only with their own evidence,
      // never by a script, as in the Rust backend's analyst::Run::admit.
      guard ![
        "canvas_data_url", "request_body", "request_target", "request_headers",
        "response_headers", "cookie_list", "stack",
      ].contains(artifact["kind"] as? String ?? "") else {
        throw LocalHTTPError(
          status: 400,
          message: "Only an artifact Sources lists can be a run's selected artifact"
        )
      }
      guard artifact["sha256"] as? String == sha256 else {
        throw LocalHTTPError(
          status: 409,
          message: "The selected artifact changed; select it again before running"
        )
      }
      guard artifact["sensitive"] as? Bool != true || confirmedSensitive else {
        throw LocalHTTPError(
          status: 400,
          message: "Confirm inclusion of sensitive selected artifact bytes before running"
        )
      }
      selectedBytes = try verifiedArtifactBytes(artifact)
      var metadata: [String: Any] = [:]
      for field in [
        "protocol_version", "artifact_id", "session_id", "navigation_id", "frame_id",
        "parent_artifact_id", "creator_event_id", "execution_context_id", "capture_origin",
        "kind", "origin", "url", "mime_type", "byte_size", "sha256", "sensitive",
      ] {
        if let value = artifact[field], !(value is NSNull) { metadata[field] = value }
      }
      metadata["byte_size"] = selectedBytes.count
      evidence["selected_artifact"] = metadata
    }
    let runnerInput: [String: Any] = [
      "protocol_version": 2,
      "run_id": runID,
      "script_id": scriptID,
      "library_generation": generation,
      "source": source,
      "variables": variables,
      "evidence": evidence,
    ]
    // Runner input v2: one JSON line, then the selected artifact's bytes.
    var data = try JSONSerialization.data(withJSONObject: runnerInput)
    data.reserveCapacity(data.count + 1 + selectedBytes.count)
    data.append(0x0a)
    data.append(selectedBytes)
    return (data, runID)
  }

  /// A stored artifact's whole content, checked against its manifest's byte
  /// size and SHA-256 before anything reads it.
  private func verifiedArtifactBytes(_ artifact: [String: Any]) throws -> Data {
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

  private func localAnalystFailure(
    action: [String: Any],
    outcome: String,
    message: String,
    duration: Int
  ) throws -> Data {
    try JSONSerialization.data(
      withJSONObject: [
        "protocol_version": 1,
        "run_id": action["run_id"] ?? 0,
        "script_id": action["script_id"] ?? 0,
        "library_generation": action["library_generation"] ?? 0,
        "ok": false,
        "outcome": outcome,
        "result_type": "error",
        "result_text": "",
        "result_truncated": false,
        "logs": [],
        "logs_truncated": false,
        "duration_ms": max(duration, 0),
        "error": message,
      ]
    )
  }

  private func validateLocalAnalystResult(
    _ data: Data,
    action: [String: Any]
  ) throws -> Data {
    guard let result = try JSONSerialization.jsonObject(with: data) as? [String: Any],
      apiCollectionExactKeys(
        result,
        [
          "protocol_version", "run_id", "script_id", "library_generation", "ok", "outcome",
          "result_type", "result_text", "result_truncated", "logs", "logs_truncated",
          "duration_ms", "error",
        ]
      ),
      try apiCollectionInteger(result["protocol_version"], label: "Analyst result protocol") == 1,
      try apiCollectionInteger(result["run_id"], label: "Analyst result run ID")
        == apiCollectionInteger(action["run_id"], label: "Analyst run ID"),
      try apiCollectionInteger(result["script_id"], label: "Analyst result script ID")
        == apiCollectionInteger(action["script_id"], label: "Analyst script ID"),
      try apiCollectionInteger(result["library_generation"], label: "Analyst result generation")
        == apiCollectionInteger(action["library_generation"], label: "Analyst generation"),
      let ok = result["ok"] as? Bool,
      let outcome = result["outcome"] as? String,
      ["completed", "failed", "cancelled"].contains(outcome),
      ok == (outcome == "completed"),
      let resultType = result["result_type"] as? String, resultType.utf8.count <= 64,
      result["result_text"] is String,
      result["result_truncated"] is Bool,
      let logs = result["logs"] as? [[String: Any]],
      result["logs_truncated"] is Bool,
      (try? apiCollectionInteger(result["duration_ms"], label: "Analyst duration")) != nil,
      let error = result["error"] as? String,
      ok ? error.isEmpty : !error.isEmpty
    else {
      throw LocalHTTPError(status: 422, message: "Analyst runner returned a malformed result")
    }
    for log in logs {
      guard apiCollectionExactKeys(log, ["level", "text"]),
        let level = log["level"] as? String,
        ["log", "info", "warn", "error"].contains(level),
        log["text"] is String
      else {
        throw LocalHTTPError(status: 422, message: "Analyst runner returned a malformed log")
      }
    }
    return data
  }

  /// Runs until the script settles, the researcher cancels it, or the page
  /// that asked goes away (`task`); there is no deadline.
  private func runLocalAnalyst(
    _ action: [String: Any],
    task: ObjectIdentifier
  ) throws -> Data {
    guard FileManager.default.isExecutableFile(atPath: analystRunnerURL.path),
      FileManager.default.isReadableFile(atPath: analystRunnerCoreURL.path)
    else {
      throw LocalHTTPError(status: 409, message: "Packaged local analyst runner is unavailable")
    }
    let normalized = try normalizeLocalAnalystRun(action)
    let process = Process()
    process.executableURL = analystRunnerURL
    process.arguments = [analystRunnerCoreURL.path]
    process.environment = ["LANG": "C", "LC_ALL": "C", "TZ": "UTC"]
    let inputPipe = Pipe()
    let outputPipe = Pipe()
    let errorPipe = Pipe()
    process.standardInput = inputPipe
    process.standardOutput = outputPipe
    process.standardError = errorPipe
    let terminated = DispatchSemaphore(value: 0)
    process.terminationHandler = { _ in terminated.signal() }
    analystRunnerLock.lock()
    guard activeAnalystProcess == nil else {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 409, message: "Another local analyst script is already running")
    }
    do {
      try process.run()
      activeAnalystProcess = process
      activeAnalystRunID = normalized.1
      activeAnalystTask = task
      analystCancelRequested = false
      analystRunnerLock.unlock()
    } catch {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 500, message: "Could not start the packaged analyst runner")
    }

    let outputGroup = DispatchGroup()
    let outputLock = NSLock()
    var output = Data()
    var errorOutput = Data()
    outputGroup.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      let data = outputPipe.fileHandleForReading.readDataToEndOfFile()
      outputLock.lock()
      output = data
      outputLock.unlock()
      outputGroup.leave()
    }
    outputGroup.enter()
    DispatchQueue.global(qos: .utility).async {
      let data = errorPipe.fileHandleForReading.readDataToEndOfFile()
      outputLock.lock()
      errorOutput = data
      outputLock.unlock()
      outputGroup.leave()
    }
    let started = Date()
    // The input is written apart from this wait, so a runner that never reads
    // it can still be cancelled. A write after the runner ended fails with
    // EPIPE instead of signalling this app.
    let input = inputPipe.fileHandleForWriting
    _ = fcntl(input.fileDescriptor, F_SETNOSIGPIPE, 1)
    DispatchQueue.global(qos: .userInitiated).async {
      try? input.write(contentsOf: normalized.0)
      try? input.close()
    }
    terminated.wait()
    // Ending the runner closes its output, unless something it started still
    // holds the pipe. The slot is released either way.
    let drained = outputGroup.wait(timeout: .now() + 1) == .success
    let duration = Int(Date().timeIntervalSince(started) * 1_000)
    analystRunnerLock.lock()
    let cancelled = analystCancelRequested && activeAnalystProcess === process
    if activeAnalystProcess === process {
      activeAnalystProcess = nil
      activeAnalystRunID = nil
      activeAnalystTask = nil
      analystCancelRequested = false
    }
    analystRunnerLock.unlock()
    if cancelled {
      return try localAnalystFailure(
        action: action,
        outcome: "cancelled",
        message: "Analyst script cancelled",
        duration: duration
      )
    }
    if !drained {
      return try localAnalystFailure(
        action: action,
        outcome: "failed",
        message: "The analyst runner ended without closing its output",
        duration: duration
      )
    }
    outputLock.lock()
    let result = output
    let diagnostic = String(decoding: errorOutput, as: UTF8.self)
    outputLock.unlock()
    guard !result.isEmpty else {
      throw LocalHTTPError(
        status: 422,
        message: diagnostic.isEmpty ? "Analyst runner returned no result" : diagnostic
      )
    }
    return try validateLocalAnalystResult(result, action: action)
  }

  private func cancelLocalAnalyst(_ action: [String: Any]) throws -> Data {
    guard apiCollectionExactKeys(action, ["action", "run_id"]),
      action["action"] as? String == "cancel_local_analyst_script"
    else {
      throw LocalHTTPError(status: 400, message: "Analyst cancellation action is invalid")
    }
    let runID = try apiCollectionInteger(action["run_id"], label: "Analyst run ID", minimum: 1)
    analystRunnerLock.lock()
    guard let process = activeAnalystProcess, activeAnalystRunID == runID else {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 409, message: "The selected analyst run is no longer active")
    }
    analystCancelRequested = true
    process.terminate()
    analystRunnerLock.unlock()
    return try JSONSerialization.data(
      withJSONObject: ["ok": true, "run_id": runID, "cancel_requested": true]
    )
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

  func handleLocalAnalystAction(
    _ request: URLRequest,
    to task: WKURLSchemeTask
  ) {
    let action: [String: Any]
    do {
      let body = try requestBody(request, label: "Analyst action", maximumBytes: nil)
      guard let value = try JSONSerialization.jsonObject(with: body) as? [String: Any],
        let kind = value["action"] as? String
      else {
        throw LocalHTTPError(status: 400, message: "Analyst action body is malformed")
      }
      action = value
      if kind == "replace_local_analyst_workspace" {
        let response = try replaceLocalAnalyst(value)
        send(
          response.0,
          contentType: "application/json; charset=utf-8",
          status: response.1,
          headers: response.2,
          to: task
        )
        return
      }
      if kind == "cancel_local_analyst_script" {
        send(
          try cancelLocalAnalyst(value),
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
        return
      }
      guard kind == "run_local_analyst_script" else {
        throw LocalHTTPError(status: 400, message: "Analyst workspace action is invalid")
      }
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, to: task)
      return
    } catch {
      sendError(error.localizedDescription, status: 500, to: task)
      return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      do {
        self.send(
          try self.runLocalAnalyst(action, task: ObjectIdentifier(task)),
          contentType: "application/json; charset=utf-8",
          status: 200,
          headers: [:],
          to: task
        )
      } catch let error as LocalHTTPError {
        self.sendError(error.message, status: error.status, to: task)
      } catch {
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

  private func artifactEntries() throws -> [[String: Any]] {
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
