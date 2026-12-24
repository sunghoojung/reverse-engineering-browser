// Fingerprinting and VM speak for the whole session, not for the event poll's
// newest window of it. Every shipped script runs in the offline DOM model of
// check-native-only-startup.cjs; only HTTP is substituted, by an event store
// that answers the filtered get_events as protocol/http-api.md describes it.
// Not rendered QA.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {setImmediate as nextTurn} from 'node:timers/promises';
import {runInContext} from 'node:vm';

const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const signalCategories = new Set(['canvas', 'webgl', 'web_audio', 'navigator', 'permissions', 'storage', 'webrtc', 'runtime']);

const page = loadShippedUi();
const {context, window} = page;
context.AbortSignal = AbortSignal;
const run = source => runInContext(source, context);
const $ = selector => window.document.querySelector(selector);
const text = selector => $(selector).textContent;
const rows = () => [...window.document.querySelectorAll('.signal-event-row')];
const chips = () => [...window.document.querySelectorAll('.signal-tab-scope')].map(chip => [...chip.children].map(part => part.textContent).join(' '));
const cards = () => Object.fromEntries([...window.document.querySelectorAll('.signal-surface-card')]
  .map(card => [card.dataset.category, card.querySelector('strong').textContent]));
const settle = async () => { for (let turn = 0; turn < 40; turn++) await nextTurn(); };

const event = (sequence, category, type, operation, extra = {}) => ({
  protocol_version: 3, session_id: '7', sequence_number: String(sequence), monotonic_time_ns: String(1000 + sequence),
  navigation_id: '1', frame_id: '1', artifact_id: '0', parent_event_id: '0', request_id: '0', process_id: 11, thread_id: 1,
  tab_id: 2, category, type, payload_encoding: 'hex', payload: Buffer.from(operation).toString('hex'), payload_size: operation.length,
  browser_context_id_high: '0', browser_context_id_low: '0', encoded_data_length: '0', decoded_body_length: '0', status_code: 0,
  error_code: 0, resource_type: 0, flags: 0, payload_truncated: false, initiator_request_id: 0, initiator_process_id: 0, ...extra
});

// The event store behind GET /api/events. An offset is the count of records
// before it, and `budget` the records one page may scan; `hold` keeps an
// answer back until the check releases it.
function eventStore() {
  const store = {records: [], reads: [], fail: null, hold: null, first: 0, budget: Infinity};
  store.poll = () => {
    const from = Math.max(0, store.records.length - 5000);
    return {events: store.records.slice(from), limited: from > 0, before: from > 0 ? String(from) : null};
  };
  store.answer = url => {
    const query = new URL(url, 'http://local').searchParams;
    assert.deepEqual([...query.keys()].filter(key => !['category', 'type', 'limit', 'before', 'after'].includes(key)), []);
    const read = Object.fromEntries(query);
    store.reads.push(read);
    assert.deepEqual(read.category.split(',').sort(), [...signalCategories].sort());
    if (store.fail) return Response.json({error: 'unavailable'}, {status: store.fail});
    const cursor = Number(read.before ?? read.after ?? store.first), end = store.records.length;
    if (cursor > end || cursor < store.first) return Response.json({error: 'The cursor names no record of this store.'}, {status: 400});
    const wanted = record => read.category.split(',').includes(record.category) && read.type.split(',').includes(record.type);
    const forward = read.after !== undefined, limit = Number(read.limit);
    const top = read.before === undefined ? end : cursor;
    const from = forward ? cursor : Math.max(0, top - store.budget), to = forward ? Math.min(end, cursor + store.budget) : top;
    const matches = store.records.map((record, offset) => ({record, offset}))
      .filter(({record, offset}) => wanted(record) && offset >= from && offset < to);
    const listed = forward ? matches.slice(0, limit) : matches.slice(-limit), limited = listed.length < matches.length;
    const next_before = forward ? null : limited ? listed[0].offset : from > 0 ? from : null;
    return Response.json({events: listed.map(({record}) => record), query: {limited, store_end: String(end),
      budget_exhausted: !limited && (forward ? to < end : from > 0),
      next_after: String(forward ? limited ? listed.at(-1).offset + 1 : to : top), next_before: next_before === null ? null : String(next_before)}});
  };
  return store;
}

