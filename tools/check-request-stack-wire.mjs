// The C++ core verdict on every request_initiator_stack and script_identity
// record (tests/request_stack_test.cpp --golden) must match the Python
// evidence validator and the shipped Initiator decoder. Then the shipped
// Initiator panel renders a resolved stack, as text, from get_request_stack.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import fs from 'node:fs';
import {createRequire} from 'node:module';
import {runInNewContext} from 'node:vm';

const root = new URL('../', import.meta.url);
const exe = process.env.REB_REQUEST_STACK_TEST ?? new URL('build/tests/request-stack-test', root).pathname;
assert(fs.existsSync(exe), `missing ${exe}; build it with make build/tests/request-stack-test`);
const cases = JSON.parse(execFileSync(exe, ['--golden'], {encoding: 'utf8'}));
assert(cases.length > 30 && cases.some(item => item.valid) && cases.some(item => !item.valid));
const python = `import importlib.util,json,sys
s=importlib.util.spec_from_file_location('validator',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
for event in json.load(sys.stdin):
  try: m.validate_event(event,1);print('true')
  except ValueError: print('false')`;
const verdicts = execFileSync('python3', ['-c', python, new URL('tools/validate-evidence-store.py', root).pathname],
  {input: JSON.stringify(cases.map(item => item.event)), encoding: 'utf8'}).trim().split('\n').map(value => value === 'true');

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const {window, document} = parseHTML('<!doctype html><html><body><div id="tree"></div></body></html>');
const context = {document, window, URL, URLSearchParams, DataView, Uint8Array, BigInt, Number, String, Object, Error,
  location: {protocol: 'http:'}};
runInNewContext(`${fs.readFileSync(new URL('apps/research-ui/request_stack.js', root), 'utf8')}
globalThis.api = {decodeRequestStackRecord, decodeNavigationLink, createRequestStackPanel};`, context);
const {decodeRequestStackRecord, decodeNavigationLink, createRequestStackPanel} = context.api;

cases.forEach((item, index) => {
  assert.equal(verdicts[index], item.valid, `Python validator: ${item.name}`);
  if (item.event.type === 'request_initiator_stack') {
    assert.equal(decodeRequestStackRecord(item.event) !== null, item.valid, `Initiator decoder: ${item.name}`);
  }
  if (item.event.type === 'navigation_initiator_link') {
    assert.equal(decodeNavigationLink(item.event) !== null, item.valid, `Navigation link decoder: ${item.name}`);
  }
});
console.log(`PASS request stack wire: ${cases.length} C++, Python and Initiator verdicts agree`);

const stackEvent = structuredClone(cases.find(item => item.name === 'stack record').event);
const initiated = {...stackEvent, type: 'request_initiated', sequence_number: stackEvent.parent_event_id,
  parent_event_id: '0', payload: '', payload_size: 0};
