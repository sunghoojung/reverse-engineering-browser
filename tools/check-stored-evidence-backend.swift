import CryptoKit
import Foundation

// Compiled with the production forwarder by scripts/build-research-app.sh and run against the backend it packages.
@main
enum StoredEvidenceBackendChecks {
  static func main() throws {
    precondition(CommandLine.arguments.count == 2, "usage: check-stored-evidence-backend BACKEND")
    let root = FileManager.default.temporaryDirectory.appendingPathComponent("reb-stored-backend-\(UUID().uuidString)")
    let artifacts = root.appendingPathComponent("artifacts/blobs", isDirectory: true)
    try FileManager.default.createDirectory(at: artifacts, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: root) }

    func request(_ path: String, method: String = "GET", body: String? = nil, etag: String? = nil) -> URLRequest {
      var request = URLRequest(url: URL(string: "reb://app\(path)")!)
      request.httpMethod = method
      request.httpBody = body.map { Data($0.utf8) }
      if let etag { request.setValue(etag, forHTTPHeaderField: "If-None-Match") }
      return request
    }
    for route in StoredEvidenceBackend.getRoutes { precondition(StoredEvidenceBackend.serves(request(route)), route) }
    precondition(StoredEvidenceBackend.serves(request("/api/events?request_id=1&limit=5")))
    for route in StoredEvidenceBackend.postRoutes { precondition(StoredEvidenceBackend.serves(request(route, method: "POST")), route) }
    // The workspace pages the whole catalog, and a bare list is a page of it too; the scheme handler
    // once answered the bare list with its newest records and no cursor to the rest.
    for path in ["/api/artifacts?after=0&limit=1", "/api/artifacts?artifact_id=1&limit=1", "/api/artifacts?limit=500", "/api/artifacts"] {
      precondition(StoredEvidenceBackend.serves(request(path)), path)
    }
    for path in ["/api/events", "/api/events?limit=5000"] {
      precondition(StoredEvidenceBackend.serves(request(path)) && StoredEvidenceBackend.isEventPoll(request(path)), path)
    }
    precondition(!StoredEvidenceBackend.isEventPoll(request("/api/events?request_id=1&limit=5")))
    // The page reads the session summary (the store's first record time and the
    // bodies not kept) and an ended session's completeness verdict; the window
    // is a stored one, so both come from the bundled backend, not from a 404.
    for path in ["/api/session/summary", "/api/session/completeness"] {
      precondition(StoredEvidenceBackend.serves(request(path)), "\(path) is read from the backend")
    }
    for path in ["/api/artifacts/1/content", "/api/health", "/api/native-debugger/actions"] {
      precondition(!StoredEvidenceBackend.serves(request(path)), "\(path) stays native")
    }

