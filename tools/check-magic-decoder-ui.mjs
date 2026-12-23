import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFile} from 'node:fs/promises';
import {runInNewContext} from 'node:vm';
import {readResearchUiApp} from './research-ui-app.mjs';

// Execute production capability and chain functions with authored inputs. DOM
// rendering is stubbed: this is not a rendered or macOS acceptance receipt.
export async function checkMagicDecoderUI(run) {
  const source = async name => readFile(new URL('../' + name, import.meta.url), 'utf8');
  const app = await readResearchUiApp();
  function section(start, end) {
    const first = app.indexOf(start), last = app.indexOf(end, first);
    assert(first >= 0 && last > first, `Production function section: ${start}`);
    return app.slice(first, last);
  }
  const rust = (await source('apps/origin-trace-backend/src/decoder.rs'))
    .match(/const OPERATIONS: \[&str; (\d+)\] = \[([\s\S]*?)\];/);
  assert(rust);
  const strings = text => [...text.matchAll(/"([^"]+)"/g)].map(match => match[1]);
  const operations = strings(rust[2]);
  assert.equal(operations.length, Number(rust[1]));
  assert.equal(new Set(operations).size, operations.length);
  const swift = (await source('apps/research-ui/macos/DecoderService.swift'))
    .match(/private static let operations = \[([\s\S]*?)\]/);
  assert(swift);
  assert.deepEqual(strings(swift[1]), operations, 'Swift and Rust capability order');
  const cpp = (await source('src/analysis/decoder.cpp'))
    .match(/DecoderOperation>, (\d+)> kOperations = \{\{([\s\S]*?)\}\};/);
  assert(cpp);
  assert.equal(Number(cpp[1]), operations.length);
  assert.deepEqual(strings(cpp[2]), operations, 'C++ and Rust capability order');
  const schema = JSON.parse(await source('protocol/openapi.json'));
  const transform = schema.components.schemas.DecoderAction.oneOf
    .find(action => action.properties.action.const === 'transform');
  assert.deepEqual(transform.properties.operation.enum, operations, 'OpenAPI operations');
  const html = await source('apps/research-ui/index.html');
  const menu = html.match(/<select id="decoder-operation"[^>]*>([\s\S]*?)<\/select>/);
  assert(menu);
  const menuOperations = [...menu[1].matchAll(/<option value="([^"]+)"/g)].map(match => match[1]);
  assert.deepEqual([...menuOperations].sort(), [...operations, 'html-encode', 'html-decode'].sort());
  const identityGroup = menu[1].match(/<optgroup label="Identify and hash">([\s\S]*?)<\/optgroup>/);
  assert(identityGroup);
  assert.deepEqual([...identityGroup[1].matchAll(/value="([^"]+)"/g)].map(match => match[1]),
    ['magic-inspect', 'sha256', 'sha384', 'sha512']);

  const state = {decoderPending: false, jwtPending: false, decoderSteps: [], decoderSelectedStepId: null, decoderSourceStepId: null, decoderNoticeRevision: 0,
    decoderInputSnapshot: null, decoderNextOperationId: 1, decoderEngine: {available: true}, toolsTab: 'decoder', decoderView: 'text',
    decoderEngineNotice: ['error', 'Decoder service unavailable: connection reset']};
  // Fields the page listens to keep their listeners, so an edit here runs the
  // production handler; every other control only takes what renders write.
  const control = value => ({value, dataset: {}, textContent: '', listeners: {}, replaceChildren() {},
    addEventListener(type, listener) { this.listeners[type] = listener; }});
  const toolsElements = new Proxy({input: control('deadbeef'), inputEncoding: control('text'), operation: control('magic-inspect'), viewButtons: []},
    {get: (target, name) => target[name] ??= control('')});
  const node = () => ({style: {}, append() {}, setAttribute() {}, addEventListener() {}});
  const calls = [];
  // Set to hold the next request until the page aborts it.
  let holdNext = false;
  const ui = runInNewContext(
    section('      const decoderNativeOperations =', '      function isJwtInspection') +
    section('      function decoderBytesToBase64', '      async function refreshDecoderEngine') +
    section('      function startToolsOperation(', '      function renderJwt()') +
    section('      let decoderInputRenderFrame = 0;', '    function bindToolsControls()') +
    section("      toolsElements.input.addEventListener('input'", "      toolsElements.useField.addEventListener('click'") +
    section('      function resetDecoderChain(', '      function useSelectedFieldInDecoder()') +
    ';({resetDecoderChain, isDecoderEngine, appendDecoderTransform, decoderBase64ToBytes, renderDecoder})', {
      state, toolsElements, TextEncoder, TextDecoder, atob, btoa, setInterval, clearInterval, AbortController,
      document: {createElement: node}, textElement: (tag, name, text) => ({...node(), textContent: text}), requestAnimationFrame: callback => { callback(); return 0; },
      isPlainObject: value => value !== null && typeof value === 'object' && !Array.isArray(value),
      isSafeIntegerInRange: (value, minimum, maximum) => Number.isSafeInteger(value) && value >= minimum && value <= maximum,
      renderTools() {}, formatByteSize: value => `${value} bytes`, investigationDecoderOrigin: null,
      fetch: async (url, options) => {
        assert.equal(url, '/api/decoder/actions'); assert.equal(options.method, 'POST');
        const request = JSON.parse(options.body), input = Buffer.from(request.input_base64, 'base64');
        calls.push(request);
        if (holdNext) {
          holdNext = false;
          await new Promise((_, reject) => options.signal.addEventListener('abort',
            () => reject(new DOMException('The operation was aborted.', 'AbortError'))));
        }
        const result = run(request.operation, input);
        if (result.status !== 0) return {ok: false, json: async () => ({error: 'Authored malformed input rejected'})};
        const bytes = Buffer.from(result.stdout);
        return {ok: true, json: async () => ({protocol_version: 1, ok: true,
          operation_id: request.operation_id, operation: request.operation,
          input_bytes: input.length, output_bytes: bytes.length, output_base64: bytes.toString('base64'),
          utf8_text: bytes.toString('utf8'), hex_preview: bytes.subarray(0, 256).toString('hex'),
          preview_truncated: bytes.length > 256, duration_us: 1})};
      },
    });
  const engine = {protocol_version: 2, available: true, busy: false, operations,
    jwt_algorithms: ['HS256', 'HS384', 'HS512', 'none']};
  assert(ui.isDecoderEngine(engine));
  for (const changed of [operations.slice(0, -1), [...operations, 'invented'],
    [...operations.slice(0, -1), operations[0]]]) {
    assert.equal(ui.isDecoderEngine({...engine, operations: changed}), false);
  }
  assert.equal(ui.isDecoderEngine({...engine, protocol_version: 1}), false);
  assert.equal(ui.isDecoderEngine({...engine, limits: {}}), false, 'version 2 has no limits');
  // Canonical Base64 only, at any length: the shape check is one character
  // class, which JavaScriptCore matches past the few MB a repeated group stops at.
  for (const bad of ['YQ', 'Y===', 'YQ=A', '=YQ=', 'YQ==YQ==', 'YR==', 'YWE=\n', 'YW E'])
    assert.throws(() => ui.decoderBase64ToBytes(bad), {name: 'TypeError'}, bad);
  for (const good of ['', 'YQ==', 'YWE=', 'YWFh'])
    assert.equal(Buffer.from(ui.decoderBase64ToBytes(good)).toString('base64'), good);
  {const large = Buffer.alloc(6 * 1048576, 0xa5).toString('base64');
    assert.equal(ui.decoderBase64ToBytes(large).byteLength, 6 * 1048576);}
  assert.equal(calls.length, 0, 'Selecting Magic never automatically runs a transform');
  await ui.appendDecoderTransform();
  assert.equal(calls.length, 1); assert.equal(state.decoderSteps.length, 1);
  const snapshot = {...state.decoderInputSnapshot}, magicStep = state.decoderSteps[0];
  assert.equal(snapshot.base64, Buffer.from('deadbeef').toString('base64'));
  const report = JSON.parse(magicStep.utf8_text);
  assert.equal(report.automatic_transforms, 0); assert.equal(report.meaning_verified, false);
  assert.equal(toolsElements.input.value, 'deadbeef');
  // Failure after a report retains the source, successful step and selection.
  const applyTo = step => {
    toolsElements.source.value = step ? String(step.id) : ''; toolsElements.source.listeners.change();
  };
  applyTo(magicStep); toolsElements.operation.value = 'base64-decode';
  await ui.appendDecoderTransform();
  assert.equal(state.decoderStatus, 'error'); assert.equal(state.decoderSteps.length, 1);
  assert.equal(state.decoderSteps[0], magicStep); assert.equal(state.decoderSelectedStepId, magicStep.id);
  assert.deepEqual({...state.decoderInputSnapshot}, snapshot);
  // An explicit SHA step on the selected report hashes the report, not a guess.
  toolsElements.operation.value = 'sha256';
  await ui.appendDecoderTransform();
  assert.equal(state.decoderSteps.length, 2);
  assert.equal(state.decoderSteps[1].utf8_text,
    createHash('sha256').update(Buffer.from(magicStep.output_base64, 'base64')).digest('hex'));
  assert.equal(state.decoderSteps[0], magicStep);
  // The choice stays where it was put: again reads the same report again.
  await ui.appendDecoderTransform();
  assert.equal(state.decoderSteps.length, 2); assert.equal(calls.at(-1).input_base64, magicStep.output_base64);
  // Looking at another step's output does not change what the next run reads.
  // Choosing the input branches from the original exact bytes.
  applyTo(null); toolsElements.operation.value = 'sha512';
  await ui.appendDecoderTransform();
  assert.equal(state.decoderSteps.length, 1);
  assert.equal(state.decoderSteps[0].utf8_text, createHash('sha512').update('deadbeef').digest('hex'));
  assert.deepEqual({...state.decoderInputSnapshot}, snapshot);
  const sha512Step = state.decoderSteps[0];
  // Other input runs at once as a new chain. Until it has run, the badge
  // counts the input in the form and the result says which input it is from.
  const edit = (field, value) => { field.value = value; (field.listeners.input ?? field.listeners.change)(); };
  edit(toolsElements.input, 'abc'); ui.renderDecoder();
  assert.match(state.decoderMessage, /^Input changed\. The next run starts a new chain/);
  assert.equal(toolsElements.inputBadge.textContent, '3 bytes');
  assert.equal(toolsElements.outputMeta.textContent, 'Step 1: sha512, from the earlier input.');
  assert.equal(toolsElements.append.disabled, false);
  // A new chain that fails keeps the earlier one, and typing the earlier
  // input back continues it.
  edit(toolsElements.operation, 'gzip-decompress');
  await ui.appendDecoderTransform();
  assert.equal(state.decoderStatus, 'error'); assert.equal(state.decoderSteps[0], sha512Step);
  assert.deepEqual({...state.decoderInputSnapshot}, snapshot);
  edit(toolsElements.operation, 'sha256');
  assert.equal(state.decoderStatus, 'ready', 'An error does not outlive the operation it was about');
  await ui.appendDecoderTransform(); ui.renderDecoder();
  assert.equal(state.decoderSteps.length, 1);
  assert.equal(state.decoderSteps[0].utf8_text, createHash('sha256').update('abc').digest('hex'));
  assert.equal(state.decoderInputSnapshot.base64, Buffer.from('abc').toString('base64'));
  assert.equal(toolsElements.outputMeta.textContent, 'Step 1: sha256');
  // Input that cannot be read says why beside the earlier result.
  edit(toolsElements.inputEncoding, 'hex'); ui.renderDecoder();
  assert.equal(toolsElements.append.disabled, true);
  assert.match(toolsElements.outputMeta.textContent, /from the earlier input\. The new input cannot run: Hex input must contain complete byte pairs\.$/);
  // An error about earlier input goes with that input, and an engine that is
  // unavailable is what the notice falls back to.
  edit(toolsElements.input, '1f8b'); edit(toolsElements.operation, 'gzip-decompress');
  await ui.appendDecoderTransform();
  assert.equal(state.decoderMessage, 'Authored malformed input rejected');
  edit(toolsElements.input, 'abc');
  assert.doesNotMatch(state.decoderMessage, /malformed/);
  state.decoderStatus = 'error'; state.decoderEngine.available = false; state.decoderInputSnapshot = null; state.decoderSteps = [];
  edit(toolsElements.input, 'abcd');
  assert.deepEqual([state.decoderStatus, state.decoderMessage], state.decoderEngineNotice);
  state.decoderEngine.available = true; state.decoderSelectedStepId = null;
  state.toolsTab = 'jwt'; state.decoderStatus = 'error'; state.decoderMessage = 'Authored token rejected';
  edit(toolsElements.jwtToken, 'a.b.c');
  assert.deepEqual([state.decoderStatus, state.decoderMessage.slice(0, 11)], ['ready', 'Paste a JWT']);
  state.toolsTab = 'decoder';
  edit(toolsElements.inputEncoding, 'text'); edit(toolsElements.input, 'deadbeef'); edit(toolsElements.operation, 'sha512');
  await ui.appendDecoderTransform();
  const completed = state.decoderSteps[0], requestCount = calls.length;
  assert.equal(completed.utf8_text, sha512Step.utf8_text);
  state.decoderEngine.available = false;
  await ui.appendDecoderTransform();
  assert.equal(calls.length, requestCount); assert.equal(state.decoderSteps[0], completed);
  assert.match(state.decoderMessage, /unavailable/);
  state.decoderEngine.available = true;
  // Cancel aborts the running request and keeps the chain as it was.
  holdNext = true; toolsElements.operation.value = 'sha256';
  const cancelled = ui.appendDecoderTransform();
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(state.decoderPending, true); assert.match(state.decoderMessage, /running locally… 0 s\. Cancel/);
  state.decoderController.abort();
  await cancelled;
  assert.equal(state.decoderPending, false); assert.equal(state.decoderController, null);
  assert.match(state.decoderMessage, /was cancelled\. The chain is unchanged/);
  assert.equal(state.decoderSteps.length, 1); assert.equal(state.decoderSteps[0], completed);
  // A cancelled first step roots no chain.
  state.decoderInputSnapshot = null; state.decoderSteps = []; state.decoderSelectedStepId = null;
  holdNext = true; toolsElements.input.value = 'first input';
  const first = ui.appendDecoderTransform();
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(state.decoderInputSnapshot, null, 'Only a finished step roots a chain');
  state.decoderController.abort();
  await first;
  assert.equal(state.decoderInputSnapshot, null); assert.equal(state.decoderSteps.length, 0);
  // Running the same transformation twice on one input decodes that input
  // twice, never its own result. Going on from a result is a visible choice,
  // which says what the next run does to the steps.
  ui.resetDecoderChain(); toolsElements.input.value = 'aGVsbG8='; toolsElements.operation.value = 'base64-decode';
  const options = []; toolsElements.source.replaceChildren = (...rows) => options.splice(0, options.length, ...rows);
  ui.renderDecoder();
  assert.equal(toolsElements.sourceRow.hidden, true, 'Without a result there is nothing to choose');
  for (let again = 0; again < 2; again++) {
    await ui.appendDecoderTransform(); ui.renderDecoder();
    assert.equal(state.decoderStatus, 'ready', state.decoderMessage);
    assert.deepEqual(Array.from(state.decoderSteps, step => step.utf8_text), ['hello']);
    assert.equal(toolsElements.sourceRow.hidden, false);
    assert.deepEqual(options.map(option => option.textContent), ['The input', 'Step 1: base64 decode']);
    assert.equal(toolsElements.sourceEffect.textContent, 'Replaces step 1.');
  }
  applyTo(state.decoderSteps[0]); ui.renderDecoder();
  assert.equal(toolsElements.sourceEffect.textContent, 'Adds step 2.');
  toolsElements.operation.value = 'base64-encode';
  await ui.appendDecoderTransform(); await ui.appendDecoderTransform(); ui.renderDecoder();
  assert.deepEqual(Array.from(state.decoderSteps, step => step.utf8_text), ['hello', 'aGVsbG8=']);
  assert.equal(toolsElements.sourceEffect.textContent, 'Replaces step 2.');
  applyTo(null); ui.renderDecoder();
  assert.equal(toolsElements.sourceEffect.textContent, 'Replaces steps 1 to 2.');
  // A result of an earlier input is no longer offered, and is not read.
  applyTo(state.decoderSteps[0]); edit(toolsElements.input, 'd29ybGQ='); toolsElements.operation.value = 'base64-decode'; ui.renderDecoder();
  assert.equal(toolsElements.sourceRow.hidden, true); assert.equal(toolsElements.source.value, '');
  await ui.appendDecoderTransform();
  assert.deepEqual(Array.from(state.decoderSteps, step => step.utf8_text), ['world']);
  ui.resetDecoderChain();
  // More than 1 MiB of input and more than 16 steps, both once refused.
  toolsElements.input.value = 'a'.repeat(2 * 1048576 + 1);
  for (let step = 0; step < 20; step++) {
    toolsElements.operation.value = step % 2 ? 'base64-decode' : 'base64-encode'; applyTo(state.decoderSteps.at(-1));
    await ui.appendDecoderTransform();
  }
  assert.equal(state.decoderSteps.length, 20, state.decoderMessage);
  assert.equal(state.decoderInputSnapshot.bytes, 2 * 1048576 + 1);
  assert.equal(Buffer.from(state.decoderSteps.at(-1).output_base64, 'base64').toString(), 'a'.repeat(2 * 1048576 + 1));
  console.log('PASS exact C++/Rust/Swift/UI/OpenAPI operation parity and production chain: explicit-only Magic, preserved root/history, failed-step retention, report-byte hashing, explicit branching, running again on the same input, a visible choice to go on from a result, new chains from changed input, errors that end with their input, unavailable refusal, Cancel keeping the chain or rooting none, a 2 MiB input and 20 steps (not rendered QA)');

  // Engine availability is separate from the notice: a probe never replaces
  // an operation's outcome, never reports ready while one runs, and a failed
  // re-check keeps a working engine.
  const probes = [];
  const probeState = {decoderEngineStatus: 'unknown', decoderStatus: 'loading', decoderMessage: '', decoderNoticeRevision: 0,
    decoderRefreshing: false, decoderPending: false, jwtPending: false, decoderEngine: {available: false}};
  const probe = runInNewContext(
    section('      const decoderNativeOperations =', '      function isJwtInspection') +
    section('      function setToolsNotice(', '      function decoderHtmlTransform') +
    ';({refreshDecoderEngine, setToolsNotice})', {
      state: probeState, location: {protocol: 'http:'}, renderTools() {},
      emptyDecoderEngine: () => ({available: false}),
      isPlainObject: value => value !== null && typeof value === 'object' && !Array.isArray(value),
      isSafeIntegerInRange: (value, minimum, maximum) => Number.isSafeInteger(value) && value >= minimum && value <= maximum,
      fetch: () => new Promise((resolve, reject) => probes.push({resolve, reject}))
    });
  const answerProbe = value => probes.shift().resolve({ok: true, json: async () => value});
  let pendingProbe = probe.refreshDecoderEngine();
  assert.equal(probeState.decoderStatus, 'loading');
  // A transform starts while the first probe is still out.
  probeState.decoderPending = true; probe.setToolsNotice('running', 'base64 decode is running locally…');
  answerProbe(engine); await pendingProbe;
  assert.equal(probeState.decoderEngineStatus, 'ready');
  assert.equal(probeState.decoderStatus, 'running', 'A probe does not report ready during a transform');
  probeState.decoderPending = false; probe.setToolsNotice('error', 'Authored malformed input rejected');
  await probe.refreshDecoderEngine();
  assert.equal(probes.length, 0, 'A transform error does not trigger a re-probe of a working engine');
  assert.equal(probeState.decoderMessage, 'Authored malformed input rejected');
  pendingProbe = probe.refreshDecoderEngine(true);
  probes.shift().reject(new Error('connection reset'));
  await pendingProbe;
  assert.equal(probeState.decoderEngine.available, true, 'A failed re-check keeps a working engine');
  assert.equal(probeState.decoderEngineStatus, 'ready');
  assert.equal(probeState.decoderMessage, 'Authored malformed input rejected');
  // An unavailable engine is probed again and its recovery is reported.
  probeState.decoderEngineStatus = 'unavailable'; probeState.decoderEngine = {available: false};
  probe.setToolsNotice('error', 'Decoder service unavailable: connection reset');
  pendingProbe = probe.refreshDecoderEngine();
  answerProbe(engine); await pendingProbe;
  assert.deepEqual([probeState.decoderEngineStatus, probeState.decoderStatus], ['ready', 'ready']);
  console.log('PASS decoder engine probe: availability separate from the notice; no re-probe of a working engine, no ready notice over a running or newer operation, failed re-check keeps the engine');
}
