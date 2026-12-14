import Darwin
import Foundation

// The Local Analyst Workspace on reb://: the researcher's library of analyst
// folders, files and variables, one versioned JSON document read whole and
// replaced under the workspace lease (NativeWorkspaceLease.swift).

extension LocalContentHandler {
  // The library has no byte limit and a run no deadline or size limit, as in
  // the Rust backend's workspace::Kind::Analyst.
  /// The library holds the researcher's own folders, files and variables,
  /// as many and as large as they make, so it records no limits.
  func localAnalystLimits() -> [String: Int] {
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

  func loadLocalAnalyst() throws -> [String: Any] {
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

  func replaceLocalAnalyst(_ action: [String: Any]) throws -> (Data, Int, [String: String]) {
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
}
