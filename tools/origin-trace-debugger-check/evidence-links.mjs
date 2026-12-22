// Evidence links over a whole stored session: a request's own records and
// their artifacts, exact opens of records outside the newest window, artifact
// lookup and decoded fields. The production controller runs against a small
// synthetic store that answers GET /api/events as the backend does.
import assert from 'node:assert/strict';
import {observationEvent, observationPanelFixture, observationUI} from './evidence-workspace.mjs';

const BROWSER = 42, RENDERER = 77;
const body = Buffer.alloc(128);
body.writeUInt16LE(3, 0); body.writeUInt16LE(128, 2); body[4] = 1; body[5] = 0x40; body[6] = 10;
body.writeBigUInt64LE(90n, 8); body.writeBigUInt64LE(90n, 16); body.fill(0xab, 32, 64); body.write('text/plain', 64, 'latin1');
const bodyRecord = (sequence, extra) => ({...observationEvent(sequence, 'network', 'response_body', '', {resource_type: 0, navigation_id: '0', ...extra}), payload: body.toString('hex'), payload_size: 128});
const artifact = (id, url) => ({protocol_version: 1, session_id: '7', artifact_id: id, navigation_id: '0', frame_id: '0', parent_artifact_id: '0', creator_event_id: '0',
  execution_context_id: '0', capture_origin: 'network_response', kind: 'response_body', url, mime_type: 'text/plain', byte_size: 90, sha256: 'ab'.repeat(32), sensitive: true});

// One request whose records end in the receiver's outcome of its body, and one
// artifact outcome that names the renderer's record of the same request.
const initiated = observationEvent(5, 'network', 'request_initiated', 'GET api.fixture.invalid', {process_id: RENDERER, request_id: '3', monotonic_time_ns: '900'});
const started = observationEvent(50, 'network', 'request_started', 'GET api.fixture.invalid', {request_id: '9', monotonic_time_ns: '1000'});
const responseBody = bodyRecord(52, {request_id: '9', parent_event_id: '50', artifact_id: '31', monotonic_time_ns: '1100'});
const completed = observationEvent(53, 'network', 'request_completed', 'api.fixture.invalid', {request_id: '9', parent_event_id: '50', status_code: 200, monotonic_time_ns: '1200'});
const stored = observationEvent(54, 'artifact', 'artifact_captured', 'accepted', {request_id: '9', parent_event_id: '52', artifact_id: '31', monotonic_time_ns: '1300'});
const stack = observationEvent(55, 'artifact', 'artifact_captured', 'accepted', {initiator_process_id: RENDERER, parent_event_id: '5', artifact_id: '32', monotonic_time_ns: '1400'});
// The browser's own record 5: only its number matches the parent `stack` names.
const sameNumber = observationEvent(5, 'runtime', 'api_call', 'Date.now');
const artifacts = [artifact('31', 'https://api.fixture.invalid/answer'), artifact('32', 'https://api.fixture.invalid/stack')];
const request = {id: 'linked', origin: 'live', method: 'GET', path: 'https://api.fixture.invalid/answer', events: [initiated, started, completed], details: [responseBody], firstOffset: '4000'};

{
  const model = observationUI.evidenceObservationModel({events: [sameNumber, initiated, started, responseBody, completed, stored, stack], artifacts, request});
  const group = name => Array.from(model.rows.filter(row => row.group === name), row => row.key);
  assert.deepEqual(group('request'), ['7:77:5', '7:42:50', '7:42:52', '7:42:53', '7:42:54'], 'A request’s detail records and their artifact outcomes are its own, in time order');
  assert.deepEqual(group('parent'), ['7:42:55'], 'An outcome that names the renderer’s record is linked to it by that parent');
  assert.equal(model.rows.find(row => row.key === '7:42:55').parentKey, '7:77:5');
  assert.notEqual(model.rows.find(row => row.key === '7:42:5').group, 'parent', 'The same number in another process is another record');
  assert.equal(model.linkedArtifacts, 2); assert.equal(model.linkedRecords, 6);
  assert.equal(observationUI.evidenceLinkedCounts(model), '6 linked records · 2 exact artifact references · 1 more in the same context');
  assert.match(observationUI.evidenceLinkedCounts(observationUI.evidenceObservationModel({events: [started], artifacts, request, eventsLimited: true})), /^4 linked records in view · /, 'A count over a part of the session says so');
  // An outcome under another request's ID stays a correlation, not a link.
  const other = {...stored, request_id: '10', parent_event_id: '49'};
  assert.equal(observationUI.evidenceObservationModel({events: [started, other], artifacts, request: {...request, events: [started], details: []}}).rows.find(row => row.key === '7:42:54').group, 'context');
}
console.log('PASS Evidence links: detail records and artifact outcomes belong to their request, renderer parents keep their process, counts over a part of the session say so');