const request = {events: [initiated], details: [stackEvent]};
const frames = [
  {index: 0, kind: 'javascript', async: false, script_id: 7, position: 40, eval: false,
    resolution: {status: 'resolved', artifact_id: '31', url: 'https://app.example.test/page?x=1', line: 13, column: 10,
      artifact_line: 3, artifact_column: 10, function_name: '<img src=x onerror=alert(1)>'}},
  {index: 1, kind: 'wasm', async: false, script_id: 30, function_index: 3, module_offset: 673,
    resolution: {status: 'resolved', artifact_id: '32', url: 'https://app.example.test/m.wasm', function_name: 'encrypt'}},
  {index: 2, kind: 'javascript', async: false, script_id: 40, position: 5,
    resolution: {status: 'unresolved', reason: 'source_not_retained'}},
  {index: 3, kind: 'await', async: true, script_id: 7, position: 60, eval: false,
    resolution: {status: 'resolved', artifact_id: '31', url: 'https://app.example.test/page', line: 20, column: 3,
      artifact_line: 10, artifact_column: 3, function_name: null}}
];
const taskSegments = [
  {index: 0, kind: 'set_timeout', state: 'captured', recorded: 1, bounded: false, frames_retained: true, frames: [
    {index: 0, kind: 'javascript', async: false, script_id: 7, position: 80, eval: false,
      resolution: {status: 'resolved', artifact_id: '31', url: 'https://app.example.test/page', line: 30, column: 5,
        artifact_line: 20, artifact_column: 5, function_name: 'schedule'}}]},
  {index: 1, kind: 'microtask', state: 'not_recorded', recorded: 0, bounded: false, frames_retained: false, frames: []}
];
let pending = null;
let opened = null;
let refreshed = 0;
const panel = createRequestStackPanel({
  load: parameters => {
    assert.equal(parameters.request_id, stackEvent.request_id);
    pending = Promise.resolve({status: 'recorded', state: 'captured', request: {sequence_number: stackEvent.sequence_number},
      frames_retained: true, frames, omitted: 3976, omitted_after_index: 2, task_segments: taskSegments,
      task_chain_cut: true, async_callers_not_shown: ['MessagePort and worker messages']});
    return pending;
  },
  refresh: () => { refreshed += 1; },
  open: frame => { opened = frame; }
});
const tree = document.getElementById('tree');
const chain = document.createElement('div');
chain.textContent = 'Renderer request 3';
panel.render(tree, request, [chain]);
assert.match(tree.textContent, /Request call stack.*Resolving frames.*Request initiator chain.*Renderer request 3/s);
await pending;
await new Promise(resolve => setTimeout(resolve, 0));
assert.equal(refreshed, 1);
panel.render(tree, request, [chain]);
const lines = [...tree.querySelectorAll('li')].map(item => item.textContent);
assert.deepEqual(lines, [
  '<img src=x onerror=alert(1)> @ page:13:10',
  'encrypt @ m.wasm:0x2a1',
  '(script 40) @ offset 5 · source not retained',
  '3,976 frames omitted',
  'await',
  '(anonymous) @ page:20:3',
  'setTimeout',
  'schedule @ page:30:5',
  'Microtask',
  'the call that registered it is not recorded: promise registration stacks were off (Promise stacks, under Advanced options in New Live Session…, records them)',
  'Earlier async callers were not recorded'
]);
assert.equal(tree.querySelectorAll('img').length, 0, 'captured names are text, never markup');
assert.match(tree.textContent, /Async callers not shown: MessagePort and worker messages\./);
tree.querySelector('.request-stack-open').dispatchEvent(new window.Event('click'));
assert.equal(opened.resolution.artifact_line, 3);