let backend = null;
context.fetch = async url => {
  if (!String(url).startsWith('/api/events?')) throw new Error('Offline check: only the event store answers');
  const answer = backend.answer(String(url));
  if (backend.hold) await backend.hold;
  return answer;
};
// What the event poll leaves in the page after it read this store.
function poll() {
  const {events, limited, before} = backend.poll();
  context.pollFixture = {events, limited, before};
  run(`Object.assign(state, {events: pollFixture.events, eventsLimited: pollFixture.limited, eventNextBefore: pollFixture.before,
    eventPollAnswered: true, connection: 'connected', broker: 'unavailable', sessionMode: 'idle', eventFailureKind: null})`);
}
function openSession(records) {
  backend = eventStore();
  backend.records = records;
  run(`Object.assign(state, {signalStore: null, signalPage: 0, signalDrawnKey: null, signalTabId: 'all', signalCategoryFilter: 'all',
    selectedSignalEventKey: null, signalView: 'rendering', artifacts: []}); state.signalSelectedKeysByTab.clear(); state.signalNewKeys.clear()`);
  poll();
}
const render = () => run('renderFingerprintActivity()');
run(`showScreen('signals')`);

// Records the harness writes about itself share a surface's category.
openSession([event(1, 'runtime', 'api_call', 'Performance.now'), event(2, 'runtime', 'capture_stream_end', '\u0001\u0000\u0004\u0007'),
  event(3, 'navigator', 'property_read', 'Navigator.userAgent'), event(4, 'runtime', 'listener_dispatch', '\u0001\u0002'),
  event(5, 'storage', 'csp_violation', '\u0003')]);
render();
assert.equal(text('#signal-event-count'), '2');
assert.equal(cards().runtime, '1');
assert.equal(cards().storage, '0');
assert.deepEqual(rows().map(row => row.querySelector('.signal-event-operation').textContent), ['Navigator.userAgent', 'Performance.now']);
assert.match(text('#signal-render-list'), /^No Canvas readback has been captured\./, 'The poll holds this whole store, so it proves the absence');
assert.deepEqual(backend.reads, [], 'A store the poll holds whole is read once');
console.log('PASS internal records of a surface\'s category are no page activity');

// A readback made before the newest 5,000 events. While it is unread, the
// screen says so; it never says that nothing was captured.
const early = [event(1, 'canvas', 'api_call', 'CanvasRenderingContext2D.fillRect'), event(2, 'canvas', 'api_call', 'HTMLCanvasElement.toDataURL'),
  event(3, 'storage', 'api_call', 'Storage.setItem', {tab_id: 3}), event(4, 'canvas', 'capture_stream_end', '\u0001')];
const later = Array.from({length: 6000}, (_, index) => event(10 + index, 'network', 'request_body', '', {request_id: String(index + 1)}));
const longSession = [...early, ...later, event(7000, 'runtime', 'api_call', 'Performance.now')];
openSession(longSession);
let release;
backend.hold = new Promise(resolve => { release = resolve; });
render();
assert.equal($('#signal-notice').dataset.kind, 'loading');
assert.match(text('#signal-notice'), /^Reading the stored session\. 1 fingerprint event so far\.$/);
assert.equal(cards().canvas, '…', 'An unread surface is not a zero');
assert.equal(text('#signal-render-count'), '…');
assert.equal(text('#signal-render-summary'), 'None read yet');
assert.match(text('#signal-render-list'), /^Looking for Canvas readbacks/);
assert.match(text('#signal-operation-summary'), /so far$/);
render(); render();
assert.equal(backend.reads.length, 1, 'One read runs at a time');
release(); backend.hold = null;
await settle();
assert.notEqual($('#signal-notice').dataset.kind, 'loading');
assert.equal(text('#signal-event-count'), '4');
assert.equal(text('#signal-family-count'), '3');
assert.deepEqual(cards(), {canvas: '2', webgl: '0', web_audio: '0', navigator: '0', permissions: '0', storage: '1', webrtc: '0', runtime: '1'});
assert.equal(text('#signal-operation-summary'), '4 unique operations');
assert.equal(text('#signal-render-summary'), '1 canvas readback');
assert.match(text('#signal-render-list'), /toDataURL · 1 observed drawing call/);
assert.equal(backend.reads.length, 1);
render(); await settle();
assert.equal(backend.reads.length, 1, 'A session that did not change is not read again');
console.log('PASS a surface captured before the newest 5,000 events is counted and listed, and is "reading" until then');

