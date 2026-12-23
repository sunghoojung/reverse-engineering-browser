import XCTest

extension OriginTraceRenderedUITests {
  // The packaged decoder runs one request at a time with no deadline. A queue
  // that lasts seconds, longer than the two a request once had, is answered
  // in full, and requests the page abandons leave the queue at once.
  @MainActor
  func test21bDecoderQueueHasNoDeadline() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not load")
    let result = try await ui.json(
      """
      (async () => {
        const bytes = new Uint8Array(768 * 1024);
        for (let offset = 0; offset < bytes.length; offset += 65536) crypto.getRandomValues(bytes.subarray(offset, offset + 65536));
        let binary = '';
        for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
        const input = btoa(binary);
        const send = (id, signal) => fetch('/api/decoder/actions', {method: 'POST', cache: 'no-store', signal,
          headers: {'Content-Type': 'application/json'},
          body: JSON.stringify({protocol_version: 1, action: 'transform', operation_id: id, operation: 'gzip-compress', input_base64: input})})
          .then(response => response.status, () => 'aborted');
        let started = performance.now();
        const queued = await Promise.all(Array.from({length: 160}, (_, index) => send(index + 1)));
        const queuedMs = Math.round(performance.now() - started);
        const controller = new AbortController();
        const abandoned = Array.from({length: 150}, (_, index) => send(index + 1, controller.signal));
        await new Promise(resolve => setTimeout(resolve, 300));
        controller.abort();
        const stopped = await Promise.all(abandoned);
        started = performance.now();
        const next = await send(1);
        const nextMs = Math.round(performance.now() - started);
        return {answered: queued.filter(status => status === 200).length, statuses: [...new Set(queued)].join(','), queuedMs,
          aborted: stopped.filter(status => status === 'aborted').length, next, nextMs};
      })()
      """)
    print("decoder queue in the packaged app: \(result)")
    XCTAssertEqual(result["answered"] as? Int, 160, "every queued request is answered: \(result)")
    XCTAssertGreaterThan(result["aborted"] as? Int ?? 0, 0, "the page abandoned queued requests: \(result)")
    XCTAssertEqual(result["next"] as? Int, 200, "the next request is answered: \(result)")
    // The abandoned queue would take seconds to drain if it still ran.
    XCTAssertLessThan(result["nextMs"] as? Int ?? .max, 1_500, "abandoned requests left the queue: \(result)")
    try await returnToHarness(ui, harnessURL)
  }

  // A decode has no CPU-time, size or step limit. A Base36 conversion of
  // two million digits runs for seconds while the notice counts them, and
  // Cancel stops it, frees the engine and roots no chain; then 3 MiB of other
  // input runs through Run transformation whole, and its 4 MiB result passes
  // the page's Base64 check in WebKit.
  @MainActor
  func test21cDecoderRunsUntilCancelledAndHoldsLargeInput() async throws {
    let ui = try Harness()
    try await ui.waitForInitialLoad()
    let harnessURL = try XCTUnwrap(ui.webView.url)
    ui.webView.load(URLRequest(url: try XCTUnwrap(URL(string: "reb://app/index.html?native=1"))))
    try await ui.waitUntil("location.protocol === 'reb:' && document.readyState === 'complete' && typeof state === 'object'",
      timeout: 30, "the bundled workspace did not load")
    try await ui.click("[data-screen=\"tools\"]")
    try await ui.waitUntil("!document.querySelector('#screen-tools').hidden && state.decoderEngine.available",
      timeout: 30, "the packaged decoder engine did not become ready")
    _ = try await ui.value(
      """
      (() => {
        toolsElements.inputEncoding.value = 'text';
        toolsElements.input.value = '7'.repeat(2000000);
        toolsElements.input.dispatchEvent(new Event('input'));
        toolsElements.operation.value = 'base36-encode';
        toolsElements.operation.dispatchEvent(new Event('change'));
        return true;
      })()
      """)
    try await ui.click("#decoder-append")
    try await ui.waitUntil("state.decoderPending && /… (?:[2-9]|[1-9]\\d+) s\\. Cancel stops the native decoder\\./.test(toolsElements.notice.textContent)",
      timeout: 30, "the decode did not keep running past two seconds")
    let running = try await ui.json(
      "({cancel: !toolsElements.cancel.disabled, run: toolsElements.append.disabled, badge: toolsElements.engineBadge.textContent, busy: (await fetch('/api/decoder', {cache: 'no-store'}).then(response => response.json())).busy})")
    XCTAssertEqual(running["cancel"] as? Bool, true, "Cancel is enabled while the decode runs: \(running)")
    XCTAssertEqual(running["run"] as? Bool, true, "Run waits for the running decode: \(running)")
    XCTAssertEqual(running["busy"] as? Bool, true, "the engine reports the running decode: \(running)")
    XCTAssertEqual(running["badge"] as? String, "Engine busy", "the header names the running decode: \(running)")
    try await ui.screenshot("decoder-running")
    try await ui.click("#decoder-cancel")
    try await ui.waitUntil("!state.decoderPending && /was cancelled\\. The chain is unchanged\\./.test(toolsElements.notice.textContent)",
      "Cancel did not end the decode")
    try await ui.waitUntil("fetch('/api/decoder', {cache: 'no-store'}).then(response => response.json()).then(engine => !engine.busy)",
      timeout: 2, "the cancelled decoder kept the engine busy")
    let steps = try await ui.value("state.decoderSteps.length") as? Int
    XCTAssertEqual(steps, 0, "a cancelled decode adds no step")
    _ = try await ui.value(
      """
      (() => {
        toolsElements.input.value = 'a'.repeat(3 * 1024 * 1024);
        toolsElements.input.dispatchEvent(new Event('input'));
        toolsElements.operation.value = 'base64-encode';
        toolsElements.operation.dispatchEvent(new Event('change'));
        return true;
      })()
      """)
    try await ui.click("#decoder-append")
    try await ui.waitUntil("!state.decoderPending && (state.decoderSteps.length === 1 || state.decoderStatus === 'error')", timeout: 60,
      "3 MiB of input did not finish")
    let result = try await ui.json(
      "({input: state.decoderSteps[0]?.input_bytes, output: state.decoderSteps[0]?.output_bytes, steps: toolsElements.pipelineBadge.textContent, retained: toolsElements.retainedBytes.textContent, notice: toolsElements.notice.textContent})")
    print("decoder in the packaged app: \(result)")
    XCTAssertEqual(result["input"] as? Int, 3 * 1024 * 1024, "\(result)")
    XCTAssertEqual(result["output"] as? Int, 4 * 1024 * 1024, "\(result)")
    XCTAssertEqual(result["steps"] as? String, "1 step", "\(result)")
    XCTAssertFalse((result["retained"] as? String ?? "/").contains("/"), "retained bytes name no cap: \(result)")
    try await ui.screenshot("decoder-large-input")
    // Return on Run, twice on one input: the same answer, one step and the focus
    // still on Run. Apply to is what makes the next run read the result.
    _ = try await ui.value(
      """
      (() => {
        toolsElements.input.value = 'aGVsbG8gd29ybGQ=';
        toolsElements.input.dispatchEvent(new Event('input'));
        toolsElements.operation.value = 'base64-decode';
        toolsElements.operation.dispatchEvent(new Event('change'));
        toolsElements.append.focus();
        return true;
      })()
      """)
    let again =
      "({steps: state.decoderSteps.length, output: toolsElements.output.textContent, ready: state.decoderStatus === 'ready', focus: document.activeElement?.id, offered: !toolsElements.sourceRow.hidden, effect: toolsElements.sourceEffect.textContent, next: state.decoderNextOperationId})"
    for run in 1...2 {
      let before = try await ui.json(again)["next"] as? Int ?? 0
      try await ui.key(36, "\r")
      try await ui.waitUntil("!state.decoderPending && state.decoderNextOperationId === \(before + 1)", "run \(run) did not finish")
      let same = try await ui.json(again)
      XCTAssertEqual(same["output"] as? String, "hello world", "run \(run): \(same)")
      XCTAssertEqual(same["steps"] as? Int, 1, "run \(run): \(same)")
      XCTAssertEqual(same["ready"] as? Bool, true, "run \(run): \(same)")
      XCTAssertEqual(same["focus"] as? String, "decoder-append", "run \(run): \(same)")
      XCTAssertEqual(same["offered"] as? Bool, true, "run \(run): \(same)")
      XCTAssertEqual(same["effect"] as? String, "Replaces step 1.", "run \(run): \(same)")
    }
    try await ui.screenshot("decoder-run-again")
    try await returnToHarness(ui, harnessURL)
  }
}