// A version 3 stack walked in a dedicated worker: a .then registration, a
// MessagePort post from another renderer, then a task with no script.
const workerEvent = structuredClone(stackEvent);
workerEvent.payload = `03${workerEvent.payload.slice(2, 10)}00${workerEvent.payload.slice(12, 160)}02${'00'.repeat(7)}7700000000000000${'00'.repeat(32)}`;
const workerRecord = decodeRequestStackRecord(workerEvent);
assert.equal(workerRecord?.thread, 'dedicated_worker', 'a version 3 worker record decodes its thread');
let workerPending = null;
const workerPanel = createRequestStackPanel({
  load: () => workerPending = Promise.resolve({status: 'recorded', state: 'captured',
    request: {sequence_number: workerEvent.sequence_number}, frames_retained: true, frames: [frames[0]],
    scope: {thread: 'dedicated_worker', isolate_key: '0000000000000077'},
    task_segments: [
      {index: 0, kind: 'microtask', registration: 'then', state: 'captured', recorded: 1, bounded: false, frames_retained: true,
        scope: {thread: 'dedicated_worker', process_id: 4, elsewhere: false, other_process: false}, frames: [taskSegments[0].frames[0]]},
      {index: 1, kind: 'message_port', registration: null, state: 'captured', recorded: 1, bounded: false, frames_retained: true,
        scope: {thread: 'document', process_id: 5, elsewhere: true, other_process: true}, frames: [taskSegments[0].frames[0]]},
      {index: 2, kind: 'event', registration: null, state: 'no_script', recorded: 0, bounded: false, frames_retained: false, scope: null, frames: []}
    ],
    task_chain_cut: false,
    async_callers_not_shown: ['ServiceWorker.postMessage and Client.postMessage', 'window.postMessage to or from another process']}),
  refresh: () => {}, open: () => {}
});
workerPanel.render(tree, {events: [initiated], details: [workerEvent]}, [chain]);
assert.match(tree.textContent, /Started in a dedicated worker\./);
await workerPending;
await new Promise(resolve => setTimeout(resolve, 0));
workerPanel.render(tree, {events: [initiated], details: [workerEvent]}, [chain]);
assert.deepEqual([...tree.querySelectorAll('li')].map(item => item.textContent), [
  '<img src=x onerror=alert(1)> @ page:13:10',
  'Promise.then',
  'schedule @ page:30:5',
  'MessagePort.postMessage · on the document main thread in process 5',
  'schedule @ page:30:5',
  'Event or observer',
  'scheduled while no script ran (the browser, the parser or a native callback); the chain ends here'
]);
assert.match(tree.textContent, /Async callers not shown: ServiceWorker\.postMessage and Client\.postMessage; window\.postMessage to or from another process\./);
// Exact notes: a reaction with promise stacks on and nothing remembered, a
// rejected message origin, and the per-thread budgets of each kind.
let notesPending = null;
const notesPanel = createRequestStackPanel({
  load: () => notesPending = Promise.resolve({status: 'recorded', state: 'captured',
    request: {sequence_number: workerEvent.sequence_number}, frames_retained: true, frames: [frames[0]],
    task_segments: [
      {index: 0, kind: 'microtask', registration: null, state: 'not_recorded', promise_stacks_on: true, recorded: 0,
        bounded: false, frames_retained: false, scope: null, frames: []},
      {index: 1, kind: 'set_timeout', registration: null, state: 'not_retained_budget', recorded: 3, bounded: false,
        frames_retained: false, scope: null, frames: []},
      {index: 2, kind: 'microtask', registration: 'then', state: 'not_retained_budget', recorded: 3, bounded: false,
        frames_retained: false, scope: null, frames: []},
      {index: 3, kind: 'broadcast_channel', registration: null, state: 'origin_rejected', recorded: 0, bounded: false,
        frames_retained: false, scope: null, frames: []}
    ],
    task_chain_cut: false, async_callers_not_shown: []}),
  refresh: () => {}, open: () => {}
});
notesPanel.render(tree, {events: [initiated], details: [workerEvent]}, [chain]);
await notesPending;
await new Promise(resolve => setTimeout(resolve, 0));
notesPanel.render(tree, {events: [initiated], details: [workerEvent]}, [chain]);
assert.deepEqual([...tree.querySelectorAll('li')].map(item => item.textContent).slice(1), [
  'Microtask',
  'the call that registered it is not recorded: promise registration stacks were on, but this thread remembered no registration for it (a builtin such as Promise.all registered it, capture was off when it was registered, or 2,048 later registrations replaced it)',
  'setTimeout',
  'frames not retained: the browser that recorded this capture sent at most 1,024 scheduling stacks per thread; current builds send every one',
  'Promise.then',
  'frames not retained: the browser that recorded this capture sent at most 1,024 promise registration stacks per thread; current builds send every one',
  'BroadcastChannel.postMessage',
  'its task origin did not validate (forged, damaged or longer than 1,544 bytes), so the sender is not known; the chain ends here'
]);
// A request stack an older build left over its thread's budget says so.
const overBudget = structuredClone(workerEvent);
overBudget.payload = `${overBudget.payload.slice(0, 8)}05${overBudget.payload.slice(10)}`;
assert.equal(decodeRequestStackRecord(overBudget)?.state, 'not_retained_budget');
panel.render(tree, {events: [initiated], details: [overBudget]}, [chain]);
assert.match(tree.textContent, /the browser that recorded this capture sent at most 1,024 stacks per thread\. Current builds retain every stack\./);
assert.doesNotMatch(tree.textContent, /this renderer already sent/);
// A worker an older build left past its renderer's table limit: named, nothing walked or read.
const limitCase = cases.find(item => item.name === 'stack record thread limit');
assert(limitCase?.valid, 'golden thread-limit record');
const limited = {...limitCase.event, parent_event_id: initiated.sequence_number, session_id: initiated.session_id,
  process_id: initiated.process_id};
assert.equal(decodeRequestStackRecord(limited)?.state, 'not_walked_thread_limit');
let limitReads = 0;
createRequestStackPanel({load: () => { limitReads += 1; return new Promise(() => {}); }, refresh: () => {}, open: () => {}})
  .render(tree, {events: [initiated], details: [limited]}, [chain]);
assert.match(tree.textContent, /Started in a dedicated worker\.\s*No stack was walked: the browser that recorded this capture gave stack tables to at most 32 workers per renderer/);
assert.equal(limitReads, 0, 'nothing is read for a stack that was not walked');