// A live session: the next poll brings only what it added.
backend.records = [...longSession, ...Array.from({length: 20}, (_, index) => event(7100 + index, 'webgl', 'api_call', 'WebGLRenderingContext.getParameter'))];
poll(); render(); await settle();
assert.equal(cards().webgl, '20');
assert.equal(text('#signal-event-count'), '24', 'A record of both the poll and the store counts once');
assert.deepEqual(backend.reads.slice(1).map(read => [read.before, read.after]), [[undefined, String(longSession.length)]]);

// A page ends at its scan budget too, with or without a match; the read goes on in both directions.
openSession([event(1, 'canvas', 'api_call', 'canvas.save'), ...later]);
backend.budget = 2000;
render(); await settle();
assert.deepEqual([cards().canvas, backend.reads.length], ['1', 4]);
backend.records = [...backend.records, ...later, event(30000, 'webrtc', 'api_call', 'RTCPeerConnection.createOffer')];
poll(); render(); await settle();
assert.equal(cards().webrtc, '1');
assert.equal(backend.reads.length, 8);
openSession(longSession); render(); await settle();

// A cleared store refuses the old cursor, and the screen starts over.
backend.records = longSession.slice(0, 5500); backend.first = 0;
poll(); render(); await settle();
assert.equal(cards().webgl, '0');
assert.equal(text('#signal-event-count'), '3');

// A store that changes while it is being read is read again after the wait, never in a loop.
const refused = Array.from({length: 6000}, (_, index) => event(index + 1, 'canvas', 'api_call', 'canvas.save'));
openSession(refused);
backend.first = 6000;
render(); await settle();
assert.deepEqual(backend.reads.map(read => read.before), [undefined, '1000']);
assert.match(text('#signal-notice'), /^Older fingerprint events are not listed: the store changed while it was read\./);
backend.first = 0;
run('state.signalStore.retryAt = 0'); render(); await settle();
assert.equal(text('#signal-event-count'), '6,000');
console.log('PASS later polls read only what was added, and a replaced store is read from its start');

// Newest page first, back to the start of a store of many pages.
const many = Array.from({length: 12300}, (_, index) => event(index + 1, 'canvas', 'api_call', 'CanvasRenderingContext2D.measureText', {tab_id: 2 + index % 2}));
openSession(many);
render(); await settle();
assert.equal(text('#signal-event-count'), (12300).toLocaleString('en-US'));
assert.deepEqual(chips(), ['All tabs 12,300', 'Tab 2 6,150', 'Tab 3 6,150']);
assert.deepEqual(backend.reads.map(read => read.before), [undefined, '7300', '2300']);

// Activity lists every one of them, a page at a time.
run(`state.signalView = 'activity'; renderFingerprintActivity()`);
const sequence = row => Number(/event (\d+)$/.exec(row.querySelector('.signal-event-meta').textContent)[1]);
assert.equal(rows().length, 500);
assert.deepEqual([sequence(rows()[0]), sequence(rows().at(-1))], [12300, 11801]);
assert.equal($('#signal-newer').disabled, true);
const seen = new Set(rows().map(sequence));
while (!$('#signal-older').disabled) { $('#signal-older').click(); rows().forEach(row => seen.add(sequence(row))); }
assert.equal(seen.size, 12300);
assert.equal(rows().at(-1) && sequence(rows().at(-1)), 1);
assert.match(text('#signal-visible-count'), /^12,001.12,300 of 12,300$/);
// New operations push an older page down; the page being read stays.
rows()[0].click();
const reading = sequence(rows()[0]);
backend.records = [...many, ...Array.from({length: 700}, (_, index) => event(20000 + index, 'runtime', 'api_call', 'Performance.now'))];
poll(); render(); await settle();
assert(rows().some(row => sequence(row) === reading && row.getAttribute('aria-selected') === 'true'), 'An older page keeps its place');
// An operation another screen asks for opens the page that holds it.
run(`state.signalPage = 0; state.selectedSignalEventKey = 'S7:P11:E5000'; renderFingerprintActivity()`);
assert.equal(sequence(rows().find(row => row.getAttribute('aria-selected') === 'true')), 5000);
$('#signal-latest').click();
assert.equal(sequence(rows()[0]), 20699);
console.log('PASS Activity pages through every operation, and opens the page of a selected one');