// 200 records of 100 bytes; the newest window holds the last 40. A filtered
// read stops at a scan budget of 60 records, with or without a match, and a
// 5,000-record page stands for 40 here.
const RECORD = 100, WINDOW = 40, BUDGET = 60;
function storedSession() {
  const records = Array.from({length: 200}, (_, index) => observationEvent(index + 1, 'runtime', 'api_call', 'Date.now', {navigation_id: '202'}));
  records[4] = initiated;
  for (const event of [started, responseBody, completed, stored, stack]) records[Number(event.sequence_number) - 1] = event;
  return records;
}
function storeFixture(records = storedSession()) {
  const reads = [], end = () => records.length * RECORD;
  let held = null, failure = null;
  async function answer(url, init = {}) {
    const query = new URLSearchParams(url.split('?')[1]), filters = [...query].filter(([name]) => !['before', 'after', 'limit'].includes(name));
    reads.push({url, signal: init.signal});
    if (held) await new Promise((resolve, reject) => {held.push(resolve); init.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));});
    if (failure) return {ok: false, status: 503, json: async () => ({error: failure})};
    const limit = filters.length ? Number(query.get('limit')) : Number(query.get('limit')) * WINDOW / 5000;
    const matches = event => filters.every(([name, value]) => String(event[name]) === value);
    let from, to, events, budget = false;
    if (query.has('before')) {to = Number(query.get('before')) / RECORD; from = Math.max(0, to - limit); events = records.slice(from, to);}
    else {
      from = to = Number(query.get('after')) / RECORD; events = [];
      while (to < records.length && events.length < limit) {
        if (filters.length && to - from >= BUDGET) {budget = true; break;}
        const event = records[to++]; if (matches(event)) events.push(event);
      }
    }
    return {ok: true, status: 200, json: async () => ({count: events.length, events, network_events: [], event_window: {scan_start: String(from * RECORD)},
      query: {store_end: String(end()), limited: !budget && to < records.length, budget_exhausted: budget, malformed_lines: 0,
        next_before: from === 0 ? null : String(from * RECORD), next_after: String(to * RECORD)}})};
  }
  return {records, reads, answer, hold() {held = [];}, async release() {const waiting = held; held = null; for (const resolve of waiting) resolve(); await settle();},
    fail(message) {failure = message;},
    context: (fields = {}) => ({events: records.slice(-WINDOW), artifacts, request: null, eventsLimited: true, nextBefore: String(end() - WINDOW * RECORD), storeEnd: String(end()), mode: 'stored', ...fields})};
}
const settle = async () => {for (let turn = 0; turn < 12; turn++) await new Promise(resolve => setTimeout(resolve, 0));};
function panelOver(store, fields) {
  const fixture = observationPanelFixture(false, {rangeFetch: store.answer});
  fixture.context = store.context(fields); fixture.panel.sync();
  const {nodes} = fixture;
  return Object.assign(fixture, {store, note: () => nodes['evidence-context-note'].textContent, notice: () => nodes['evidence-workspace-notice'].textContent,
    label: () => nodes['evidence-range-label'].textContent, inspector: nodes['evidence-inspector'],
    rows: () => nodes['evidence-rows'].querySelectorAll('[data-evidence-key]'), keys: () => nodes['evidence-rows'].querySelectorAll('[data-evidence-key]').map(row => row.dataset.evidenceKey),
    filter(value) {nodes['evidence-search'].value = value; nodes['evidence-search'].emit('input');}});
}