const workerLoader = structuredClone(workerEvent);
workerLoader.payload = `0300800002000000${'00'.repeat(72)}02${'00'.repeat(7)}7700000000000000${'00'.repeat(32)}`;
panel.render(tree, {events: [initiated], details: [workerLoader]}, [chain]);
assert.match(tree.textContent, /Request call stack\s*Worker loader/);
assert.match(tree.textContent, /a dedicated worker started this request: its script or module loader/);

const parser = structuredClone(stackEvent);
parser.payload = `0100800002080000${'00'.repeat(120)}`;
panel.render(tree, {events: [initiated], details: [parser]}, [chain]);
assert.match(tree.textContent, /Request call stack\s*Not known/);
assert.match(tree.textContent, /The browser that recorded this capture did not say what asked for it/);
// A version 4 record says what asked for a request that no script started.
[['00', 'Not known', /could not tell what asked/], ['01', 'Parser', /HTML or XML parser asked/],
  ['02', 'CSS', /style sheet or a style attribute asked/], ['03', 'Module import', /import statement of a module script asked/],
  ['04', 'Script, stack gone', /A script asked for this request earlier/]]
  .forEach(([starter, label, text]) => {
    const started = structuredClone(stackEvent);
    started.payload = `0400800002000000${'00'.repeat(72)}01${'00'.repeat(15)}${starter}${'00'.repeat(31)}`;
    panel.render(tree, {events: [initiated], details: [started]}, [chain]);
    assert.equal(tree.querySelector('.request-stack-parser').textContent, label);
    assert.match(tree.textContent, text);
  });
// A load the browser started in a later task shows the calls that asked for it.
const laterEvent = structuredClone(stackEvent);
laterEvent.payload = `0400800001200200${'00'.repeat(14)}0200${'00'.repeat(8)}${'09'.repeat(32)}${stackEvent.payload.slice(128, 160)}01${'00'.repeat(47)}`;
let laterPending = null;
const laterPanel = createRequestStackPanel({
  load: () => laterPending = Promise.resolve({status: 'recorded', state: 'captured', starter: null, asked_earlier: true,
    request: {sequence_number: laterEvent.sequence_number}, frames_retained: true, frames: [], scope: {thread: 'document', isolate_key: '0'},
    task_segments: [{...taskSegments[0], kind: 'event'}, {...taskSegments[0], index: 1, kind: 'event'}], task_chain_cut: false, async_callers_not_shown: []}),
  refresh: () => {}, open: () => {}
});
laterPanel.render(tree, {events: [initiated], details: [laterEvent]}, [chain]);
assert.match(tree.textContent, /JavaScript asked for this request in an earlier task\. Resolving frames/);
await laterPending;
await new Promise(resolve => setTimeout(resolve, 0));
laterPanel.render(tree, {events: [initiated], details: [laterEvent]}, [chain]);
assert.match(tree.textContent, /The browser started this request in a later task\. These are the calls that asked for it\./);
assert.deepEqual([...tree.querySelectorAll('li')].map(item => item.textContent), [
  'Asked for this load', 'schedule @ page:30:5', 'Event or observer', 'schedule @ page:30:5'
]);
panel.render(tree, {events: [initiated], details: []}, [chain]);
assert.match(tree.textContent, /No request call stack record/);

// A CORS preflight names the request it was sent for, and that one its preflights; each opens the other.
const shownRequests = [];
const preflightPanel = createRequestStackPanel({load: () => assert.fail('a preflight has no stack to read'), refresh: () => {}, open: () => {},
  openRequest: id => shownRequests.push(id)});
const asking = {id: 'S1:R52:1', method: 'PUT', path: 'https://api.test/<b>', status: 200};
preflightPanel.render(tree, {initiator: 'preflight', events: [], details: [], preflightFor: asking, preflights: []}, [chain]);
assert.match(tree.textContent, /Sent for\s*PUT https:\/\/api\.test\/<b> · 200/);
assert.doesNotMatch(tree.textContent, /call stack record/);
tree.querySelector('button').click();
preflightPanel.render(tree, {initiator: 'preflight', events: [], details: [], preflightFor: null, preflights: []}, [chain]);
assert.match(tree.textContent, /not in the retained records/);
preflightPanel.render(tree, {events: [initiated], details: [], preflights: [{id: 'S1:B7:9', method: 'OPTIONS', path: 'api.test', status: 'pending'}]}, [chain]);
assert.match(tree.textContent, /CORS preflight\s*OPTIONS api\.test\s*Request initiator chain/);
tree.querySelector('button').click();
assert.deepEqual(shownRequests, ['S1:R52:1', 'S1:B7:9']);