// One name for a tab, in the chips, the rows and the details.
openSession([event(1, 'canvas', 'api_call', 'canvas.save', {tab_id: 31}), event(2, 'canvas', 'api_call', 'canvas.save', {tab_id: 305}),
  event(3, 'canvas', 'api_call', 'canvas.save', {tab_id: 0})]);
run(`state.signalView = 'activity'; state.requests = [{id: 'r', events: [pollFixture.events[1]], event: pollFixture.events[1]}]`);
render();
assert.deepEqual(chips(), ['All tabs 3', 'Tab 31 1', 'Tab 305 1', 'Unattributed 1']);
assert.deepEqual(rows().map(row => row.querySelector('.signal-event-meta').textContent.split(' · ')[1]), ['Unattributed', 'Tab 305', 'Tab 31']);
rows()[1].click();
assert.match(text('#signal-detail'), /Browser tabTab 305/);
// A tab Traffic has requests of has Traffic's name here, and its ID in the tooltip.
const start = {...event(9, 'network', 'request_started', ''), tab_id: 31, loader_kind: 1};
context.namedRequest = {id: 'page', method: 'GET', path: 'http://shop.test/cart', mainFrame: true, tabIds: ['31'], events: [start], event: start, firstTimestamp: 1n};
run('state.requests = [namedRequest]');
render();
assert.deepEqual(chips(), ['All tabs 3', 'shop.test 1', 'Tab 305 1', 'Unattributed 1']);
assert.equal(window.document.querySelectorAll('.signal-tab-scope')[1].title, 'shop.test/cart · tab id 31');
assert.match(window.document.querySelectorAll('.signal-tab-scope')[2].title, /^Browser tab ID 305\. Traffic has no request of this tab\.$/);
assert.deepEqual(rows().map(row => row.querySelector('.signal-event-meta').textContent.split(' · ')[1]), ['Unattributed', 'Tab 305', 'shop.test']);
run("state.requestTabId = 'all'; renderRequestScopes()");
assert.equal($('#request-tab-scopes').children[1].children[0].textContent, 'shop.test', 'Traffic and Fingerprinting give a tab one name');
run('state.requests = []');
console.log('PASS chips, rows and details name a tab as Traffic does, and by its browser tab ID where Traffic has no request of it');

// Stop and Clear show only while they can act; one that goes away hands over the keyboard.
const shownActions = () => ['stop-capture', 'clear-events'].filter(id => !$(`#signal-${id}`).hidden);
assert.deepEqual(shownActions(), [], 'A stored session has nothing to stop or clear');
run("Object.assign(state, {captureControlsAvailable: true, captureStopped: false, broker: 'connected', sessionMode: 'live'})");
render();
assert.deepEqual(shownActions(), ['stop-capture']);
$('#signal-stop-capture').focus();
run("state.captureAction = 'stop'"); render();
assert.deepEqual([shownActions(), $('#signal-stop-capture').disabled], [['stop-capture'], true], 'A stop that runs stays in place');
run('state.captureAction = null; state.captureStopped = true'); render();
assert.deepEqual(shownActions(), ['clear-events']);
run("Object.assign(state, {captureControlsAvailable: false, captureStopped: false, broker: 'unavailable', sessionMode: 'idle'})"); render();
assert.deepEqual(shownActions(), []);