    var lines = ""
    for (sequence, (request, type, status)) in [(1, "request_started", 0), (1, "request_completed", 200),
      (2, "request_started", 0), (3, "request_started", 0)].enumerated() {
      let payload = type == "request_started" ? "GET fixture.test" : "completed"
      let hex = payload.utf8.map { String(format: "%02x", $0) }.joined()
      lines += #"{"protocol_version":3,"session_id":"1","sequence_number":"\#(sequence + 1)","monotonic_time_ns":"\#((sequence + 1) * 1000)","navigation_id":"0","frame_id":"9","artifact_id":"0","parent_event_id":"0","request_id":"\#(request)","process_id":7,"thread_id":1,"tab_id":1,"category":"network","type":"\#(type)","flags":0,"status_code":\#(status),"error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":11,"initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex","payload":"\#(hex)","payload_size":\#(payload.utf8.count),"payload_truncated":false}"# + "\n"
    }
    try Data(lines.utf8).write(to: root.appendingPathComponent("events.jsonl"))
    let source = Data("function f(a,b){return a+b}".utf8)
    let digest = SHA256.hash(data: source).map { String(format: "%02x", $0) }.joined()
    try source.write(to: artifacts.appendingPathComponent("\(digest).bin"))
    try Data((#"{"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"2","frame_id":"9","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://fixture.test/a.js","mime_type":"text/javascript","byte_size":\#(source.count),"sha256":"\#(digest)","sensitive":false,"content_path":"blobs/\#(digest).bin"}"# + "\n").utf8)
      .write(to: root.appendingPathComponent("artifacts/manifest.jsonl"))

    var stores: [String] = []
    for (flag, name) in [("--store", "events.jsonl"), ("--trace-store", "trace.jsonl"), ("--signal-store", "signals.jsonl"),
      ("--artifacts", "artifacts"), ("--api-collection", "collection.json"), ("--local-analyst", "analyst.json"),
      ("--js-invocation-site-store", "sites.json")] {
      stores += [flag, root.appendingPathComponent(name).path]
    }
    let backend = StoredEvidenceBackend(executableURL: URL(fileURLWithPath: CommandLine.arguments[1]), arguments: stores)
    func call(_ request: URLRequest, on service: StoredEvidenceBackend? = nil) -> (status: Int, tag: String?, json: [String: Any]) {
      let done = DispatchSemaphore(value: 0)
      var result: (Int, String?, [String: Any]) = (0, nil, [:])
      (service ?? backend).forward(request) { body, status, _, headers in
        result = (status, headers["ETag"], (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:])
        done.signal()
      }
      precondition(done.wait(timeout: .now() + 60) == .success, "no reply for \(request.url!)")
      return result
    }

    let catalog = call(request("/api/artifacts?after=0&limit=1"))
    let catalogQuery = catalog.json["query"] as? [String: Any]
    precondition(catalog.status == 200 && catalogQuery?["next_after"] != nil, "the probe answers with a paged query: \(catalog)")
    precondition((catalog.json["artifacts"] as? [[String: Any]])?.first?["content_path"] == nil, "manifest paths stay private: \(catalog.json)")
    let bare = call(request("/api/artifacts"))
    let bareQuery = bare.json["query"] as? [String: Any]
    precondition(bare.status == 200 && (bare.json["artifacts"] as? [[String: Any]])?.count == 1
      && bareQuery?["next_after"] != nil && bareQuery?["next_before"] is NSNull, "the bare list is a page of the whole manifest: \(bare)")

    let index = call(request("/api/requests?limit=10"))
    precondition(index.status == 200 && index.json["format"] as? String == "reb-request-index-v2", "\(index)")
    precondition(index.json["total"] as? Int == 3, "every stored request is indexed: \(index.json)")
    guard let tag = index.tag else { preconditionFailure("the index answer carries its ETag") }
    precondition(call(request("/api/requests?limit=10", etag: tag)).status == 304)
    let events = call(request("/api/events?session_id=1&process_id=7&request_id=1&category=network&after=0&limit=2"))
    precondition(events.status == 200, "\(events)")
    precondition((events.json["events"] as? [[String: Any]])?.compactMap { $0["type"] as? String }
      == ["request_started", "request_completed"], "a filtered read returns only that request: \(events.json)")
    precondition(call(request("/api/events?limit=5&misspelled=1")).status == 400, "an unknown filter fails")
    // The bare poll counts over the whole store and carries the app's broker
    // state; the tag changes with it, so a stale broker state is never a 304.
    func poll(_ overlay: StoredEvidenceBackend.Overlay, etag: String? = nil) -> (status: Int, tag: String?, json: [String: Any]) {
      let done = DispatchSemaphore(value: 0)
      var result: (Int, String?, [String: Any]) = (0, nil, [:])
      backend.forward(request("/api/events?limit=5000", etag: etag), overlay: overlay) { body, status, _, headers in
        result = (status, headers["ETag"], (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:])
        done.signal()
      }
      precondition(done.wait(timeout: .now() + 60) == .success, "no reply for the event poll")
      return result
    }
    let stored = StoredEvidenceBackend.Overlay(fields: ["broker_connected": true, "capture_mode": "live"], tag: "live-1")
    var window = poll(stored)
    for _ in 0..<50 where (window.json["event_window"] as? [String: Any])?["scope"] as? String != "store" {
      Thread.sleep(forTimeInterval: 0.1)
      window = poll(stored)
    }
    precondition(window.status == 200 && window.json["count"] as? Int == 4, "\(window)")
    precondition(window.json["capture_mode"] as? String == "live" && window.json["broker_connected"] as? Bool == true, "\(window.json)")
    precondition((window.json["event_window"] as? [String: Any])?["scope"] as? String == "store", "\(window.json)")
    precondition(window.json["sequence_gaps"] as? String == "0", "\(window.json)")
    guard let pollTag = window.tag, pollTag.hasSuffix("-live-1\"") else { preconditionFailure("the poll tag names the overlay: \(window)") }
    precondition(poll(stored, etag: pollTag).status == 304, "an unchanged poll is not modified")
    let disconnected = StoredEvidenceBackend.Overlay(fields: ["broker_connected": false, "capture_mode": "live"], tag: "live-0")
    let changed = poll(disconnected, etag: pollTag)
    precondition(changed.status == 200 && changed.json["broker_connected"] as? Bool == false, "\(changed)")
    let stack = call(request("/api/request-stack?process_id=7&request_id=1"))
    precondition(stack.status == 200 && stack.json["status"] as? String == "not_recorded", "\(stack)")
    for path in ["/api/request-headers?session_id=1&request_id=1", "/api/request-cookies?session_id=1&request_id=1",
      "/api/cookie-provenance?session_id=1&name=sid"] {
      precondition(call(request(path)).status == 200, path)
    }
    let layout = call(request("/api/source-format?session_id=1&artifact_id=1"))
    precondition(layout.status == 200 && layout.json["schema"] as? String == "source-format-v2"
      && layout.json["status"] as? String == "formatted", "\(layout)")
    // The HAR save streams the backend's answer to a file; an error answer writes nothing.
    guard let firstRow = (index.json["requests"] as? [[String: Any]])?.first?["id"] as? String else {
      preconditionFailure("the index lists a row: \(index.json)")
    }
    precondition(call(request("/api/requests/har?rows=\(firstRow)")).status == 200, "the page's one-row HAR read is forwarded")
    let har = root.appendingPathComponent("saved.har")
    func save(_ query: String) -> StoredEvidenceBackend.Failure? {
      let done = DispatchSemaphore(value: 0)
      var failure: StoredEvidenceBackend.Failure?
      backend.download(path: "/api/requests/har", query: query, to: har) { failure = $0; done.signal() }
      precondition(done.wait(timeout: .now() + 60) == .success, "no answer for the HAR save")
      return failure
    }
    for query in ["sort=capture&order=asc", "rows=\(firstRow)&credential_values=1"] {
      precondition(save(query) == nil, query)
      let archive = (try JSONSerialization.jsonObject(with: Data(contentsOf: har)) as? [String: Any])?["log"] as? [String: Any]
      let summary = archive?["_reb"] as? [String: Any]
      // Whole, though no entry is: these requests have no header or body record.
      let entries = (archive?["entries"] as? [Any])?.count ?? 0
      precondition(summary?["error"] is NSNull && entries > 0 && summary?["incomplete_entries"] as? Int == entries, "\(query): \(String(describing: archive))")
    }
    let before = try Data(contentsOf: har)
    let missingRow = save("rows=missing-row")
    precondition(missingRow?.status == 404 && missingRow?.message.contains("missing-row") == true, "\(String(describing: missingRow))")
    let after = try Data(contentsOf: har)
    precondition(after == before, "an error answer leaves the saved file as it was")
    // Analyses of an artifact are forwarded too, and the packaged backend runs
    // its sibling worker for them.
    let facts = call(request("/api/source-facts?session_id=1&artifact_id=1"))
    precondition(facts.status == 200 && facts.json["schema"] as? String == "reb-javascript-source-facts-v2", "\(facts)")
    let bindings = call(request("/api/source-facts/rows?session_id=1&artifact_id=1&table=bindings"))
    precondition(bindings.status == 200 && bindings.json["schema"] as? String == "reb-javascript-source-fact-rows-v2"
      && (bindings.json["total"] as? Int ?? 0) > 0, "\(bindings)")
    let cleanup = call(request("/api/deobfuscation?artifact_id=1&mode=derived"))
    precondition(cleanup.status == 200 && cleanup.json["engine"] as? String == "rust-oxc"
      && cleanup.json["representation"] != nil, "\(cleanup)")
    let map = call(request("/api/artifact-map?artifact_id=1"))
    precondition(map.status == 200 && map.json["schema"] as? String == "artifact-map-v1", "\(map)")
    // Cross-references, the Flow graph, the VM analysis with its two documents and the tracked functions are read of
    // the stores like the rest: a stored window once refused them although this backend answers each.
    for (path, field) in [("/api/xrefs?kind=artifact&session_id=1&artifact_id=1&direction=both&limit=5", "counts"),
      ("/api/flow-graph?session_id=1", "stacks"), ("/api/session/context", "capture_mode"), ("/api/js-invocation-sites", "sites"),
      ("/api/analysis/vm/experiments", "records"), ("/api/wasm/runs?limit=1", "runs")] {
      let answer = call(request(path))
      precondition(StoredEvidenceBackend.serves(request(path)), path)
      precondition(answer.status == 200 && answer.json[field] != nil, "\(path): \(answer)")
    }
    var analysis = call(request("/api/analysis/vm?view=findings&wait_ms=2000"))
    for _ in 0..<30 where analysis.status == 202 { analysis = call(request("/api/analysis/vm?view=findings&wait_ms=2000")) }
    precondition(analysis.status == 200 && analysis.json["document_kind"] as? String == "vm-analysis",
      "a session the analyzer never read is analyzed on demand: \(analysis)")
    for path in ["/api/analysis/vm/opcodes?wait_ms=2000", "/api/analysis/vm/host-links?wait_ms=2000"] {
      precondition(StoredEvidenceBackend.serves(request(path)) && call(request(path)).status == 200, path)
    }
    // What the page computes from a body of its own runs here too. The body has no limit but the operation's: this
    // graph is far over the 64 KiB the forwarder once allowed.
    let nodes = Array(repeating: "[120,40]", count: 12_000).joined(separator: ",")
    let graph = #"{"graphs":[{"nodes":[\#(nodes)],"edges":[[0,1]]}]}"#
    let laidOut = call(request("/api/graph-layout", method: "POST", body: graph))
    precondition(graph.utf8.count > 64 * 1024 && laidOut.status == 200 && laidOut.json["schema"] as? String == "graph-layout-v1", "\(laidOut)")
    let package = call(request("/api/evidence/packages/validate", method: "POST", body: "{}"))
    precondition(package.status == 200 && package.json["status"] as? String == "invalid", "\(package)")
    // Every other forwarded action reaches its own operation, which answers an empty body with what is wrong in it.
    for route in StoredEvidenceBackend.postRoutes.subtracting(["/api/evidence/packages/validate"]) {
      let answer = call(request(route, method: "POST", body: "{}"))
      precondition((400..<500).contains(answer.status) && answer.status != 404 && answer.status != 405, "\(route): \(answer)")
    }
    // What the page is told needs a live session does: the same backend, with no session, refuses it.
    for (route, body) in [("/api/capture/actions", #"{"action":"stop"}"#), ("/api/session/actions", #"{"action":"end","confirm":true}"#)] {
      let answer = call(request(route, method: "POST", body: body))
      precondition(answer.status == 409 && answer.json["code"] as? String == "idle_backend", "\(route): \(answer)")
    }
    for route in StoredEvidenceBackend.liveOnly.keys {
      precondition(!StoredEvidenceBackend.serves(request(route)) && !StoredEvidenceBackend.serves(request(route, method: "POST")), route)
    }
    let notWasm = call(request("/api/wasm?artifact_id=1"))
    precondition(notWasm.status == 400, "the Rust provider refuses a JavaScript artifact as Wasm: \(notWasm)")
    let debugger = call(request("/api/native-debugger"))
    precondition(debugger.status == 200 && debugger.json["availability"] as? String == "unsupported", "\(debugger)")
    let action = call(request("/api/native-debugger/actions", method: "POST",
      body: #"{"action":"resume","target_id":"22","lease_id":"1"}"#))
    precondition(action.status == 503 && action.json["code"] as? String == "dependency_unavailable", "\(action)")

    precondition(backend.running)
    backend.stop()
    precondition(!backend.running, "stop ends the backend")
    precondition(call(request("/api/requests?limit=1")).status == 200, "the next read starts it again")
    backend.stop()

    // Forwards start in order on one queue. One cancelled while an earlier one
    // starts the backend never reaches it, and still replies exactly once.
    let starting = DispatchSemaphore(value: 0), cancelled = DispatchSemaphore(value: 0)
    var startingStatus = 0, cancelledStatus = 0, cancelledReplies = 0
    backend.forward(request("/api/requests?limit=1")) { _, status, _, _ in startingStatus = status; starting.signal() }
    backend.forward(request("/api/deobfuscation?artifact_id=1&mode=derived")) { _, status, _, _ in
      cancelledStatus = status
      cancelledReplies += 1
      cancelled.signal()
    }.cancel()
    precondition(starting.wait(timeout: .now() + 60) == .success && startingStatus == 200, "the first forward is answered")
    precondition(cancelled.wait(timeout: .now() + 60) == .success && cancelledStatus == 499, "a cancelled forward is not sent")
    Thread.sleep(forTimeInterval: 0.2)
    precondition(cancelledReplies == 1, "a cancelled forward replies once")
    backend.stop()

    // An ended session folder opened for review: the app starts the backend with the folder's four
    // stores (EvidenceStores.session), and the verdict reads the stop records and the launcher's
    // capture configuration from beside them. A folder that holds its records, written by the same
    // rules as the launcher, broker and receiver, reads complete; if the arguments did not lead to
    // those files every ended session would read unproven in the app while the API said otherwise.
    let ended = root.appendingPathComponent("ended", isDirectory: true)
    try FileManager.default.createDirectory(at: ended.appendingPathComponent("artifacts"), withIntermediateDirectories: true)
    var endedLines = ""
    for (sequence, (request, type, status)) in [(1, "request_started", 0), (1, "request_completed", 200),
      (2, "request_started", 0), (3, "request_started", 0)].enumerated() {
      let hex = (type == "request_started" ? "GET fixture.test" : "completed").utf8.map { String(format: "%02x", $0) }.joined()
      let size = type == "request_started" ? "GET fixture.test".utf8.count : "completed".utf8.count
      endedLines += #"{"protocol_version":3,"session_id":"1","sequence_number":"\#(sequence + 1)","monotonic_time_ns":"\#((sequence + 1) * 1000)","navigation_id":"0","frame_id":"9","artifact_id":"0","parent_event_id":"0","request_id":"\#(request)","process_id":7,"thread_id":1,"tab_id":1,"category":"network","type":"\#(type)","flags":0,"status_code":\#(status),"error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":11,"initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex","payload":"\#(hex)","payload_size":\#(size),"payload_truncated":false}"# + "\n"
    }
    // The browser looked for connections from the start and found none (protocol/native-websocket-v1.md): without this
    // record the verdict names them as not recorded. Version 1, size 80, when 1 (started), flags 7.
    let recorderPayload = "0100" + "5000" + "01" + "07" + String(repeating: "00", count: 74)
    endedLines += #"{"protocol_version":3,"session_id":"1","sequence_number":"5","monotonic_time_ns":"4500","navigation_id":"0","frame_id":"0","artifact_id":"0","parent_event_id":"0","request_id":"0","process_id":7,"thread_id":1,"tab_id":0,"category":"network","type":"websocket_recorder","flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex","payload":"\#(recorderPayload)","payload_size":80,"payload_truncated":false}"# + "\n"
    // The browser's capture_stream_end for process 7: numbers 1 to 5, all stored, clean stop
    // (protocol/capture-completeness-v1.md). Version 1, size 64, reason 1, stream process 7, first 1, last 5.
    let endPayload = "0100" + "4000" + "0100" + "0000" + "07000000" + "00000000" + "0100000000000000" + "0500000000000000"
      + String(repeating: "00", count: 32)
    endedLines += #"{"protocol_version":3,"session_id":"1","sequence_number":"6","monotonic_time_ns":"5000","navigation_id":"0","frame_id":"0","artifact_id":"0","parent_event_id":"0","request_id":"0","process_id":7,"thread_id":1,"tab_id":0,"category":"runtime","type":"capture_stream_end","flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex","payload":"\#(endPayload)","payload_size":64,"payload_truncated":false}"# + "\n"
    let endedEvents = ended.appendingPathComponent("events.jsonl")
    try Data(endedLines.utf8).write(to: endedEvents)
    let endedBytes = Data(endedLines.utf8).count
    let brokerRecord = #"{"schema":"reb-broker-stop-v1","state":"stopped","clean":true,"reason":"stop_signal","detail":"","mode":"socket","session_id":"1","browser_connected":false,"connection":{"authenticated":true,"records_received":6},"drain":{"attempted":true,"completed":true,"kind":"session_end","browser_open":false,"records":0,"stream_ends":0,"partial_bytes":0},"stores":{"events_bytes":\#(endedBytes),"events_lines":6,"origin_trace_lines":0,"request_signal_lines":0},"durability":{"synced":true,"full_sync":true},"counters":{"accepted":6,"invalid":0,"refusals_recorded":0,"category_rejected":0,"expired":0,"sequence_gaps":0,"sequence_gaps_saturated":false,"queue_drops":0,"queue_drops_saturated":false,"sequence_tracking_evictions":0,"evicted":0,"stream_ends":1},"origin_trace_index":null,"request_signal_index":null}"#
    // The broker writes its stop record as a fixed 4096 byte file, JSON padded with spaces.
    var padded = Data(brokerRecord.utf8)
    padded.append(Data(repeating: 0x20, count: 4095 - padded.count))
    padded.append(0x0a)
    try padded.write(to: ended.appendingPathComponent("events.jsonl.broker-stop-v1.json"))
    try Data(#"{"schema":"reb-receiver-stop-v1","state":"stopped","clean":true,"reason":"end_of_input","detail":"","mode":"socket","session_id":"1","streams":{"opened":0,"finished":0,"aborted":0,"abandoned":0,"open_at_stop":0,"dropped_after_refusal":0},"artifacts":{"accepted":0,"manifest_bytes":0},"refusals":{"invalid":0,"sensitive_rejected":0,"conflicts":0,"io_errors":0,"disk_reserve":0},"recovery":{"removed_stream_files":0,"recovered_manifest_bytes":0,"earlier_runs_killed":0},"durability":{"synced":true,"full_sync":true}}"#.utf8)
      .write(to: ended.appendingPathComponent("artifacts/receiver-stop-v1.json"))
    try Data(#"{"schema":"reb-capture-configuration-v1","complete_recording":false,"artifact_receiver":true,"category_mask":4095,"category_mask_complete":true,"duration_limited":false,"duration_seconds":null,"captures":{"request_content":true,"canvas_images":true,"wasm_dispatch":true,"wasm_call_indirect":true,"wasm_every_record":true,"request_stacks":true,"promise_stacks":true,"js_invocation_sites":true,"browser_internal":true,"extension_traffic":true},"support":{"request_content":"on","canvas_images":"on","wasm_dispatch":"on","wasm_call_indirect":"on","request_stacks":"on","promise_stacks":"on","js_invocation":"armed"},"limits":{"wasm_samples_per_function":null,"wasm_samples_per_indirect_site":null,"wasm_function_allow":null,"wasm_function_deny":null,"wasm_module_allowlist_sha256":null,"js_invocation_sites_sha256":null,"artifact_disk_reserve_mib":4096}}"#.utf8)
      .write(to: ended.appendingPathComponent("capture-configuration-v1.json"))
    var endedStores: [String] = []
    for (flag, path) in [("--store", endedEvents), ("--trace-store", ended.appendingPathComponent("origin-trace.jsonl")),
      ("--signal-store", ended.appendingPathComponent("request-signals.jsonl")), ("--artifacts", ended.appendingPathComponent("artifacts", isDirectory: true)),
      ("--api-collection", root.appendingPathComponent("collection.json")), ("--local-analyst", root.appendingPathComponent("analyst.json")),
      ("--js-invocation-site-store", root.appendingPathComponent("sites.json"))] {
      endedStores += [flag, path.path]
    }
    let review = StoredEvidenceBackend(executableURL: URL(fileURLWithPath: CommandLine.arguments[1]), arguments: endedStores)
    defer { review.stop() }
    let verdict = call(request("/api/session/completeness"), on: review)
    precondition(verdict.status == 200 && verdict.json["verdict"] as? String == "complete",
      "a session folder that holds its stop records and configuration reads complete in the stored window: \(verdict)")
    precondition((verdict.json["causes"] as? [Any])?.isEmpty == true && verdict.json["qualifier"] is NSNull, "\(verdict)")
    // The page also reads the summary, whose verdict is the same one, and the store's first record time.
    let summary = call(request("/api/session/summary"), on: review)
    let summaryVerdict = (summary.json["completeness"] as? [String: Any])?["verdict"] as? String
    let firstTime = (summary.json["events"] as? [String: Any])?["first_time_ns"] as? String
    precondition(summary.status == 200 && summaryVerdict == "complete" && firstTime == "1000", "\(summary)")
    // The same folder without its configuration and stop records is not complete: the reads above
    // are the files', not a default.
    let unrecorded = root.appendingPathComponent("unrecorded", isDirectory: true)
    try FileManager.default.createDirectory(at: unrecorded.appendingPathComponent("artifacts"), withIntermediateDirectories: true)
    try Data(endedLines.utf8).write(to: unrecorded.appendingPathComponent("events.jsonl"))
    var unrecordedStores = endedStores
    for (flag, name) in [("--store", "events.jsonl"), ("--trace-store", "origin-trace.jsonl"), ("--signal-store", "request-signals.jsonl"), ("--artifacts", "artifacts")] {
      unrecordedStores[unrecordedStores.firstIndex(of: flag)! + 1] = unrecorded.appendingPathComponent(name).path
    }
    let undeclared = StoredEvidenceBackend(executableURL: URL(fileURLWithPath: CommandLine.arguments[1]), arguments: unrecordedStores)
    defer { undeclared.stop() }
    let unproven = call(request("/api/session/completeness"), on: undeclared)
    precondition(unproven.status == 200 && unproven.json["verdict"] as? String == "unproven", "a folder without records is unproven: \(unproven)")

    let missing = StoredEvidenceBackend(executableURL: root.appendingPathComponent("missing"), arguments: stores)
    let refused = call(request("/api/requests"), on: missing)
    precondition(refused.status == 503 && refused.json["code"] as? String == "dependency_unavailable", "\(refused)")
    print("PASS stored-evidence reb:// reads of the request index, the event poll with the app's broker state, filtered events, headers, cookies, HAR exports and saves, stacks, source format, Facts, static cleanup, artifact map, Wasm inspection, cross-references, the Flow graph, the VM analysis, debugger state, the session summary and an ended session folder's completeness verdict (complete with its stop records and configuration, unproven without) come from the bundled backend, which stops and restarts on demand and never sends a cancelled forward")
  }
}
