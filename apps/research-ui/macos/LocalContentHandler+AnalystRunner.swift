import Darwin
import Foundation
import WebKit

// Analyst script runs on reb://: one run at a time in the packaged
// OriginTraceAnalystRunner (AnalystRunner.swift), with the evidence the page
// sends and the selected artifact checked against its manifest, and the
// analyst action route that also replaces the workspace.

extension LocalContentHandler {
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

  private func normalizeLocalAnalystRun(_ action: [String: Any]) throws -> Data {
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
        "response_headers", "cookie_list", "stack", "websocket_messages",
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
    // Runner input v3: a JSON line with the run and empty evidence lists, then
    // lines `["events",[...]]` that add records to one list, then an empty
    // line, then the selected artifact's bytes. Each line is one JavaScript
    // string in the runner, which cannot hold a large store whole.
    let evidenceLists = ["events", "artifacts", "trace_edges", "signal_profiles"].map {
      ($0, evidence.updateValue([Any](), forKey: $0) as? [Any] ?? [])
    }
    let header: [String: Any] = [
      "protocol_version": 3,
      "run_id": runID,
      "script_id": scriptID,
      "library_generation": generation,
      "source": source,
      "variables": variables,
      "evidence": evidence,
    ]
    var data = try JSONSerialization.data(withJSONObject: header)
    data.append(0x0a)
    for (name, records) in evidenceLists {
      try Self.appendAnalystRecords(records, named: name, to: &data)
    }
    data.append(0x0a)
    data.append(selectedBytes)
    return data
  }

  /// One evidence list as lines of runner input v3. A line holds at most 16 MiB
  /// of records, unless one record is longer.
  private static func appendAnalystRecords(
    _ records: [Any], named name: String, to data: inout Data
  ) throws {
    var held = 0
    for record in records {
      let text = try autoreleasepool {
        try JSONSerialization.data(withJSONObject: record, options: .fragmentsAllowed)
      }
      if held > 0 && held + text.count > 16 * 1_024 * 1_024 {
        data.append(contentsOf: "]]\n".utf8)
        held = 0
      }
      data.append(contentsOf: (held == 0 ? "[\"\(name)\",[" : ",").utf8)
      data.append(text)
      held += text.count
    }
    if held > 0 { data.append(contentsOf: "]]\n".utf8) }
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

  /// Takes the one run slot when the request arrives, so Cancel finds the run
  /// while a large one is still being checked and encoded.
  private func reserveAnalystRun(_ action: [String: Any], task: ObjectIdentifier) throws {
    let runID = try apiCollectionInteger(action["run_id"], label: "Analyst run ID", minimum: 1)
    analystRunnerLock.lock()
    defer { analystRunnerLock.unlock() }
    guard activeAnalystTask == nil else {
      throw LocalHTTPError(status: 409, message: "Another local analyst script is already running")
    }
    activeAnalystRunID = runID
    activeAnalystTask = task
    analystCancelRequested = false
  }

  /// Runs until the script settles, the researcher cancels it, or the page
  /// that asked goes away; there is no deadline. The slot is held already.
  private func runLocalAnalyst(_ action: [String: Any]) throws -> Data {
    defer {
      analystRunnerLock.lock()
      activeAnalystProcess = nil
      activeAnalystRunID = nil
      activeAnalystTask = nil
      analystCancelRequested = false
      analystRunnerLock.unlock()
    }
    guard FileManager.default.isExecutableFile(atPath: analystRunnerURL.path),
      FileManager.default.isReadableFile(atPath: analystRunnerCoreURL.path)
    else {
      throw LocalHTTPError(status: 409, message: "Packaged local analyst runner is unavailable")
    }
    let runnerInput = try normalizeLocalAnalystRun(action)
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
    if analystCancelRequested {
      analystRunnerLock.unlock()
      return try localAnalystFailure(
        action: action,
        outcome: "cancelled",
        message: "Analyst script cancelled before it started",
        duration: 0
      )
    }
    do {
      try process.run()
      activeAnalystProcess = process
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
      try? input.write(contentsOf: runnerInput)
      try? input.close()
    }
    terminated.wait()
    // Ending the runner closes its output, unless something it started still
    // holds the pipe. The slot is released either way.
    let drained = outputGroup.wait(timeout: .now() + 1) == .success
    let duration = Int(Date().timeIntervalSince(started) * 1_000)
    analystRunnerLock.lock()
    let cancelled = analystCancelRequested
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
    guard activeAnalystRunID == runID else {
      analystRunnerLock.unlock()
      throw LocalHTTPError(status: 409, message: "The selected analyst run is no longer active")
    }
    analystCancelRequested = true
    activeAnalystProcess?.terminate()
    analystRunnerLock.unlock()
    return try JSONSerialization.data(
      withJSONObject: ["ok": true, "run_id": runID, "cancel_requested": true]
    )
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
      try reserveAnalystRun(value, task: ObjectIdentifier(task))
    } catch let error as LocalHTTPError {
      sendError(error.message, status: error.status, code: error.code, to: task)
      return
    } catch {
      sendError(error.localizedDescription, status: 500, to: task)
      return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      do {
        self.send(
          try self.runLocalAnalyst(action),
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
}