// With nothing recorded one message says so, in place of empty counts, tabs and panels.
openSession([]); run("state.broker = 'connected'"); render();
assert.equal($('#screen-signals').dataset.empty, 'true');
assert.equal($('#signal-scopebar').hidden, true);
assert.match(text('#signal-notice'), /^No page has used a fingerprinting surface yet\./);
run("Object.assign(state, {captureControlsAvailable: true, broker: 'connected', sessionMode: 'live'})"); render();
assert.equal($('#signal-scopebar').hidden, false, 'A live session with nothing recorded can still be stopped');
run("Object.assign(state, {captureControlsAvailable: false, broker: 'unavailable', sessionMode: 'idle'})");
openSession([event(1, 'storage', 'api_call', 'Storage.setItem')]); render();
assert.equal($('#screen-signals').dataset.empty, 'false');
assert.equal(text('#signal-render-summary'), '', 'The canvas list alone says that there is no readback');
console.log('PASS Stop and Clear show only while they can act, and an empty session is said once');

// A read that fails leaves the absence unproven, and says that.
openSession(later);
backend.fail = 503;
render(); await settle();
assert.equal($('#signal-notice').dataset.kind, 'error');
assert.match(text('#signal-notice'), /^Older fingerprint events are not listed: the read returned 503\./);
assert.doesNotMatch(text('#screen-signals'), /No Canvas readback has been captured|No canvas readbacks|No operations/);
assert.equal(cards().canvas, '…');
render(); await settle();
assert.equal(backend.reads.length, 1, 'A failed read waits before it is tried again');
backend.fail = null;
run('state.signalStore.retryAt = 0'); render(); await settle();
assert.match(text('#signal-render-list'), /^No Canvas readback has been captured\./, 'Only the finished read proves the absence');
assert.equal(cards().canvas, '0');
console.log('PASS "none captured" needs a finished read');

// VM. An analysis that still runs says so; only a finished one says none.
const sha = letter => letter.repeat(64);
const finding = (artifact, letter, score) => ({artifact_id: String(artifact), artifact_sha256: sha(letter), finding_id: String(artifact).padStart(24, '0'),
  runtime: 'webassembly', status: 'partial', tier: 'likely-vm', vm_score: score, anti_bot_score: 0, evidence_families: ['dispatch'], observations: [],
  runtime_context: {session_id: '7', navigation_id: '1', frame_id: '1', frame_attribution: 'available', request_records: 0, signal_records: [],
    events_filter: {session_id: '7', navigation_id: '1', frame_id: '1'}}, coverage: {complete: true}});
const analysis = results => ({contract_version: 1, document_kind: 'vm-analysis', document_digest: sha('a'), results, mixed_findings: []});
const template = JSON.parse(await readFile(new URL('../tests/research_ui/fixtures/vm-opcode-workspace-v2.json', import.meta.url), 'utf8'));
const workspace = (artifact, letter, counts = {}) => ({...structuredClone(template.workspaces[0]), interpreter_artifact_id: String(artifact),
  finding_id: String(artifact).padStart(24, '0'), source_artifact_sha256: sha(letter), runtime: 'webassembly', sample_count: 0, samples: [], ...counts,
  coverage: {...template.workspaces[0].coverage, omissions: Object.keys(counts).length ? []
    : [{reason: 'sampler-unavailable', detail: 'No dispatch sample names this interpreter.'}]}});
const vm = values => { context.vmFixture = values; run(`Object.assign(state, vmFixture); renderVmLab()`); };
const vmRows = () => [...window.document.querySelectorAll('.vm-row')];
const artifactOf = row => Number(/artifact (\d+)/.exec(row.querySelector('.vm-row-meta').textContent)[1]);
const selected = () => artifactOf(vmRows().find(row => row.getAttribute('aria-selected') === 'true'));

run(`showScreen('vm'); state.events = []`);
vm({broker: 'unavailable', connection: 'connected', eventFailureKind: null, vmFindings: [], selectedVmFindingId: null, vmDefaultFindingId: null,
  vmAnalysisSelection: null, vmAnalysisStatus: 'loading', vmAnalysisDocument: null, vmAnalysisGeneration: 1, vmOpcodeWorkspace: null,
  vmOpcodeWorkspaceStatus: 'loading', namedGaps: [], sequenceGaps: 0n});
