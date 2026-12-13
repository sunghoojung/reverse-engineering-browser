// Builds one bounded, synthetic evidence session for rendered UI acceptance.
// Inputs are the deterministic `make e2e` demo stores plus the native Wasm
// evidence stores exported by `make native-wasm-golden-check` from the real C++
// encoders. Nothing here is captured from a website.
//
// The rows and artifacts come from the builders in evidence-fixture/, one
// module per kind of evidence. buildEvidence assembles them in store order,
// and this module re-exports the names the rendered tests check.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {cp, mkdir, readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {BODY_CASE_PROCESS, FIXTURE_TAB_ID, HOSTILE_BYTECODE_MARKUP, HOSTILE_SOURCE_MARKER, HOSTILE_SOURCE_URL, INVOCATION_ARTIFACT_ID,
  INVOCATION_SOURCE, MINIFIED_ARTIFACT_ID, MINIFIED_SOURCE_MAP, NAMED_GAP_REASONS,
  SOURCE_LINE_COUNT} from './evidence-fixture/constants.mjs';
import {artifact, goldenEvidence, hex, jsonLines, sha256} from './evidence-fixture/store.mjs';
import {NAMED_WASM_ARTIFACT_ID, RUN_OFFLINE_ARTIFACT_ID, dispatchLoopWasm, dispatcherWasm, ladderWasm, loopNestWasm, mapFixtureModule,
  namedFunctionsWasm, offlineRunnerWasm, readableWasm} from './evidence-fixture/wasm-modules.mjs';
import {rendererAnsweredRequests, serviceWorkerRegistrantRequest, syntheticRequests,
  timeAdjacentRequest} from './evidence-fixture/request-rows.mjs';
import {bodyCaseRequests, requestBodyRequests} from './evidence-fixture/request-bodies.mjs';
export {HOSTILE_URL, HOSTILE_URL_MARKER, HOSTILE_SOURCE_URL, HOSTILE_SOURCE_MARKER, HOSTILE_BYTECODE_MARKUP, SYNTHETIC_REQUEST_COUNT,
  NAMED_GAP_REASONS, SOURCE_LINE_COUNT, REQUEST_BODY_HOST, REQUEST_BODY_TARGET, REQUEST_BODY_MARKER, METADATA_BODY_HOST, RESPONSE_BODY_HOST,
  BUDGET_HOST, BUDGET_TARGET, DISK_RESERVE_HOST, MEMORY_CACHE_HOST, MEMORY_CACHE_TARGET, SERVICE_WORKER_FAILED_HOST,
  SERVICE_WORKER_LOST_HOST, REGISTRANT_HOST, BODY_CASE_PROCESS, REUSED_HOST, REUSED_MARKER, REUSED_TARGET, WORKER_ANSWER_HOST, PARTIAL_HOST,
  HEX_BODY_HOST, HEX_BODY_BYTES, RESPONSE_BODY_MARKER, HEADER_VALUE_MARKER, CACHED_HEADERS_HOST, COOKIE_VALUE_MARKER,
  INVOCATION_ARTIFACT_ID, INVOCATION_SOURCE, MINIFIED_ARTIFACT_ID} from './evidence-fixture/constants.mjs';
export {RUN_OFFLINE_ARTIFACT_ID, NAMED_WASM_ARTIFACT_ID} from './evidence-fixture/wasm-modules.mjs';
export {TIME_ADJACENT_HOST, syntheticTransferSize} from './evidence-fixture/request-rows.mjs';