{
  // A request older than the window: its artifact outcome is read by its IDs.
  const store = storeFixture(); store.hold();
  const panel = panelOver(store, {request});
  assert.match(panel.note(), /reading its other stored records…$/, 'Links are not called complete while they are read');
  assert.deepEqual(panel.keys(), ['7:77:5', '7:42:50', '7:42:52', '7:42:53']);
  await store.release();
  // Record 55 carries no request ID, so only a range that holds it lists it: "in view" says so.
  assert.equal(panel.note(), '5 linked records in view · 1 exact artifact reference');
  assert.deepEqual(panel.keys(), ['7:77:5', '7:42:50', '7:42:52', '7:42:53', '7:42:54']);
  assert(store.reads.every(read => new URLSearchParams(read.url.split('?')[1]).get('request_id')), 'Only this request’s records are read');
  const before = store.reads.length; panel.panel.sync(); await settle(); assert.equal(store.reads.length, before, 'A poll does not read them again');
  // Its body record is decoded beside the raw bytes, and its artifact opens.
  panel.rows().find(row => row.dataset.evidenceKey === '7:42:52').click();
  const text = panel.inspector.textContent;
  for (const fact of ['State', 'captured', 'Content type', 'text/plain', 'Body length', 'Raw hex payload', body.toString('hex')]) assert(text.includes(fact), `${fact} is shown`);
  panel.inspector.querySelector('[data-evidence-action="source"]').click(); assert.equal(panel.sourceCalls, 1);
  panel.filter('content type: text/plain'); assert.deepEqual(panel.keys(), ['7:42:52'], 'Decoded words are searched');
  panel.filter('artifact 31'); assert.deepEqual(panel.keys(), ['7:42:52', '7:42:54'], 'The filter takes an artifact ID');
}
{
  const store = storeFixture(); store.fail('fixture store is busy');
  const panel = panelOver(store, {request}); await settle();
  assert.match(panel.note(), /4 linked records in view.* · its other stored records could not be read: fixture store is busy$/, 'A failed read is not an absence');
  // Leaving the screen and coming back tries again.
  store.fail(null); panel.panel.setVisible(false); panel.panel.setVisible(true); await settle();
  assert.equal(panel.note(), '5 linked records in view · 1 exact artifact reference');
}
console.log('PASS Evidence request records: the stored outcomes of an older request are read once by its IDs, reading and failure are stated, decoded fields sit beside the raw payload and are searched with artifact IDs');