assert.equal($('#vm-notice').dataset.kind, 'loading');
assert.match(text('#vm-notice'), /^Analyzing the stored session/);
assert.equal(text('#vm-count'), '…');
assert.equal($('#vm-detail').getAttribute('aria-busy'), 'true');
assert.doesNotMatch(text('#vm-findings-workspace'), /No VM findings|No valid VM findings/);
vm({vmAnalysisStatus: 'unavailable', vmAnalysisError: 'HTTP 503.'});
assert.match(text('#vm-detail'), /could not be read/);
vm({vmAnalysisStatus: 'ready', vmAnalysisDocument: analysis([]), vmOpcodeWorkspaceStatus: 'ready'});
assert.equal(text('#vm-count'), '0');
assert.match(text('#vm-detail'), /^No valid VM findings have been captured\./);
console.log('PASS the VM screen says "none" only after the analysis finished');

// Three instances of one module and an unrelated one that scores higher.
// Only two instances ran under the samplers.
const document = analysis([finding(40, 'c', 99), finding(1751, 'b', 95), finding(1754, 'b', 95), finding(1755, 'b', 95)]);
const artifacts = [40, 1751, 1754, 1755].map(id => ({artifact_id: String(id), session_id: '7', kind: 'wasm', capture_origin: 'webassembly_compile',
  url: `https://site.test/${id === 40 ? 'other' : 'vm'}.wasm`, sha256: sha(id === 40 ? 'c' : 'b'), byte_size: 100}));
context.findingsFixture = document;
const findings = run('vmFindingsFromAnalysis(findingsFixture)');
vm({vmAnalysisDocument: document, vmFindings: findings, artifacts, vmOpcodeWorkspace: null, vmOpcodeWorkspaceStatus: 'loading'});
assert.equal(selected(), 40, 'Before the workspace, the best score');
const workspaces = {...template, workspaces: [workspace(1751, 'b'), workspace(1754, 'b', {native_wasm_observation_count: 970, native_wasm_indirect_observation_count: 852}),
  workspace(1755, 'b', {native_guest_sample_count: 6479}), workspace(40, 'c')]};
vm({vmOpcodeWorkspace: workspaces, vmOpcodeWorkspaceStatus: 'ready'});
assert.deepEqual(vmRows().map(artifactOf), [1755, 40], 'One row for each file: guest samples first, then the score order');
assert.equal(text('#vm-count'), '2');
assert.equal(selected(), 1755, 'The default moves to the entry whose samples arrived');
const [first, second] = vmRows();
assert.equal(first.querySelector('.vm-row-title').textContent, 'vm.wasm');
assert.equal(first.querySelector('.vm-row-meta').textContent, 'artifact 1755 · 3 copies · 6,479 guest samples');
assert.equal(first.querySelector('.vm-kind').textContent, 'Likely VM · score 95');
assert.equal(first.title, 'vm.wasm · artifact 1755 · 3 copies · 6,479 guest samples · https://site.test/vm.wasm');
assert.equal(second.title, 'other.wasm · artifact 40 · no runtime samples · https://site.test/other.wasm');

// The DOM model has no focus of its own; a removed element loses it here too.
let focused = null;
window.HTMLElement.prototype.focus = function () { focused = this; };
Object.defineProperty(window.document, 'activeElement', {configurable: true, get: () => focused?.isConnected ? focused : window.document.body});

// Every copy stays one choice away, best sampled first.
const copies = () => $('.vm-copy-picker select');
const chooseCopy = artifact => {
  copies().value = [...copies().children].find(option => option.textContent.includes(`artifact ${artifact}`)).value;
  copies().dispatchEvent(new window.Event('change'));
};
assert.deepEqual([...copies().children].map(option => option.textContent), ['1 of 3 · artifact 1755 · 6,479 guest samples',
  '2 of 3 · artifact 1754 · 970 br_table samples, 852 call_indirect samples', '3 of 3 · artifact 1751']);