// A request a dedicated worker started (protocol/native-network-v3.md): its
// version 3 stack names the worker's isolate, and its task chain is a
// Promise.then registration in the worker, a MessagePort post from the page's
// renderer (another process) and an event scheduled with no script. Script 7
// is a different script in each isolate, so a wrong scope would mis-resolve.
export const WORKER_STACK_HOST = 'w.stack.test';
export const WORKER_STACK_PROCESSES = [5151, 5152];
const WORKER_KEY = 0x77n;
async function workerStackRequest(template, firstTime, artifactsRoot) {
  const [workerProcess, pageProcess] = WORKER_STACK_PROCESSES;
  const workerSource = "function work() {\n  fetch('/w');\n}\nfunction start() {\n  ready.then(work);\n}\n";
  const pageSource = 'function post() {\n  port.postMessage(1);\n}\n';
  const at = (text, needle) => text.indexOf(needle);
  const frame = (script, position, start) => {
    const bytes = Buffer.alloc(16);
    bytes[0] = 1;
    bytes.writeUInt32LE(script, 4);
    bytes.writeUInt32LE(position, 8);
    bytes.writeUInt32LE(start, 12);
    return bytes;
  };
  const scope = (thread, key) => {
    const bytes = Buffer.alloc(16);
    bytes[0] = thread;
    bytes.writeBigUInt64LE(key, 8);
    return bytes;
  };
  const stack = (process, thread, key, frames, segments) => {
    const header = Buffer.alloc(48);
    header.writeUInt32LE(0x4b534252, 0);
    header.writeUInt16LE(3, 4);
    header.writeUInt16LE(48, 6);
    header.writeUInt16LE(16, 8);
    header.writeUInt32LE(frames.length, 12);
    header.writeUInt32LE(frames.length, 16);
    header.writeUInt16LE(segments.length, 26);
    header.writeUInt16LE(segments.length, 28);
    header.writeUInt32LE(process, 32);
    header[36] = thread;
    header.writeBigUInt64LE(key, 40);
    return Buffer.concat([header, ...frames, ...segments]);
  };
  const segment = (kind, state, registration, recorded, digest) => {
    const bytes = Buffer.alloc(48);
    bytes[0] = kind;
    bytes[1] = state;
    bytes[3] = registration;
    bytes.writeUInt32LE(recorded, 4);
    if (digest) Buffer.from(digest, 'hex').copy(bytes, 16);
    return bytes;
  };
  const work = frame(7, at(workerSource, 'fetch'), at(workerSource, '() {'));
  const then = frame(7, at(workerSource, 'ready.then'), at(workerSource, '() {\n  ready'));
  const post = frame(7, at(pageSource, 'port'), at(pageSource, '() {'));
  const registered = stack(workerProcess, 2, WORKER_KEY, [then], []);
  const posted = stack(pageProcess, 1, 0n, [post], []);
  const requestStack = stack(workerProcess, 2, WORKER_KEY, [work], [
    segment(9, 1, 1, 1, sha256(registered)), segment(10, 1, 0, 1, sha256(posted)), segment(8, 7, 0, 0, null)]);
  const events = [];
  const sequences = new Map(WORKER_STACK_PROCESSES.map(process => [process, 1]));
  let time = BigInt(firstTime);
  const row = (process, type, payload, fields = {}) => {
    time += 1000n;
    const sequence = sequences.get(process);
    sequences.set(process, sequence + 1);
    const event = {...template, process_id: process, thread_id: process + 1, sequence_number: String(sequence),
      monotonic_time_ns: String(time), type, navigation_id: '0', artifact_id: '0', parent_event_id: '0',
      request_id: '0', status_code: 0, error_code: 0, encoded_data_length: '0', decoded_body_length: '0',
      resource_type: 0, flags: 0, payload_truncated: false, initiator_process_id: 0, initiator_request_id: 0,
      payload_size: payload.length, payload: payload.toString('hex'), ...fields};
    events.push(event);
    return event;
  };
  const workerFrame = String(WORKER_KEY);
  // The record shapes the renderer sink writes: request stack version 3,
  // async_task_stack and script_identity version 2.
  const taskRecord = (process, thread, key, kind, registration, digest, innermost) => {
    const payload = Buffer.alloc(128);
    payload.writeUInt16LE(2, 0);
    payload.writeUInt16LE(128, 2);
    payload[4] = kind;
    payload[6] = registration;
    payload.writeUInt32LE(1, 8);
    payload.writeUInt32LE(1, 16);
    Buffer.from(digest, 'hex').copy(payload, 32);
    innermost.copy(payload, 64);
    scope(thread, key).copy(payload, 80);
    return row(process, 'async_task_stack', payload, {frame_id: thread === 1 ? template.frame_id : workerFrame});
  };
  const identity = (process, thread, key, parent, source) => {
    const payload = Buffer.alloc(128);
    payload.writeUInt16LE(2, 0);
    payload.writeUInt16LE(128, 2);
    payload[4] = 1;
    payload[5] = 0x02;
    payload.writeUInt32LE(7, 8);
    payload.writeBigUInt64LE(99n, 24);
    payload.writeBigUInt64LE(BigInt(Buffer.byteLength(source)), 32);
    Buffer.from(sha256(Buffer.from(source)), 'hex').copy(payload, 40);
    scope(thread, key).copy(payload, 72);
    return row(process, 'script_identity', payload,
      {parent_event_id: parent.sequence_number, frame_id: thread === 1 ? template.frame_id : workerFrame});
  };
  const postedRecord = taskRecord(pageProcess, 1, 0n, 10, 0, sha256(posted), post);
  const pageIdentity = identity(pageProcess, 1, 0n, postedRecord, pageSource);
  const registeredRecord = taskRecord(workerProcess, 2, WORKER_KEY, 9, 1, sha256(registered), then);
  const initiated = row(workerProcess, 'request_initiated', Buffer.from(`GET ${WORKER_STACK_HOST}`),
    {request_id: '3100', frame_id: workerFrame});
  const recordPayload = Buffer.alloc(128);
  recordPayload.writeUInt16LE(3, 0);
  recordPayload.writeUInt16LE(128, 2);
  recordPayload[4] = 1;
  recordPayload[5] = 0x01;
  recordPayload.writeUInt16LE(3, 6);
  recordPayload.writeUInt32LE(1, 8);
  recordPayload.writeUInt32LE(1, 12);
  recordPayload.writeUInt16LE(3, 22);
  recordPayload.writeUInt32LE(1, 28);
  Buffer.from(sha256(requestStack), 'hex').copy(recordPayload, 32);
  work.copy(recordPayload, 64);
  scope(2, WORKER_KEY).copy(recordPayload, 80);
  const record = row(workerProcess, 'request_initiator_stack', recordPayload,
    {request_id: '3100', frame_id: workerFrame, parent_event_id: initiated.sequence_number});
  const workerIdentity = identity(workerProcess, 2, WORKER_KEY, registeredRecord, workerSource);
  const retain = (id, creator, bytes, fields) => artifact(artifactsRoot, {artifact_id: id, session_id: template.session_id,
    navigation_id: '0', frame_id: creator.frame_id, creator_event_id: creator.sequence_number, execution_context_id: '99',
    ...fields}, bytes);
  const stackFields = digest => ({capture_origin: 'request_stack', kind: 'stack', mime_type: 'application/x-reb-stack',
    url: `reb-stack:sha256-${digest}`});
  const artifacts = [
    await retain('350', record, requestStack, stackFields(sha256(requestStack))),
    await retain('351', postedRecord, posted, stackFields(sha256(posted))),
    await retain('352', registeredRecord, registered, stackFields(sha256(registered))),
    await retain('353', pageIdentity, Buffer.from(pageSource), {capture_origin: 'stack_script', kind: 'javascript',
      mime_type: 'text/javascript', url: 'https://page.stack.test/page.js'}),
    await retain('354', workerIdentity, Buffer.from(workerSource), {capture_origin: 'stack_script', kind: 'javascript',
      mime_type: 'text/javascript', url: 'https://page.stack.test/worker.js'})];
  return {events, artifacts};
}

