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
  var signalStoreURL: URL { stores.signals }
  var artifactStoreURL: URL { stores.artifacts }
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

  func isCanonicalUInt64(_ value: String, nonzero: Bool = false) -> Bool {
    guard value.range(of: #"^(?:0|[1-9][0-9]*)$"#, options: .regularExpression) != nil,
      let parsed = UInt64(value)
    else { return false }
    return !nonzero || parsed != 0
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

  func sendError(_ message: String, status: Int, code: String? = nil, to task: WKURLSchemeTask) {
    var answer = ["error": message]
    answer["code"] = code
    let body = (try? JSONSerialization.data(withJSONObject: answer, options: []))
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