chooseCopy(1751);
assert.equal(selected(), 1751, 'The row follows the chosen copy');
assert.deepEqual(vmRows().map(artifactOf), [1751, 40]);
assert.match(vmRows()[0].title, /artifact 1751 · 3 copies · no runtime samples/);
assert(window.document.activeElement === copies(), 'The keyboard stays on the choice');

// The instance without samples names the ones that have them, and opens them.
const sibling = $('.vm-sibling-samples');
assert.match(sibling.textContent, /^No runtime samples were retained for this artifact\. The same bytes have samples as artifact 1755 \(6,479 guest samples\), artifact 1754 /);
assert.doesNotMatch(text('#vm-detail'), /reb-native-vm-fixture|missing sampler/);
vm({vmOpcodeWorkspace: {...workspaces}});
assert.equal(selected(), 1751, 'A chosen entry stays chosen');
[...sibling.querySelectorAll('button')].find(button => button.textContent === 'Show artifact 1755').click();
assert.equal(selected(), 1755);
assert.equal($('.vm-sibling-samples'), null);
// Without a sampled sibling the notice says what is missing, and no more.
vmRows()[1].click();
assert.equal($('.vm-sibling-samples'), null);
assert(copies() === null, 'A file loaded once has no copies to choose from');
assert.match(text('#vm-detail'), /Static only\. No dispatch sample names this interpreter\. No host call has a guest position\./, 'The notice says what the backend says');
assert.doesNotMatch(text('#vm-detail'), /reb-native-vm-fixture|missing sampler/);
console.log('PASS VM entries with runtime samples come first and are the default; copies of one file share a row and stay selectable; the others name them');

// Weak findings are counted and folded behind the reason, never dropped.
const candidate = (artifact, letter, score, extra = {}) => ({...finding(artifact, letter, score), tier: 'vm-candidate', vm_threshold: 60, required_family_count: 3, ...extra});
const mixed = [finding(40, 'c', 99), candidate(50, 'd', 55), candidate(51, 'd', 55), candidate(60, 'e', 35)];
const weakToggle = () => $('.vm-weak-toggle');
const showFindings = (results, values = {}) => {
  context.findingsFixture = analysis(results);
  vm({vmAnalysisDocument: context.findingsFixture, vmFindings: run('vmFindingsFromAnalysis(findingsFixture)'), selectedVmFindingId: null, vmDefaultFindingId: null,
    vmWeakShown: null, vmOpcodeWorkspace: {...template, workspaces: [workspace(40, 'c')]}, artifacts: [40, 50, 51, 60].map(id => ({artifact_id: String(id),
      session_id: '7', kind: 'javascript', capture_origin: 'network_response', url: `https://site.test/${id}.js`, sha256: sha('c'), byte_size: 100})), ...values});
};
showFindings(mixed);
assert.deepEqual(vmRows().map(artifactOf), [40]);
assert.equal(text('#vm-count'), '1 strong · 2 weak');
assert.equal(weakToggle().textContent, '2 weak findingsScore under 60, no runtime samples');
assert.equal(weakToggle().title, '2 files with weak signs of a VM, loaded 3 times');
assert.equal(weakToggle().getAttribute('aria-expanded'), 'false');
weakToggle().click();
assert.deepEqual(vmRows().map(artifactOf), [40, 50, 60]);
assert.equal(weakToggle().getAttribute('aria-expanded'), 'true');
assert(window.document.activeElement === weakToggle(), 'The keyboard stays on the toggle');
assert.equal(selected(), 40, 'Opening the fold selects nothing else');
assert.deepEqual(vmRows().map(row => row.getAttribute('tabindex')), ['0', '0', '-1'], 'Tab goes from the toggle into the weak findings');
vmRows()[1].click();
assert.equal($('.vm-finding-why').textContent, 'Weak: score 55, and a likely VM needs 60. No runtime samples.');
assert.equal($('.vm-finding-provenance').open, true, 'Without handlers the evidence is what there is');
vm({vmOpcodeWorkspace: {...template, workspaces: [workspace(40, 'c')], document_digest: sha('f')}});
assert.equal(selected(), 50, 'A weak finding stays selected');
weakToggle().click();
assert.deepEqual(vmRows().map(artifactOf), [40]);
assert.equal(selected(), 40, 'Folding lets go of a weak finding');