// Debugger observation records (protocol/native-debugger-observation-v1.md)
// from one renderer of its own: frame 200 holds the retained sources, so its
// thread scope narrows the Sources tree, and the listener, timer and throw
// sites name a retained compiled script. Workers come from request records
// with loader kinds 17 to 19. No budget gap is written: a runtime gap would
// mark Fingerprinting coverage partial, which test14 rules out for this store.
// Runtime records also count as Fingerprinting activity, so the default stays
// well under its 500-event window. REB_RENDERED_UI_DEBUGGER_RECORDS raises it.
export const DEBUGGER_PROCESS = 4747;
export const DEBUGGER_FRAME = '200';
// At most 27 printable bytes, the event type bound; it would load an image if parsed as HTML.
export const DEBUGGER_HOSTILE_EVENT = '<img/src=x/onerror=f()>';
export const DEBUGGER_SOURCE = "// Debugger fixture: the handlers observation records name.\n" +
  "document.querySelector('#go').addEventListener('click', function onTap(event) {\n" +
  "  event.preventDefault();\n" +
  "  setTimeout(function later() { fetch('/api/x'); }, 100);\n" +
  "});\n";
export const DEBUGGER_ARTIFACT_ID = '360';
export async function debuggerObservations(template, artifactsRoot, {records = Number(process.env.REB_RENDERED_UI_DEBUGGER_RECORDS ?? 120),
  frames = ['200', '7101', '7102', '7103', '7104', '7105'], workers = 3} = {}) {
  assert(Number.isSafeInteger(records) && records >= 8 && records <= 20000, 'REB_RENDERED_UI_DEBUGGER_RECORDS must be 8 to 20000');
  const source = Buffer.from(DEBUGGER_SOURCE, 'utf8');
  const tap = DEBUGGER_SOURCE.indexOf('(event) {'), later = DEBUGGER_SOURCE.indexOf('() { fetch'), fetchAt = DEBUGGER_SOURCE.indexOf("fetch('/api/x')");
  const frameBytes = (position, start) => {
    const bytes = Buffer.alloc(16);
    bytes[0] = 1;
    bytes.writeUInt32LE(7, 4);
    bytes.writeUInt32LE(position, 8);
    bytes.writeUInt32LE(start, 12);
    return bytes;
  };
  const observation = tail => {
    const payload = Buffer.alloc(128);
    payload.set([1, 0, 128, 0, 2, 0x08]);
    Buffer.from(tail).copy(payload, 80);
    return payload.toString('hex');
  };
  const name = (length, text) => [length, ...Buffer.from(text, 'latin1')];
  const tails = {
    listener_dispatch: index => [index % 2, 1, 1, 0, ...frameBytes(tap, tap), ...name(index % 7 ? 5 : DEBUGGER_HOSTILE_EVENT.length, index % 7 ? 'click' : DEBUGGER_HOSTILE_EVENT)],
    timer_observation: index => {
      const tail = Buffer.alloc(48);
      tail[0] = 1 + (index % 2); tail[1] = 1;
      tail.writeUInt32LE(100 + index, 4);
      tail.writeUInt32LE(index % 2 ? 0 : 100, 8);
      frameBytes(later, later).copy(tail, 12);
      return [...tail];
    },
    csp_violation: () => [19, 1, ...name(16, 'cdn.blocked.test')],
    exception_observation: index => [1 + (index % 3), 0, 0, 0, ...(index % 3 === 2 ? Buffer.alloc(16) : frameBytes(fetchAt, later))],
    dom_mutation: () => [1, 0, 1, 0, ...name(5, 'class')]
  };
  const kinds = Object.keys(tails);
  const events = [];
  let sequence = 0, time = BigInt(template.monotonic_time_ns);
  const row = (fields, type, payload) => {
    sequence += 1; time += 1000n;
    const event = {...template, process_id: DEBUGGER_PROCESS, thread_id: DEBUGGER_PROCESS, sequence_number: String(sequence),
      monotonic_time_ns: String(time), navigation_id: '0', artifact_id: '0', parent_event_id: '0', request_id: '0', category: 'runtime',
      initiator_process_id: 0, initiator_request_id: 0, status_code: 0, error_code: 0, resource_type: 0, flags: 0,
      encoded_data_length: '0', decoded_body_length: '0', payload_truncated: false, payload_size: payload.length / 2, payload, type, ...fields};
    events.push(event);
    return event;
  };
  const identity = Buffer.alloc(128);
  identity.set([1, 0, 128, 0, 1, 0x02]);
  identity.writeUInt32LE(7, 8);
  identity.writeBigUInt64LE(99n, 24);
  identity.writeBigUInt64LE(BigInt(source.length), 32);
  createHash('sha256').update(source).digest().copy(identity, 40);
  const scriptIdentity = row({category: 'network', frame_id: DEBUGGER_FRAME}, 'script_identity', identity.toString('hex'));
  // A watched request and its match; the match names the request record as parent.
  const watched = row({category: 'network', frame_id: DEBUGGER_FRAME, request_id: '5100', loader_kind: 16}, 'request_initiated', hex('GET watch.debugger.test'));
  row({category: 'network', frame_id: DEBUGGER_FRAME, request_id: '5100', parent_event_id: watched.sequence_number}, 'request_watch_match', observation([0, 1]));
  for (let index = 0; index < workers; index += 1) {
    for (let request = 0; request <= index; request += 1) {
      row({category: 'network', frame_id: String(9001 + index), request_id: String(6000 + index * 40 + request), loader_kind: 17 + (index % 3)},
        'request_initiated', hex(`GET worker-${index}.debugger.test`));
    }
  }
  // Observations a page's handlers make milliseconds apart, so the sidebar's
  // times differ; this renderer's records end its session.
  for (let index = 0; index < records; index += 1) {
    const kind = kinds[index % kinds.length];
    time += 15000000n;
    row({frame_id: frames[index % frames.length]}, kind, observation(tails[kind](index)));
  }
  // Two records the core refuses.
  row({frame_id: DEBUGGER_FRAME}, 'listener_dispatch', observation([0, 1, 1, 0]));
  row({frame_id: DEBUGGER_FRAME}, 'dom_mutation', observation([2, 0, 1, 0, 1, 120]));
  const script = await artifact(artifactsRoot, {artifact_id: DEBUGGER_ARTIFACT_ID, session_id: template.session_id, navigation_id: '100',
    frame_id: DEBUGGER_FRAME, creator_event_id: scriptIdentity.sequence_number, capture_origin: 'compiled_script', kind: 'javascript',
    mime_type: 'text/javascript', url: 'https://app.debugger.test/handlers.js'}, source);
  return {events, artifacts: [script]};
}