// A browser navigation row reads the renderer stack its link names.
const linkCase = cases.find(item => item.name === 'navigation link');
assert(linkCase?.valid, 'golden navigation link');
const linkEvent = linkCase.event;
const started = {...linkEvent, type: 'request_started', sequence_number: linkEvent.parent_event_id, parent_event_id: '0'};
let navigationPending = null;
const navigationPanel = createRequestStackPanel({
  load: parameters => {
    assert.deepEqual({...parameters}, {process_id: '41', navigation_sequence: '9', session_id: linkEvent.session_id});
    navigationPending = Promise.resolve({status: 'recorded', state: 'captured', request: {sequence_number: '9'},
      navigation: {kind: 'window_open'}, frames_retained: true, frames: [frames[0]], task_segments: [],
      async_callers_not_shown: ['MessagePort and worker messages']});
    return navigationPending;
  },
  refresh: () => {},
  open: () => {}
});
navigationPanel.render(tree, {events: [started], details: [linkEvent]}, [chain]);
assert.match(tree.textContent, /Script started this navigation/);
await navigationPending;
await new Promise(resolve => setTimeout(resolve, 0));
navigationPanel.render(tree, {events: [started], details: [linkEvent]}, [chain]);
assert.match(tree.textContent, /Started by window\.open\./);
assert.deepEqual([...tree.querySelectorAll('li')].map(item => item.textContent), ['<img src=x onerror=alert(1)> @ page:13:10']);
navigationPanel.render(tree, {events: [started], details: []}, [chain]);
assert.match(tree.textContent, /no script navigation stack names this request/);
// A read that did not reach the request's records is unknown, not missing.
let outsidePending = null;
let refreshes = 0;
const outsidePanel = createRequestStackPanel({
  load: () => outsidePending = Promise.resolve({status: 'outside_scan', state: 'captured', coverage: {complete: false, scope: 'bounded_range'}}),
  refresh: () => {refreshes += 1;}, open: () => {}
});
outsidePanel.render(tree, request, [chain]);
await outsidePending;
await new Promise(resolve => setTimeout(resolve, 0));
outsidePanel.render(tree, request, [chain]);
assert.match(tree.textContent, /not in the scanned range of the event store, so it is unknown rather than missing/);
assert.equal(refreshes, 1, 'the panel repaints once when the unknown state arrives');
// Past the indexed range another read would scan the same bytes, so the panel does not repeat it.
for (const [behind, expected] of [[false, 1], [true, 2]]) {
  let reads = 0, pending = null;
  const panel = createRequestStackPanel({
    load: () => { reads += 1; return pending = Promise.resolve({status: 'outside_scan', index_behind: behind, coverage: {complete: false, scope: 'bounded_range'}}); },
    refresh: () => {}, open: () => {}
  });
  panel.render(tree, request, [chain]);
  await pending;
  await new Promise(resolve => setTimeout(resolve, 2100));
  panel.render(tree, request, [chain]);
  assert.equal(reads, expected, behind ? 'an index that is behind is asked again' : 'a settled answer is not read again');
}
const scriptOutside = createRequestStackPanel({
  load: () => outsidePending = Promise.resolve({status: 'recorded', state: 'captured', request: {sequence_number: stackEvent.sequence_number}, frames_retained: true,
    frames: [{index: 0, kind: 'javascript', async: false, script_id: 9, position: 1, resolution: {status: 'unresolved', reason: 'script_identity_outside_scan'}}],
    task_segments: [], async_callers_not_shown: []}),
  refresh: () => {}, open: () => {}
});
scriptOutside.render(tree, request, [chain]);
await outsidePending;
await new Promise(resolve => setTimeout(resolve, 0));
scriptOutside.render(tree, request, [chain]);
assert.match(tree.textContent, /not in the scanned range/);
console.log('PASS Initiator panel: frames as text, Wasm, unresolved reason, omitted marker, await, setTimeout and microtask segments, cut chain, worker stacks, what asked without a script, a load started later, Promise.then registrations, message segments from another process, no-script ends, promise stacks on with nothing remembered, rejected origins, per-thread budgets, the worker thread limit, navigation stacks, Parser, Worker loader, CORS preflights, no record and an outside-scan status');