// A sample shows one running, whatever its score.
showFindings(mixed, {vmOpcodeWorkspace: {...template, workspaces: [workspace(40, 'c'), workspace(60, 'e', {native_guest_sample_count: 12})]}});
assert.deepEqual(vmRows().map(row => row.querySelector('.vm-kind').textContent), ['Seen running · score 35', 'Likely VM · score 99']);
assert.equal(text('#vm-count'), '2 strong · 1 weak');

// Only weak ones: the pane says so, and one press lists them.
showFindings(mixed.slice(1));
assert.equal(vmRows().length, 0);
assert.equal(text('#vm-count'), '0 strong · 2 weak');
assert.match(text('#vm-detail'), /^No likely VM in this session2 files \(loaded 3 times\) share some features with a VM, as ordinary code can\. A likely VM scores 60 or more; these do not, and no runtime samples show one running\./);
$('.vm-only-weak button').click();
assert.deepEqual(vmRows().map(artifactOf), [50, 60]);
assert(window.document.activeElement === vmRows()[0], 'The keyboard goes to the first one');
// A high score alone is not enough, and the reason says what is missing.
showFindings([candidate(60, 'e', 70)], {vmWeakShown: true, selectedVmFindingId: null});
vmRows()[0].click();
assert.equal($('.vm-finding-why').textContent, 'Weak: it shows 1 kind of evidence, and a likely VM needs 3. No runtime samples.');
assert.equal(weakToggle().textContent, '1 weak findingToo little evidence for a likely VM, no runtime samples');
// An analysis of a script that was cut short says so where its finding is read.
const cutDetail = 'Cut short: the answer broke off, so this may be only the start of the file.';
showFindings([{...finding(40, 'c', 99), status: 'partial', coverage: {complete: false, omissions: [{reason: 'artifact-cut-short', detail: cutDetail}]}}]);
assert.equal($('.vm-finding-why').textContent, cutDetail);
console.log('PASS weak VM findings are counted, folded behind the reason and one press away');

// A panel with nothing for the finding is not offered, and the first one that
// holds something opens.
showFindings(mixed);
const panels = [...window.document.querySelectorAll('.vm-workbench-tabs button')];
const offered = panels.filter(button => button.dataset.empty !== 'true');
assert.deepEqual(panels.filter(button => button.dataset.empty === 'true').map(button => button.title), Array(panels.length - offered.length).fill('Nothing here for this finding'));
assert(offered.length > 0 && offered.length < panels.length);
assert.deepEqual(panels.filter(button => button.getAttribute('aria-pressed') === 'true').map(button => button.textContent), [offered[0].textContent]);
console.log('PASS the VM dock opens on a panel that holds something');

// A tab that needs files of its own says so in one line, and what fills it.
for (const [tab, root, dead] of [['execution', '#vm-semantics-workflow', null], ['static', '#vm-static-workspace', null], ['contextual', '#vm-contextual-workspace', null],
  ['packs', '#vm-packs-workspace', '.vm-tool-results'], ['ledger', '#vm-ledger-workspace', '.vm-tool-results']]) {
  $(`#vm-show-${tab}`).click();
  const lines = [...$(root).querySelectorAll('p')].map(line => line.textContent).filter(line => line.startsWith('Nothing here for the selected finding yet. '));
  assert.equal(lines.length, 1, tab);
  if (dead) assert.equal($(`${root} ${dead}`).hidden, true, `${tab} has no results pane yet`);
  else assert.equal($(root).getAttribute('data-empty'), 'true', `${tab} hides its empty panes`);
  const capabilities = {search: true, previous: true, next: true};
  $(root).dispatchEvent(new window.CustomEvent('vm-workspace-query', {detail: capabilities}));
  if (!dead) assert.deepEqual({...capabilities}, {search: false, previous: false, next: false}, `${tab} offers no search over nothing`);
}
console.log('PASS VM tabs without their files say so in one line');

page.release();
assert.deepEqual(page.asyncErrors, []);