// Like the browser, each gap takes its renderer's own sequence slot, so the
// stream has no hole, and a time after its session's last record: each
// session has its own clock, and the golden stores' sessions reach 2^64 - 1.
// The payload is the reason text, as the producers write it.
function namedBudgetGaps(template, events) {
  const processId = 4242;
  const session = events.filter(event => event.session_id === template.session_id);
  assert(!session.some(event => event.process_id === processId), 'budget gap stream must be its own');
  const time = session.reduce((latest, event) => BigInt(event.monotonic_time_ns) > latest ? BigInt(event.monotonic_time_ns) : latest, 0n);
  return NAMED_GAP_REASONS.map((reason, index) => ({...template, process_id: processId, thread_id: processId,
    sequence_number: String(index + 1), monotonic_time_ns: String(time + BigInt(index + 1)), artifact_id: '0',
    parent_event_id: '0', request_id: '0', type: 'gap', payload_size: Buffer.byteLength(reason), payload: hex(reason)}));
}

export async function buildEvidence({root, sessions, guestStore, dispatchStore, observedStore}) {
  const artifacts = join(root, 'artifacts');
  await mkdir(join(artifacts, 'blobs'), {recursive: true});
  for (const name of ['origin-trace.jsonl', 'request-signals.jsonl']) await cp(join(sessions, name), join(root, name));
  const demoEvents = jsonLines(await readFile(join(sessions, 'demo.jsonl'), 'utf8'));
  // Browser network records carry their tab (protocol/native-network-v3.md); the demo producer's do not.
  for (const event of demoEvents) if (event.category === 'network') event.tab_id = FIXTURE_TAB_ID;
  const demoArtifacts = jsonLines(await readFile(join(sessions, 'artifacts/manifest.jsonl'), 'utf8'));
  for (const record of demoArtifacts) await cp(join(sessions, 'artifacts', record.content_path), join(artifacts, record.content_path));
  const network = demoEvents.find(event => event.category === 'network');
  assert(network, 'demo store must contain a native network event');
  const last = demoEvents.at(-1);
  const scrolled = syntheticRequests(network, Number(last.sequence_number) + 1, last.monotonic_time_ns);
  const adjacent = timeAdjacentRequest(network, Number(scrolled.at(-1).sequence_number) + 1, scrolled.at(-1).monotonic_time_ns);
  const lastBrowser = adjacent.filter(event => event.process_id === network.process_id).at(-1);
  const withBodies = await requestBodyRequests(network, Number(lastBrowser.sequence_number) + 1, lastBrowser.monotonic_time_ns, artifacts);
  const workerStack = await workerStackRequest(network, withBodies.events.at(-1).monotonic_time_ns, artifacts);
  const lastBodies = withBodies.events.filter(event => event.process_id === network.process_id).at(-1);
  const registrant = serviceWorkerRegistrantRequest(network, Number(lastBodies.sequence_number) + 1,
    workerStack.events.at(-1).monotonic_time_ns);
  const answered = rendererAnsweredRequests(network,
    [...demoEvents, ...scrolled, ...adjacent, ...withBodies.events, ...workerStack.events, ...registrant]);
  const lastRegistrant = registrant.filter(event => event.process_id === network.process_id).at(-1);
  const bodyCases = await bodyCaseRequests(network, Number(lastRegistrant.sequence_number) + 1, answered.at(-1).monotonic_time_ns, artifacts);
  assert(![...demoEvents, ...scrolled, ...adjacent, ...withBodies.events, ...workerStack.events, ...registrant, ...answered]
    .some(event => event.process_id === BODY_CASE_PROCESS), 'the body case renderer stream must be its own');
  const requests = [...scrolled, ...adjacent, ...withBodies.events, ...workerStack.events, ...registrant, ...answered, ...bodyCases.events];
  const lines = Array.from({length: SOURCE_LINE_COUNT}, (_, index) => index === 2
    ? `// ${HOSTILE_SOURCE_MARKER}` : `const retainedLine${index} = ${index}; // long line ${'x'.repeat(index % 7 === 0 ? 180 : 12)}`);
  const source = await artifact(artifacts, {artifact_id: '303', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'javascript', mime_type: 'text/javascript', url: HOSTILE_SOURCE_URL},
  Buffer.from(lines.join('\n') + '\n', 'utf8'));
  // A synthetic native guest bytecode buffer beside the real golden one (109).
  const bytecode = await artifact(artifacts, {artifact_id: '310', session_id: '1', navigation_id: '100', frame_id: '200',
    parent_artifact_id: '303', creator_event_id: '1', capture_origin: 'native_wasm_guest', kind: 'bytecode_buffer',
    url: 'fixture://native-guest-hostile'},
  Buffer.concat([Buffer.from(HOSTILE_BYTECODE_MARKUP, 'utf8'), Buffer.from([0xff, 0xfe, 0x00, 0x80]), Buffer.from(Array.from({length: 32}, (_, index) => index))]));
  // The real analyzer must retain a displayable parse omission without making
  // the entire workspace response invalid or inventing handler proof.
  const parseFailure = await artifact(artifacts, {artifact_id: '311', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'dynamic_javascript', kind: 'javascript', mime_type: 'text/javascript', url: 'fixture://parse-failed.js'},
  Buffer.from('function vm(code,stack){var pc=0;var ops={1:function(){stack.push(code[pc++])},2:function(){stack.pop()},3:function(){pc=code.length}};while(pc<code.length){ops[code[pc++]]();}return stack;}\nlet broken=;'));
  const glue = await artifact(artifacts, {artifact_id: INVOCATION_ARTIFACT_ID, session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'javascript', mime_type: 'text/javascript', url: 'https://hcaptcha.test/glue.js'},
  Buffer.from(INVOCATION_SOURCE, 'utf8'));
  const sourceMap = await artifact(artifacts, {artifact_id: MINIFIED_ARTIFACT_ID, session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'source_map', mime_type: 'application/json', url: 'https://cdn.test/vendor.min.js.map'},
  Buffer.from(MINIFIED_SOURCE_MAP, 'utf8'));
  const mapped = await artifact(artifacts, {artifact_id: '312', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'wasm', execution_context_id: '0', mime_type: 'application/wasm', url: 'https://fixture.invalid/map-module.wasm'},
  mapFixtureModule());
  const graphWasm = await artifact(artifacts, {artifact_id: '340', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: 'fixture://graph-dispatcher.wasm'},
  dispatcherWasm(32));
  // Block graph shapes (test25b): the exception function is the checked-in
  // tools/fixtures/wasm-block-graph build; the large one has 19,459 blocks.
  const graphShapes = [];
  for (const [id, name, bytes] of [['341', 'ladder', () => ladderWasm(1000)], ['342', 'dispatch256', () => dispatchLoopWasm(256, 2)],
    ['343', 'loops', () => loopNestWasm(8, 2)], ['344', 'exceptions', () => readFile(new URL('../fixtures/wasm-block-graph/exceptions.wasm', import.meta.url))],
    ['345', 'large', () => dispatchLoopWasm(256, 25)]]) {
    graphShapes.push(await artifact(artifacts, {artifact_id: id, session_id: '1', navigation_id: '100', frame_id: '200',
      capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: `fixture://graph-${name}.wasm`}, await bytes()));
  }
  const namedWasm = await artifact(artifacts, {artifact_id: NAMED_WASM_ARTIFACT_ID, session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: 'fixture://named-functions.wasm'},
  namedFunctionsWasm());
  const offlineRunner = await artifact(artifacts, {artifact_id: RUN_OFFLINE_ARTIFACT_ID, session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'wasm', mime_type: 'application/wasm', url: 'https://fixture.invalid/offline-runner.wasm'},
  offlineRunnerWasm());
  // A synthetic Rust and wasm-bindgen shaped module for library
  // identification (test38), built from its checked-in .wat source.
  const identified = await artifact(artifacts, {artifact_id: '410', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'network_response', kind: 'wasm', mime_type: 'application/wasm', url: 'https://fixture.invalid/identified-module.wasm'},
  await readFile(new URL('../fixtures/wasm-identification/rust-wasm-bindgen.wasm', import.meta.url)));
  const readable = await artifact(artifacts, {artifact_id: '400', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: 'fixture://readable-loop.wasm'},
  readableWasm());
  // Two builds of one synthetic program for Compare with (test40); the bytes
  // are the checked-in tools/fixtures/wasm-module-diff builds.
  const diffFixtures = new URL('../fixtures/wasm-module-diff/', import.meta.url);
  const diffBuilds = [];
  for (const [id, name] of [['430', 'build-a'], ['431', 'build-b']]) {
    diffBuilds.push(await artifact(artifacts, {artifact_id: id, session_id: '1', navigation_id: '100', frame_id: '200',
      capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: `fixture://diff-${name}.wasm`},
    await readFile(new URL(`${name}.wasm`, diffFixtures))));
  }
  // The repository-owned value-flow module (tools/fixtures/wasm-value-flow), traced by test41.
  const valueFlowWasm = await artifact(artifacts, {artifact_id: '440', session_id: '1', navigation_id: '100', frame_id: '200',
    capture_origin: 'webassembly_compile', kind: 'wasm', mime_type: 'application/wasm', url: 'fixture://value-flow.wasm'},
  await readFile(new URL('../fixtures/wasm-value-flow/value-flow.wasm', import.meta.url)));
  const guest = await goldenEvidence(artifacts, guestStore);
  const physical = await goldenEvidence(artifacts, dispatchStore);
  assert(guest.events.some(event => event.type === 'wasm_guest_dispatch'), 'guest golden store holds a guest sample');
  assert(physical.events.some(event => event.type === 'wasm_dispatch_observation'), 'dispatch golden store holds an observation');
  // An owned two-level interpreter: observed claims, one contradicting its
  // static arm label, and an inner interpreter linked to its outer handler.
  const observed = await goldenEvidence(artifacts, observedStore);
  assert(observed.events.filter(event => event.type === 'wasm_guest_invocation').length === 2, 'observed store holds outer and inner activations');
  const debuggerRecords = await debuggerObservations(network, artifacts);
  // REB_RENDERED_UI_LARGE_SOURCES names a directory holding bundle.js and
  // module.wasm for a timing and memory measurement of real-size sources
  // (artifacts 950 and 951). They are read at test time and never committed.
  const largeDirectory = process.env.REB_RENDERED_UI_LARGE_SOURCES;
  const large = largeDirectory ? [
    await artifact(artifacts, {artifact_id: '950', session_id: '1', navigation_id: '100', frame_id: '200',
      capture_origin: 'network_response', kind: 'javascript', mime_type: 'text/javascript', url: 'https://large.test/bundle.js'},
    await readFile(join(largeDirectory, 'bundle.js'))),
    await artifact(artifacts, {artifact_id: '951', session_id: '1', navigation_id: '100', frame_id: '200',
      capture_origin: 'webassembly_compile', kind: 'wasm', execution_context_id: '1', mime_type: 'application/wasm', url: 'https://large.test/module.wasm'},
    await readFile(join(largeDirectory, 'module.wasm'))),
  ] : [];
  const manifest = [...demoArtifacts, ...large, source, bytecode, parseFailure, glue, sourceMap, mapped, graphWasm, ...graphShapes, namedWasm, offlineRunner, identified, readable, ...diffBuilds, valueFlowWasm, ...withBodies.artifacts, ...bodyCases.artifacts, ...workerStack.artifacts, ...guest.artifacts, ...physical.artifacts, ...observed.artifacts, ...debuggerRecords.artifacts];
  const retained = [...demoEvents, ...requests, ...guest.events, ...physical.events, ...observed.events];
  for (const process of WORKER_STACK_PROCESSES) {
    assert.equal(retained.filter(event => event.process_id === process).length,
      workerStack.events.filter(event => event.process_id === process).length, 'worker stack renderers must be their own');
  }
  const vm = demoEvents.find(event => event.category === 'vm');
  assert(vm, 'demo store must contain a native vm event');
  // The debugger renderer's records come first, so its requests list last in Traffic.
  const events = [...debuggerRecords.events, ...retained, ...namedBudgetGaps(vm, [...debuggerRecords.events, ...retained])];
  await writeFile(join(artifacts, 'manifest.jsonl'), manifest.map(record => JSON.stringify(record) + '\n').join(''));
  await writeFile(join(root, 'events.jsonl'), events.map(event => JSON.stringify(event) + '\n').join(''));
  return {
    store: join(root, 'events.jsonl'), traceStore: join(root, 'origin-trace.jsonl'),
    signalStore: join(root, 'request-signals.jsonl'), artifacts,
    apiCollection: join(root, 'api-collection.json'), localAnalyst: join(root, 'local-analyst.json'),
    invocationSites: join(root, 'app-support', 'js-invocation-sites-v1.json'),
  };
}