const identity = (sequence, process = BROWSER) => ({session_id: '7', process_id: process, sequence_number: String(sequence)});
{
  // A record far outside the window: found by identity, then the range around it.
  const store = storeFixture(), panel = panelOver(store); let revealed = 0;
  store.hold();
  const opening = panel.panel.openRecord(identity(100), {reveal: () => {revealed++;}});
  assert.equal(panel.label(), 'Finding event 100 of process 42 in the stored session…');
  assert.equal(revealed, 0, 'The screen does not change before the record is found');
  await store.release();
  assert.deepEqual({...await opening}, {status: 'opened', message: ''}); assert.equal(revealed, 1);
  assert.equal(panel.panel.snapshot().selectedKey, '7:42:100'); assert.equal(panel.panel.selectedEvent().sequence_number, '100');
  assert.equal(panel.label(), 'Earlier records · 40%–60% of the stored session', 'The record opens inside its own part of the session');
  assert.deepEqual(store.reads.map(read => read.url), ['/api/events?session_id=7&process_id=42&sequence_number=100&after=0&limit=1',
    '/api/events?session_id=7&process_id=42&sequence_number=100&after=6000&limit=1', '/api/events?after=10000&limit=2500', '/api/events?before=12000&limit=5000'],
  'A page that ends at its scan budget is not the end of the session');
  // One already in view, or in the newest window, needs no read.
  let before = store.reads.length;
  assert.equal((await panel.panel.openRecord(identity(101))).status, 'opened'); assert.equal((await panel.panel.openRecord(identity(200))).status, 'opened');
  assert.equal(store.reads.length, before); assert.match(panel.label(), /^Newest records/); assert.equal(panel.panel.snapshot().selectedKey, '7:42:200');

  // Nothing changes when the record cannot be opened, and the reason is exact.
  const unchanged = async (options, status, message, target = identity(100)) => {
    const label = panel.label(), snapshot = JSON.stringify(panel.panel.snapshot()); revealed = 0;
    const result = await panel.panel.openRecord(target, {reveal: () => {revealed++;}, ...options});
    assert.equal(result.status, status); assert.match(result.message, message); assert.equal(revealed, 0, `${status}: the screen stays`);
    assert.equal(panel.label(), label); assert.equal(JSON.stringify(panel.panel.snapshot()), snapshot);
  };
  await unchanged({}, 'missing', /^Event 9999 of process 42 is not in the stored session\.$/, identity(9999));
  await unchanged({}, 'missing', /^Event 100 of process 77 is not in the stored session\.$/, identity(100, RENDERER));
  await unchanged({accept: () => false}, 'changed', /no longer matches what was saved/);
  await unchanged({still: () => false}, 'superseded', /^$/);
  store.fail('fixture store is busy'); await unchanged({}, 'unavailable', /could not be read: fixture store is busy\.$/); store.fail(null);
  store.records[101] = {...store.records[99]}; await unchanged({}, 'ambiguous', /More than one stored record is event 100 of process 42/);
  // A newer move wins over a record that is still being looked for.
  store.hold(); const late = panel.panel.openRecord(identity(60)); await settle();
  const signal = store.reads.at(-1).signal, newer = panel.panel.openRecord(identity(199));
  assert.equal(signal.aborted, true); assert.equal((await newer).status, 'opened'); assert.equal((await late).status, 'superseded');
  assert.equal(panel.panel.snapshot().selectedKey, '7:42:199');
}
{
  // A gap marker repeats the number of the record before it and never stands for it.
  const store = storeFixture(); store.records.splice(100, 1, observationEvent(100, 'runtime', 'gap', '2'));
  const panel = panelOver(store); assert.equal((await panel.panel.openRecord(identity(100))).status, 'opened');
  assert.equal(panel.panel.selectedEvent().type, 'api_call');
}
{
  // An artifact the records in view do not name is looked up in the session.
  const store = storeFixture(), panel = panelOver(store);
  const find = () => panel.nodes['evidence-rows'].querySelector('[data-evidence-action="find-artifact"]');
  panel.filter('no such words'); assert.equal(find(), null, 'Only an artifact ID is looked up');
  panel.filter('artifact 31'); assert.equal(find().textContent, 'Find artifact 31 in the stored session');
  find().click(); await settle(); assert.equal(panel.panel.selectedEvent().artifact_id, '31'); assert.match(panel.label(), /^Earlier records|^Oldest records/);
  panel.filter('77777'); find().click(); await settle(); assert.match(panel.notice(), /^No stored record names artifact 77777\.$/);
  store.fail('fixture store is busy'); find().click(); await settle(); assert.match(panel.notice(), /Artifact 77777 could not be looked up: fixture store is busy\. The view is unchanged\./);
  // Links inside the screen follow an exact parent in its own process.
  store.fail(null); panel.filter(''); assert.equal((await panel.panel.openRecord(identity(55))).status, 'opened');
  panel.inspector.querySelector('[data-evidence-action="parent"]').click(); await settle();
  assert.equal(panel.panel.snapshot().selectedKey, '7:77:5');
}
console.log('PASS Evidence exact opens: one identity is found anywhere in the session and shown in its own range; missing, changed, duplicate, unreadable and superseded reads change nothing; artifact IDs are looked up; parents keep their process');
