// Event-window admission and the gap counts the status bar and the Traffic
// notice show, through the production models, app.js notice and the chips
// module in a LinkeDOM document (no layout or focus; make rendered-ui-check
// covers the packaged window).
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {runInNewContext} from 'node:vm';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const models = evidenceModelsSource();
const app = await readResearchUiApp();
const chipsSource = await readFile(new URL('../apps/research-ui/evidence_chips.js', import.meta.url), 'utf8');
const traffic = (await Promise.all(['traffic_view.js', 'traffic_view_rows.js', 'traffic_view_coverage.js']
  .map(name => readFile(new URL('../apps/research-ui/' + name, import.meta.url), 'utf8')))).join('');
const trafficStart = traffic.indexOf('function trafficRequestFailed(');
const trafficEnd = traffic.indexOf('function renderTrafficRows(', trafficStart);
assert(trafficStart >= 0 && trafficEnd > trafficStart);
const failedNoticeHelpers = traffic.slice(trafficStart, trafficEnd);
const start = app.indexOf('      function setNetworkNotice(');
const end = app.indexOf('      function textElement(', start);
assert(start >= 0 && end > start, 'Traffic notice helpers must stay extractable');
const state = {
  sessionMode: 'live',
  broker: 'connected',
  eventFailureKind: null,
  eventsLimited: true,
  events: [],
  sequenceGaps: 280n,
  queueDrops: 280n,
  eventCountScope: 'store',
  requests: [],
  trafficFlags: {}
};
const {window} = parseHTML('<!doctype html><html><body><div id="network-notice" hidden></div><input id="filter"></body></html>');
const {document} = window;
const elements = {networkNotice: document.getElementById('network-notice'), requestFilter: document.getElementById('filter')};
let evidenceShown = 0;
const context = {state, TextEncoder, TextDecoder, elements, document, window, navigator: {}, setTimeout, clearTimeout,
  showCaptureGapsInEvidence() { evidenceShown += 1; }};
runInNewContext(chipsSource, context);
const api = runInNewContext(
  `${failedNoticeHelpers}\n${models}\n${app.slice(start, end)};({isBrokerResponse,isBrokerEvent,decodePayload,acceptEventWindow,captureWideTotal,countSequenceGaps,countReportedQueueDrops,requestsFromEvents,shownSequenceGaps,shownQueueDrops,shownNamedGaps,namedGapReason,namedGapsFromEvents,namedGapsIn,captureGapClasses,captureGapClassChip,captureGapStatusChip,eventCountScopeLabel,eventCountScopeTitle,fingerprintCoverageNotice,renderNetworkNotice,fingerprintSignalCategories,vmGapCategories,networkGapCategories,decodeBrokerRefusal,brokerRefusalsFromEvents,shownBrokerRefusals,fingerprintEventsFromEvents})`,
  context
);
const chips = context.RebEvidenceChips;
// Counts use the reader's locale grouping; expectations are built the same way.
const n = value => new Intl.NumberFormat().format(value);
// What the Traffic notice line shows: its lead and each chip's text.
const notice = () => {
  const line = elements.networkNotice;
  const lead = line.querySelector('.ev-notice-lead');
  return {hidden: line.hidden, kind: line.dataset.kind, lead: lead && !lead.hidden ? lead.textContent : '',
    chips: [...line.querySelectorAll('.ev-notice-chips .ev-chip')].map(chip => chip.textContent),
    names: [...line.querySelectorAll('.ev-notice-chips .ev-chip')].map(chip => chip.getAttribute('aria-label')),
    text: line.hidden ? '' : line.textContent};
};
// The status bar's chip over every class the summaries count.
const statusChip = () => api.captureGapStatusChip(api.captureGapClasses({sequenceGaps: api.shownSequenceGaps(),
  queueDrops: api.shownQueueDrops(), malformedLines: state.eventMalformedLines ?? 0, namedGaps: api.shownNamedGaps(),
  brokerRefusals: api.shownBrokerRefusals()}));

const canvas = sequence => ({
  protocol_version: 3,
  session_id: '1',
  sequence_number: String(sequence),
  process_id: 7,
  category: 'canvas',
  type: 'api_call',
  payload_encoding: 'hex',
  payload: '',
  payload_size: 0
});
state.events = [canvas(1), canvas(2)];
assert.equal(api.countSequenceGaps(state.events), 0n);
assert.equal(api.countReportedQueueDrops(state.events), 0n);
assert.equal(api.captureWideTotal('280'), 280n);
assert.equal(api.captureWideTotal(280), null);
{
  const chip = statusChip();
  assert.equal(chip.text, '560 gaps');
  assert.equal(chip.name, '560 gaps in the stored capture');
  assert.equal(chip.tone, 'loss');
  assert.equal(chip.breakdown.scope, 'stored capture');
  assert.deepEqual(Array.from(chip.breakdown.rows, row => [row.label, row.count]), [['Record numbers missing', 280n], ['Records dropped', 280n]]);
  assert.equal(chip.breakdown.note, 'Counts can overlap: a dropped record can also leave its number missing.');
}
api.renderNetworkNotice();
assert.deepEqual(notice(), {hidden: false, kind: 'gap', lead: 'Incomplete capture',
  chips: ['280 record numbers missing', '280 records dropped', `newest ${n(5000)} events`],
  names: ['280 record numbers missing in the stored capture', '280 records dropped in the stored capture', `Rows come from the newest ${n(5000)} events`],
  text: notice().text});
assert.match(notice().text, /Show in Evidence$/);
elements.networkNotice.querySelector('.ev-notice-action[data-action="evidence"]').click();
assert.equal(evidenceShown, 1, 'Show in Evidence opens the coverage panel');
// Opening a chip shows its scope, meaning and nothing in place of the counts.
{
  const sequence = elements.networkNotice.querySelector('.ev-chip[data-key="sequence"]');
  assert.equal(sequence.getAttribute('aria-expanded'), 'false');
  sequence.click();
  assert.equal(sequence.getAttribute('aria-expanded'), 'true');
  const panel = document.getElementById(sequence.getAttribute('aria-controls'));
  assert.match(panel.textContent, /^Record numbers missingstored captureThe browser numbers its records, and these numbers were never stored\./);
  sequence.click();
  assert.equal(sequence.getAttribute('aria-expanded'), 'false');
}
// Dismissing the line hides it for this session until a class it did not
// hold appears; the status bar chip keeps every count meanwhile.
elements.networkNotice.querySelector('.ev-notice-dismiss').click();
assert.equal(notice().hidden, true);
api.renderNetworkNotice();
assert.equal(notice().hidden, true, 'A dismissed line stays dismissed across polls');
assert.equal(statusChip().text, '560 gaps');
state.eventMalformedLines = 2;
api.renderNetworkNotice();
assert.deepEqual(notice().chips, ['280 record numbers missing', '280 records dropped', '2 unreadable lines', `newest ${n(5000)} events`], 'A new class brings the line back');
state.eventMalformedLines = 0;
api.renderNetworkNotice();
assert.equal(notice().hidden, false);
// Every count reads in the locale grouping, never as raw digits.
state.sequenceGaps = 75511n;
api.renderNetworkNotice();
assert.equal(notice().chips[0], `${n(75511)} record numbers missing`);
assert.equal(statusChip().text, `${n(75791)} gaps`);
if (new Intl.NumberFormat().resolvedOptions().locale.startsWith('en')) assert.equal(notice().chips[0], '75,511 record numbers missing');
state.sequenceGaps = 280n;
assert.equal(
  api.fingerprintCoverageNotice(280n, 280n),
  'Some fingerprint activity may be missing: 280 record numbers missing, 280 records dropped in the stored capture. The status bar says why.'
);

state.sequenceGaps = null;
state.queueDrops = null;
assert.equal(statusChip(), null, 'No gap is no chip');
state.sequenceGaps = 280n;
state.queueDrops = 280n;

const request = (sequence, type) => ({
  protocol_version: 3,
  session_id: '9',
  sequence_number: String(sequence),
  monotonic_time_ns: String(sequence),
  navigation_id: '1',
  frame_id: '1',
  artifact_id: '0',
  parent_event_id: '0',
  request_id: String(sequence),
  process_id: 7,
  thread_id: 1,
  tab_id: 1,
  category: 'network',
  type,
  payload_encoding: 'hex',
  payload: '',
  payload_size: 0,
  browser_context_id_high: '0',
  browser_context_id_low: '0',
  encoded_data_length: '0',
  decoded_body_length: '0',
  status_code: 0,
  error_code: 0,
  resource_type: 1,
  flags: 0,
  payload_truncated: false,
  initiator_request_id: 0,
  initiator_process_id: 0
});
const gap = {
  ...request(285, 'gap'),
  category: 'webgl',
  payload_size: 3,
  payload: Buffer.from('280').toString('hex')
};
const retained = [
  request(1, 'request_initiated'),
  request(2, 'request_started'),
  request(3, 'response_started'),
  request(4, 'request_completed'),
  gap
];
assert.equal(api.countReportedQueueDrops(retained), 280n);
const rows = api.requestsFromEvents(retained, 'live');
const retainedTypes = new Set(rows.flatMap(row => row.events.map(event => event.type)));
for (const type of ['request_initiated', 'request_started', 'response_started', 'request_completed']) {
  assert(retainedTypes.has(type), type);
}
assert(!retainedTypes.has('gap'));
const response = {
  count: retained.length,
  events: retained,
  sequence_gaps: '280',
  queue_drops: '280',
  sequence_gaps_saturated: false,
  queue_drops_saturated: false
};
assert.equal(api.isBrokerResponse(response), true);
response.sequence_gaps = '0280';
assert.equal(api.isBrokerResponse(response), false);

console.log('PASS scoped gap totals stay visible when the rendered event window has no gap, and retained request events still form a Traffic row');

// Run the actual admission/update helpers, not a handwritten summary projection.
const coverage = {scope: 'bounded_tail', scan_start: '100', scan_end: '200', scan_limit: 67108864,
  events_limited: false, network_events_limited: true};
const bounded = {...response, sequence_gaps: '280', event_window: coverage, network_events: retained.slice(0, 4)};
assert.equal(api.isBrokerResponse(bounded), true);
api.acceptEventWindow(bounded);
api.renderNetworkNotice();
assert.deepEqual(notice().chips, ['280 record numbers missing', '280 records dropped', `newest ${n(5000)} events`, 'newest 64 MiB']);
assert.deepEqual(notice().names.slice(0, 2), ['280 record numbers missing in the scanned tail', '280 records dropped in the scanned tail']);
{
  const limit = elements.networkNotice.querySelector('.ev-chip[data-key="window"]');
  limit.click();
  assert.match(document.getElementById(limit.getAttribute('aria-controls')).textContent, /so older lifecycle records can be missing/);
  limit.click();
  const scan = elements.networkNotice.querySelector('.ev-chip[data-key="scan"]');
  scan.click();
  assert.match(document.getElementById(scan.getAttribute('aria-controls')).textContent, /only the newest 64 MiB is scanned/);
  scan.click();
}
assert.equal(statusChip().name, '560 gaps in the scanned tail');
assert.equal(statusChip().breakdown.scope, 'newest 64 MiB');
for (const invalid of [
  {...bounded, network_events: [gap]},
  {...bounded, event_window: {...coverage, scope: 'store'}},
  {...bounded, event_window: {...coverage, scan_end: '99'}},
  {...bounded, event_window: {...coverage, scan_end: '67108965'}},
  {...bounded, event_window: {...coverage, next_before: '201'}},
  {...bounded, event_window: {...coverage, next_before: 100}},
]) assert.equal(api.isBrokerResponse(invalid), false);
// The event index counts a whole store larger than the scan limit; the windows
// still end at scan_end, and next_before reads the older events.
const indexedStore = {...bounded, event_window: {...coverage, scope: 'store', scan_start: '0',
  scan_end: '450000000', next_before: '449000000'}};
assert.equal(api.isBrokerResponse(indexedStore), true);
api.acceptEventWindow(indexedStore);
assert.equal(statusChip().name, '560 gaps in the stored capture');
assert.equal(api.isBrokerResponse({...indexedStore, event_window: {...indexedStore.event_window, next_before: null}}), true);
api.acceptEventWindow({count: 0, events: []});
assert.equal(state.sequenceGaps, null, 'legacy/missing summaries must not preserve old totals');
assert.equal(state.queueDrops, null);
assert.equal(state.eventCountScope, 'rendered_window');
assert.equal(state.networkEventsAvailable, false);
assert.equal(api.eventCountScopeLabel(), 'the visible event window');
assert.equal(api.eventCountScopeTitle(), 'visible events');
console.log('PASS production scoped summary admission, independent network bounds and legacy refresh reset');

const refreshStart = app.indexOf('      // Evidence times are relative to the store');
const refreshEnd = app.indexOf('      function useStandalonePreview()', refreshStart);
assert(refreshStart >= 0 && refreshEnd > refreshStart);
Object.assign(state, {refreshing: false, eventEtag: null, signalKnownKeys: null, signalNewKeys: new Set(),
  lastValidAnalysisFindings: [], selectedRequestId: null});
let refreshBody = {...bounded, network_events: bounded.network_events.map(event => ({...event, request_id: '1'})), events: [{...request(999, 'api_call'), category: 'canvas'}], count: 1};
const noop = () => {};
const refresh = runInNewContext(`${models}\n${app.slice(refreshStart, refreshEnd)};refresh`, {
  state, TextEncoder, TextDecoder, TypeError, AbortSignal,
  elements: {gaps: {textContent: ''}},
  document: {querySelector: () => ({hidden: true})},
  fetch: async () => ({ok: true, status: 200, text: async () => JSON.stringify(refreshBody), headers: {get: () => 'fixture'}}),
  fingerprintEventsFromEvents: () => [], signalEventKey: noop,
  vmFindingsFromEvents: () => ({findings: [], malformedCount: 0}),
  rebuildTrafficRequests: () => { state.requests = state.nativeRequests; },
  resetRequestSelection: noop, updateSelectionSummary: noop, renderShellStatus: noop,
  renderNetworkNotice: noop, renderRequests: noop, renderInspector: noop, renderEvidence: noop,
  renderFingerprintActivity: noop, refreshRequestSignalProfile: noop, refreshArtifacts: noop, refreshSelectedRequestBody: noop,
  followVmAnalysis: noop, renderVmLab: noop
});
await refresh();
assert.equal(state.eventFailureKind, null);
assert.equal(state.nativeRequests.length, 1, 'production refresh uses independently retained network events');
assert.equal(state.nativeRequests[0].operation, 'request_completed');
assert.equal(state.nativeRequests[0].rank, 5);
assert.equal(state.events[0].category, 'canvas');
// rebuildTrafficRequests() shows exactly the native rows; there is no second producer.
const liveRows = state.nativeRequests;
assert.equal(liveRows.length, 1, 'A canvas-only general window still leaves the retained network request in Traffic');
assert.equal(liveRows[0].operation, 'request_completed');
assert.equal(liveRows[0].events.some(event => event.category === 'network'), true);
for (const [type, status] of [['request_failed', 'failed'], ['response_completed', 200], ['request_redirected', 302]]) {
  refreshBody = {...bounded, count: 1, events: [{...request(999, 'api_call'), category: 'canvas'}],
    network_events: [{...request(200, type), status_code: typeof status === 'number' ? status : 0}]};
  await refresh();
  assert.equal(state.eventFailureKind, null);
  assert.equal(state.nativeRequests.length, 1);
  assert.equal(state.nativeRequests[0].status, status, `production refresh preserves ${type}`);
  assert.equal(state.nativeRequests[0].operation, type);
}
refreshBody = {count: 0, events: []};
await refresh();
assert.equal(state.sequenceGaps, null);
assert.equal(state.queueDrops, null);
assert.equal(state.nativeRequests.length, 0);
console.log('PASS actual refresh keeps Traffic outcomes through a general canvas window and resets missing summaries');

Object.assign(state, {sequenceGaps: 18446744073709551615n, queueDrops: 18446744073709551615n,
  sequenceGapsSaturated: true, queueDropsSaturated: true, eventCountScope: 'bounded_tail'});
api.renderNetworkNotice();
const most = n(18446744073709551615n);
assert.deepEqual(notice().chips.slice(0, 2), [`≥${most} record numbers missing`, `≥${most} records dropped`]);
assert.equal(statusChip().text, `≥${n(36893488147419103230n)} gaps`, 'A saturated class makes the total a lower bound');
const saturated = api.fingerprintCoverageNotice(state.sequenceGaps, state.queueDrops, 'the scanned tail');
assert.match(saturated, new RegExp(`≥${most} record numbers missing`));
assert.match(saturated, new RegExp(`≥${most} records dropped`));
console.log('PASS primary Traffic and fingerprint notices disclose saturated totals as lower bounds');

for (const invalid of ['2\n', '2\r', '2 ', ' 2', '+2', '02', '-2', '18446744073709551616']) {
  assert.equal(api.captureWideTotal(invalid), null);
  assert.equal(api.countReportedQueueDrops([{...gap, payload: Buffer.from(invalid).toString('hex')}]), 1n);
}
assert.equal(api.countSequenceGaps([request(1, 'request_started'), {...gap, sequence_number: '4', session_id: '9'}, request(5, 'request_completed')]), 2n,
  'visible fallback and backend both count a present gap marker in sequence high-water accounting');
console.log('PASS strict unsigned summaries/drop payloads and gap-marker high-water parity');

for (const sequences of [[3, 1, 2], [1, 4, 2, 3], [3, 1, 2, 2]]) {
  assert.equal(api.countSequenceGaps(sequences.map(n => request(n, 'request_started'))), 0n,
    'late ACK identities close holes and duplicates do not create loss');
}
assert.equal(api.countSequenceGaps([1, 5, 3].map(n => request(n, 'request_started'))), 2n);
console.log('PASS delayed-ACK and duplicate-aware sequence gaps');

// Live 2026-10-31 capture: two Wasm interpreters hit their 16-observation
// budgets. The browser kept exact samples and wrote two named vm gaps; nothing
// was dropped from a queue and no fingerprint or network evidence was lost.
const budgetGap = (sequence, reason, category = 'vm') => ({
  ...request(sequence, 'gap'), category, process_id: 11, payload_size: reason.length, payload: Buffer.from(reason).toString('hex')
});
const liveBudgets = [budgetGap(1, 'native_wasm_dispatch_budget_incomplete'), budgetGap(2, 'native_wasm_indirect_budget_incomplete')];
const liveResponse = {count: 2, events: liveBudgets, network_events: [], sequence_gaps: '0', queue_drops: '0',
  sequence_gaps_saturated: false, queue_drops_saturated: false, event_window: {...coverage, scope: 'store', scan_start: '0', network_events_limited: false},
  named_gaps: [{category: 'vm', reason: 'native_wasm_dispatch_budget_incomplete', count: '1'},
    {category: 'vm', reason: 'native_wasm_indirect_budget_incomplete', count: '1'}]};
assert.equal(api.isBrokerResponse(liveResponse), true);
Object.assign(state, {events: liveBudgets, requests: [], eventsLimited: false});
api.acceptEventWindow(liveResponse);
assert.equal(api.shownQueueDrops(), 0n, 'named budget markers are not queue drops');
{
  const chip = statusChip();
  assert.equal(chip.text, 'VM steps skipped 2 times', 'A single class says what it counts');
  assert.equal(chip.tone, 'limit', 'A sampling budget is a limit, not a loss');
  assert.deepEqual(Array.from(chip.breakdown.reasons, entry => [entry.token, entry.count]),
    [['native_wasm_dispatch_budget_incomplete', 1n], ['native_wasm_indirect_budget_incomplete', 1n]]);
}
elements.networkNotice.hidden = false;
api.renderNetworkNotice();
assert.equal(notice().hidden, true, 'Traffic has no network loss to report');
assert.equal(elements.networkNotice.children.length, 0);
assert.equal(api.namedGapsIn(api.shownNamedGaps(), api.fingerprintSignalCategories).length, 0, 'a vm budget leaves Fingerprinting complete');
// The VM notice is one chip per class; each reason chip names its raw token
// and its one-line meaning from the glossary the models define.
assert.deepEqual(Array.from(api.captureGapClasses({namedGaps: api.namedGapsIn(api.shownNamedGaps(), api.vmGapCategories)}), entry => api.captureGapClassChip(entry).text),
  ['VM steps skipped 2 times']);
assert.deepEqual({...chips.reason('native_wasm_dispatch_budget_incomplete')}, {label: 'Wasm br_table steps skipped: limit per second', kind: 'limit',
  meaning: 'The page ran more of these in a second than this session samples. Every one up to the limit is exact. After it, only where they ran is kept, up to a limit, then how many. The next second samples again.'});
const overflowBytes = Buffer.alloc(32);
overflowBytes.writeUInt16LE(1, 0);
overflowBytes.writeUInt16LE(32, 2);
overflowBytes[4] = 1;
overflowBytes.writeUInt32LE(9, 8);
overflowBytes.writeUInt32LE(47, 12);
overflowBytes.writeUInt32LE(1000, 16);
overflowBytes.writeUInt32LE(2, 20);
const overflowEvent = {...request(8, 'wasm_dispatch_overflow'), category: 'vm', payload_size: 32, payload: overflowBytes.toString('hex')};
assert.equal(api.isBrokerEvent(overflowEvent), true);
assert.equal(api.decodePayload(overflowEvent),
  'Wasm br_table overflow identity: function 9, byte 47, selector 1000, arms 2, ring 0. Not a full observation.');
overflowBytes.writeUInt16LE(31, 6);
assert.equal(api.isBrokerEvent({...overflowEvent, payload: overflowBytes.toString('hex')}), true);
assert.match(api.decodePayload({...overflowEvent, payload: overflowBytes.toString('hex')}), /ring 31/);
overflowBytes.writeUInt16LE(32, 6);
assert.equal(api.isBrokerEvent({...overflowEvent, payload: overflowBytes.toString('hex')}), false);
overflowBytes.writeUInt16LE(0, 6);
assert.equal(api.isBrokerEvent({...overflowEvent, artifact_id: '1'}), false);
assert.equal(api.isBrokerEvent({...overflowEvent, parent_event_id: '4'}), false);
overflowBytes[4] = 9;
assert.equal(api.isBrokerEvent({...overflowEvent, payload: overflowBytes.toString('hex')}), false);
overflowBytes[4] = 1;
// An identity's module offset has a full observation's bound, V8's largest
// module, not the 16 Mi of an index: the renderer names a refused site of a
// module past 16 MiB (#572). One such record in a response must not refuse
// the whole window. The Python validator decides the same events alike.
{
  const indirectBytes = Buffer.alloc(40);
  indirectBytes.writeUInt16LE(1, 0);
  indirectBytes.writeUInt16LE(40, 2);
  indirectBytes[4] = 1;
  indirectBytes.writeUInt32LE(4, 8);
  indirectBytes.writeUInt32LE(5, 20);
  const bounds = [[7, false], [16777215, true], [16777216, true], [2 ** 30 - 1, true], [2 ** 30, false]];
  const cases = bounds.flatMap(([offset, valid]) => {
    overflowBytes.writeUInt32LE(offset, 12);
    indirectBytes.writeUInt32LE(offset, 12);
    return [[{...overflowEvent, payload: overflowBytes.toString('hex')}, valid],
      [{...overflowEvent, type: 'wasm_indirect_overflow', payload_size: 40, payload: indirectBytes.toString('hex')}, valid]];
  });
  for (const [event, valid] of cases) {
    assert.equal(api.isBrokerEvent(event), valid, `${event.type} ${event.payload.slice(24, 32)}`);
    assert.equal(api.isBrokerResponse({...response, sequence_gaps: '280', count: 1, events: [event]}), valid);
  }
  const python = "import importlib.util,json,sys\ns=importlib.util.spec_from_file_location('validator',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)\nfor event in json.load(sys.stdin):\n try:m.validate_event(event,1);print('true')\n except ValueError:print('false')";
  const verdict = execFileSync('python3', ['-c', python, new URL('validate-evidence-store.py', import.meta.url).pathname],
    {input: JSON.stringify(cases.map(([event]) => event)), encoding: 'utf8'}).trim().split('\n').map(value => value === 'true');
  assert.deepEqual(verdict, cases.map(([, valid]) => valid), 'Python overflow offset bounds');
  overflowBytes.writeUInt32LE(47, 12);
}
assert.deepEqual({...chips.reason('native_js_dispatch_budget_incomplete')}, {label: 'JavaScript dispatch steps skipped: limit reached', kind: 'limit',
  meaning: 'This session\'s limit for these was reached. The ones kept are exact, and later ones were skipped.'});
const controlledBudgets = [
  budgetGap(3, 'native_wasm_dispatch_function_budget_incomplete'),
  budgetGap(4, 'native_wasm_indirect_site_budget_incomplete'),
  budgetGap(5, 'native_wasm_dispatch_filtered')
];
{
  const classes = api.captureGapClasses({namedGaps: api.namedGapsFromEvents(controlledBudgets)});
  assert.deepEqual(Array.from(classes, entry => [entry.key, api.captureGapClassChip(entry).text]),
    [['budget:vm', 'VM steps skipped 2 times'], ['policy:vm', 'VM steps filtered out once']]);
  const chip = api.captureGapStatusChip(classes);
  assert.equal(chip.text, 'Some steps skipped', 'Limits alone are not gaps');
  assert.equal(chip.breakdown.title, 'What was skipped');
  assert.equal(chip.tone, 'limit', 'Budgets and policy exclusions alone are limits');
  assert.deepEqual(Array.from(chip.breakdown.rows, row => [row.label, row.times]), [['VM steps skipped', true], ['VM steps filtered out', true]]);
  assert.equal(chip.breakdown.note, '');
}
{
  // A filter reason this UI has no label for is a policy exclusion by its ending, never a loss.
  const classes = api.captureGapClasses({namedGaps: [{category: 'vm', reason: 'native_wasm_table_filtered', count: 7n},
    {category: 'vm', reason: 'native_wasm_dispatch_transport_unavailable', count: 2n}]});
  assert.deepEqual(Array.from(classes, entry => [entry.key, entry.tone, entry.count]), [['lost:vm', 'loss', 2n], ['policy:vm', 'limit', 7n]]);
  assert.equal(api.captureGapStatusChip(classes).text, '2 gaps · some steps skipped');
}
assert.deepEqual({...chips.reason('native_wasm_dispatch_filtered')}, {label: 'Wasm br_table steps left out by your filter', kind: 'policy',
  meaning: 'This session\'s own module or function filter left these out. They took no place in the sample.'});
// A capture from an earlier build names a browser per-function cap. Its records
// were refused, so nothing says a place or a count is kept of them.
assert.deepEqual({...chips.reason('native_wasm_dispatch_browser_function_budget_incomplete')}, {label: 'Wasm br_table steps refused: over the browser\'s limit',
  kind: 'loss', meaning: 'These were over the browser\'s own limit, so it refused them and they were not kept.'});
// A reason no list here holds reads as a sentence too, by its shape, and keeps
// its own name beside it.
for (const [reason, label] of [['native_wasm_dispatch_module_unbound', 'Wasm br_table steps not kept: module unknown'],
  ['native_wasm_indirect_document_unavailable', 'Wasm call_indirect steps not kept: page already gone'],
  ['native_wasm_execution_transport_unavailable', 'Wasm run results not kept: could not be sent'],
  ['native_wasm_dispatch_worker_unsupported', 'Wasm br_table steps not sampled: in a worker'],
  ['native_js_invocation_site_3_compiled_before_arming', 'Tracked calls not recorded: site 3 compiled too early'],
  ['native_wasm_execution_module_unresolved', 'Wasm run results not kept: module unknown'],
  ['native_guest_module_mismatch', 'Wasm guest steps not kept: not the one tracked'],
  // The browser stores these, without the step they ran under.
  ['native_guest_parent_unresolved', 'Wasm guest steps recorded without a link'],
  ['native_guest_host_parent_lost', 'Wasm guest steps recorded without a link'],
  ['native_guest_host_parent_budget', 'Wasm guest steps recorded without a link'],
  ['native_script_cookie_reads_unwritten', 'Cookie reads not counted: page ended first'],
  ['native_vm_step_counts_unwritten', 'Left out VM steps not counted: page ended first'],
  ['native_gap_reasons_unwritten', 'Reasons for gaps not written: page ended first'],
  ['native_js_dispatch_new_reason', 'JavaScript dispatch steps not kept']]) {
  const words = api.namedGapReason({reason, count: 1n});
  assert.deepEqual([words.token, words.label], [reason, label]);
  assert.match(words.meaning, /^[A-Z].*\.$/, reason);
}
assert.equal('label' in api.namedGapReason({reason: 'native_canvas_example', count: 1n}), false, 'a reason of a stream this page does not name keeps its own words');
// Every budget the backend reads as a filled sampling limit (filled_window in
// session_summary/meanings.rs) is one here, and so are the budgets of earlier
// builds for tracked calls. A run result past its limit keeps no place.
{
  const limits = ['native_wasm_execution_budget_incomplete', 'native_wasm_dispatch_site_budget_incomplete',
    'native_js_invocation_budget_incomplete', 'native_js_invocation_site_budget_incomplete', 'native_js_invocation_request_budget_incomplete'];
  const classes = api.captureGapClasses({namedGaps: limits.map(reason => ({category: 'vm', reason, count: 3n}))});
  assert.deepEqual(Array.from(classes, entry => [entry.key, entry.tone, entry.count]), [['budget:vm', 'limit', 15n]]);
  assert.match(classes[0].detail, /Every Wasm record keeps them all/);
  assert.deepEqual({...chips.reason(limits[0])}, {label: 'Wasm run results skipped: limit per second', kind: 'limit',
    meaning: 'The page ran more of these in a second than this session samples. Every one up to the limit is exact. After it, nothing is kept of them. The next second samples again.'});
  assert.match(chips.reason(limits[1]).meaning, /only where they ran is kept/);
}
console.log('PASS named vm sampling budgets are scoped capture limits, not queue drops or Traffic/Fingerprinting loss');

// Module backlog markers (#561). Builds through v0.6.0 named each refused
// record, a reported loss counted in records. From the next paired Brave build
// each stream names a sample window once and a guest adapter a configuration
// once, so those counts are neither records nor called lost.
{
  const legacy = [budgetGap(1, 'native_wasm_module_backlog'), budgetGap(2, 'native_wasm_module_backlog')];
  const windows = [budgetGap(3, 'native_wasm_dispatch_module_backlog'), budgetGap(4, 'native_wasm_dispatch_module_backlog'),
    budgetGap(5, 'native_wasm_indirect_module_backlog'), budgetGap(6, 'native_wasm_execution_module_backlog'),
    budgetGap(7, 'native_guest_module_backlog')];
  const classes = api.captureGapClasses({namedGaps: api.namedGapsFromEvents([...legacy, ...windows])});
  assert.deepEqual(Array.from(classes, entry => [entry.key, entry.tone, api.captureGapClassChip(entry).text]),
    [['lost:vm', 'loss', '2 VM records lost'], ['backlog:vm', 'loss', 'VM steps not sent 5 times']]);
  const backlog = api.captureGapClassChip(classes[1]);
  assert.equal(backlog.breakdown.title, 'VM steps not sent');
  assert.match(backlog.breakdown.detail, /how often that happened, not how many steps are missing/);
  assert.deepEqual(Array.from(backlog.breakdown.reasons, entry => [entry.token, entry.count]),
    [['native_wasm_dispatch_module_backlog', 2n], ['native_wasm_indirect_module_backlog', 1n],
      ['native_wasm_execution_module_backlog', 1n], ['native_guest_module_backlog', 1n]]);
  const only = api.captureGapStatusChip(api.captureGapClasses({namedGaps: api.namedGapsFromEvents(windows)}));
  assert.equal(only.text, 'VM steps not sent 5 times', 'per-window backlog markers are not called lost records');
  const shortage = 'The browser was still copying out earlier Wasm modules, so these were not sent.';
  const places = 'Each count is one second of sampling, not one step. Only where they ran is kept, up to a limit, then how many.';
  for (const [reason, subject, unit] of [['native_wasm_dispatch_module_backlog', 'Wasm br_table steps', places],
    ['native_wasm_indirect_module_backlog', 'Wasm call_indirect steps', places],
    ['native_wasm_execution_module_backlog', 'Wasm run results', 'Each count is one second of sampling, not one result, and nothing else is kept of them.'],
    ['native_guest_module_backlog', 'Wasm guest steps', 'Each count is one guest adapter setup, not one step.'],
    ['native_wasm_module_backlog', 'Wasm records', 'Each count is one record.']])
    assert.deepEqual({...chips.reason(reason)}, {label: `${subject} not sent: modules still copying`, kind: 'loss', meaning: `${shortage} ${unit}`});
}
console.log('PASS module backlog markers: v0.6.0 records stay a reported loss, per-window and per-configuration reasons are their own class with their unit');

// The Flow timeline says the same words in one sentence (namedGapSentence), and
// what a skipped step's record leaves: its place, or only how many.
{
  const flowSource = await readFile(new URL('../apps/research-ui/flow_timeline.js', import.meta.url), 'utf8');
  const flow = runInNewContext(`${flowSource};({flowGapNames, flowGapNotes, flowGapMarkText, flowGapSummary})`, context);
  assert.equal(flow.flowGapMarkText({reason: 'native_guest_module_backlog'}),
    `${chips.reason('native_guest_module_backlog').meaning} · native_guest_module_backlog`);
  assert.equal(flow.flowGapMarkText({kind: 'br_table', function_index: 9, offset: 16777216}), 'A skipped br_table step at func 9 +0x1000000');
  assert.equal(flow.flowGapMarkText({kind: 'call_indirect', omitted: 3}), 'At least 3 call_indirect steps skipped');
  const tally = () => ({identities: 0, omitted: 0, undecoded: 0});
  const named = [{reason: 'native_wasm_dispatch_module_backlog', count: 2}, {reason: 'native_wasm_dispatch_module_unbound', count: 631},
    {reason: 'native_wasm_indirect_document_unavailable', count: 1}, {reason: 'native_js_invocation_ids_exhausted', count: 1}];
  const summary = {lost: 3, excluded: 0, dropped: 0n, policy: new Set(), named, overflow: {br_table: {...tally(), identities: 1}, call_indirect: tally()}};
  assert.deepEqual(Array.from(flow.flowGapNotes(summary)), ['Wasm br_table steps not sent 2 times (modules still copying)',
    '631 Wasm br_table steps not kept (module unknown)', '1 Wasm call_indirect step not kept (page already gone)',
    '1 tracked call not recorded (no numbers left)', '1 br_table step skipped (with the place they ran)']);
  assert.equal(flow.flowGapNames(summary), 'native_wasm_dispatch_module_backlog ×2, native_wasm_dispatch_module_unbound ×631, ' +
    'native_wasm_indirect_document_unavailable ×1, native_js_invocation_ids_exhausted ×1');
  // What the session's own policy left out is counted apart, with the overflow records it explains.
  const owner = {gaps: [{reason: 'native_wasm_dispatch_filtered', weight: 0n}, {reason: 'native_wasm_indirect_filtered', weight: 0n},
    {reason: 'native_wasm_indirect_budget_incomplete', weight: 0n}],
  overflow: [{kind: 'br_table', function_index: 4, offset: 9}, {kind: 'call_indirect', function_index: 5, offset: 9},
    // Two counts of one window, and one of the next.
    {kind: 'call_indirect', omitted: 500, window: '1000'}, {kind: 'call_indirect', omitted: 3, window: '1000'}, {kind: 'call_indirect', omitted: 7, window: '9000'}]};
  const mixed = flow.flowGapSummary(owner);
  assert.deepEqual([mixed.excluded, mixed.lost, {...mixed.streams}], [3, 5, {calls: false, requests: false, br_table: false, call_indirect: true}]);
  assert.deepEqual(Array.from(flow.flowGapNotes(mixed)).slice(-2), ['1 br_table step left out by your filter (with the place they ran)',
    'at least 508 call_indirect steps skipped (1 with the place they ran)']);
}
console.log('PASS Flow timeline gap sentences say what was skipped, lost or filtered, how often or how many, and keep each reason name');

// Named markers are listed beside queue_drops, which holds no part of them.
api.acceptEventWindow({...liveResponse, queue_drops: '3', named_gaps: [...liveResponse.named_gaps,
  {category: 'vm', reason: 'native_wasm_dispatch_transport_unavailable', count: '2'}]});
assert.equal(api.shownQueueDrops(), 3n);
{
  const chip = statusChip();
  assert.equal(chip.text, '5 gaps · some steps skipped', 'The total is lost evidence; a filled sampling budget is not');
  assert.equal(chip.tone, 'loss');
  assert.deepEqual(Array.from(chip.breakdown.rows, row => [row.label, row.count]),
    [['Records dropped', 3n], ['VM records lost', 2n], ['VM steps skipped', 2n]]);
  assert.equal(chip.breakdown.note, 'The total counts what was lost. Skipped steps are listed but not added to it.',
    'No record number is missing, so nothing overlaps');
  assert.equal(chip.breakdown.rows[2].detail, 'The page ran more steps than this session samples, so some are missing. Those shown are exact. The count is how often a limit was reached, not how many steps are missing. A session started with Every Wasm record keeps them all.');
  assert.deepEqual(Array.from(chip.breakdown.rows[1].reasons, entry => [entry.token, entry.count]), [['native_wasm_dispatch_transport_unavailable', 2n]]);
}
api.renderNetworkNotice();
assert.deepEqual([notice().lead, notice().chips], ['Incomplete capture', ['3 records dropped']]);
// Saturated totals stay lower bounds.
api.acceptEventWindow({...liveResponse, queue_drops: '18446744073709551615', queue_drops_saturated: true});
api.renderNetworkNotice();
assert.deepEqual(notice().chips, [`≥${n(18446744073709551615n)} records dropped`]);
console.log('PASS numeric queue drops, named losses and saturation stay separate and visible');

// A response without named_gaps still separates the named markers it can see.
api.acceptEventWindow({count: 2, events: liveBudgets, sequence_gaps: '0', queue_drops: '0'});
assert.equal(state.namedGaps, null);
assert.equal(api.countReportedQueueDrops(liveBudgets), 0n);
assert.equal(api.shownNamedGaps().length, 2);
assert.equal(api.shownQueueDrops(), 0n);
state.queueDrops = null;
assert.equal(api.countReportedQueueDrops([...liveBudgets, gap]), 280n);
assert.equal(api.namedGapsFromEvents([liveBudgets[0], liveBudgets[0], gap]).map(entry => `${entry.category}:${entry.reason}:${entry.count}`).join(),
  'vm:native_wasm_dispatch_budget_incomplete:2');
for (const payload of ['', '0', '7', 'Native_gap', 'native-gap', '1native', '_native', 'native gap', '<b>gap</b>']) {
  assert.equal(api.namedGapsFromEvents([budgetGap(1, payload)]).length, 0, payload);
}
assert.equal(api.namedGapsFromEvents([{...liveBudgets[0], payload_truncated: true}]).length, 0, 'a truncated reason is not named');
console.log('PASS legacy summaries separate visible named markers; counts and malformed text stay queue drops');

// A limit belongs to the surface that shows its category.
Object.assign(state, {events: [], namedGaps: [{category: 'network', reason: 'native_network_example_unavailable', count: 1n},
  {category: 'canvas', reason: 'native_canvas_example_unavailable', count: 1n},
  {category: 'vm', reason: 'native_js_dispatch_budget_incomplete', count: 1n}], queueDrops: 0n, queueDropsSaturated: false});
api.renderNetworkNotice();
assert.deepEqual([notice().lead, notice().chips], ['Incomplete capture', ['1 network record lost']]);
{
  const lost = elements.networkNotice.querySelector('.ev-chip[data-key="lost:network"]');
  lost.click();
  const panel = document.getElementById(lost.getAttribute('aria-controls'));
  assert.match(panel.textContent, /native_network_example_unavailable/, 'The raw reason token stays readable');
  lost.click();
}
const canvasOnly = api.namedGapsIn(api.shownNamedGaps(), api.fingerprintSignalCategories);
assert.equal(api.fingerprintCoverageNotice(0n, api.shownQueueDrops(), 'the stored capture', canvasOnly),
  'Some fingerprint activity may be missing: 1 canvas record lost in the stored capture. The status bar says why.');
console.log('PASS named limits mark only Traffic, Fingerprinting or VM coverage for their own category');

for (const named_gaps of [
  [{category: 'vm', reason: 'native_wasm_dispatch_budget_incomplete', count: '0'}],
  [{category: 'vm', reason: 'native_wasm_dispatch_budget_incomplete', count: '01'}],
  [{category: 'vm', reason: 'Native_reason', count: '1'}],
  [{category: 'VM', reason: 'native_reason', count: '1'}],
  [{category: 'vm', reason: 'native_reason', count: '1', note: 'x'}],
  [{category: 'vm', reason: 'native_reason', count: '1'}, {category: 'vm', reason: 'native_reason', count: '1'}],
  {category: 'vm', reason: 'native_reason', count: '1'}
]) assert.equal(api.isBrokerResponse({...liveResponse, named_gaps}), false, JSON.stringify(named_gaps).slice(0, 80));
assert.equal(api.isBrokerResponse({...liveResponse, queue_drops: '0',
  named_gaps: [{category: 'vm', reason: 'native_reason', count: '3'}]}), true, 'a named gap is no part of the drops');
// Every pair is listed, however many producers name a reason.
const manyPairs = Array.from({length: 300}, (_, index) => ({category: 'vm', reason: `native_reason_${index}`, count: '1'}));
assert.equal(api.isBrokerResponse({...liveResponse, queue_drops: '0', named_gaps: manyPairs}), true);
api.acceptEventWindow({...liveResponse, queue_drops: '0', named_gaps: manyPairs});
assert.equal(api.shownNamedGaps().length, 300);
assert.equal(api.namedGapsFromEvents(manyPairs.map((pair, index) => ({...liveBudgets[0], sequence_number: String(index + 1),
  payload: Buffer.from(pair.reason).toString('hex'), payload_size: pair.reason.length}))).length, 300);
console.log('PASS named gap summaries are strict, unique, complete and apart from queue_drops');

// protocol/broker-refusal-v1.md: the broker's record in place of one it
// refused. Reason 5 (reserved) keeps the refused record's place; reason 1
// (protocol version) is on the broker's own stream, process 4294967295.
const refusal = (sequence, reason, category = 'canvas') => {
  const payload = Buffer.alloc(128);
  const broker = reason <= 3;
  const raw = {canvas: 1, webgl: 2, network: 9}[category] ?? 999;
  payload.writeUInt16LE(1, 0); payload.writeUInt16LE(128, 2); payload.writeUInt16LE(reason, 4);
  payload.writeUInt16LE(broker ? 2 : 1, 6); payload.writeUInt16LE(reason === 1 ? 2 : 3, 8);
  payload.writeUInt16LE(144, 10); payload.writeUInt16LE(reason === 6 ? 999 : raw, 12); payload.writeUInt16LE(1, 14);
  payload.writeBigUInt64LE(77n, 24); payload.writeBigUInt64LE(BigInt(sequence), 32);
  payload.writeBigUInt64LE(BigInt(sequence) * 10n, 40); payload.writeUInt32LE(7, 48); payload.writeUInt32LE(1, 52);
  return {...request(sequence, 'broker_refusal'), session_id: '1', category: reason === 6 ? 'unknown' : category,
    request_id: '0', tab_id: broker ? 0 : 1, resource_type: 0, payload_truncated: false,
    process_id: broker ? 4294967295 : 7, thread_id: broker ? 0 : 1, sequence_number: broker ? '1' : String(sequence),
    monotonic_time_ns: broker ? '77' : String(sequence * 10), navigation_id: broker ? '0' : '1', frame_id: broker ? '0' : '1',
    payload: payload.toString('hex'), payload_size: 128};
};
const placed = refusal(2, 5);
assert.equal(api.isBrokerEvent(placed), true, 'a refusal in its place is a broker event');
const decoded = api.decodeBrokerRefusal(placed);
assert.equal(decoded.reason, 'reserved');
assert.equal(decoded.identity, 'refused');
assert.equal(decoded.refused.sequence_number, '2');
assert.equal(decoded.received_monotonic_time_ns, '77');
const own = refusal(5, 1);
assert.equal(api.decodeBrokerRefusal(own)?.identity, 'broker', 'an envelope refusal is on the broker stream');
assert.equal(api.decodeBrokerRefusal(refusal(6, 6))?.reason, 'category');
assert.equal(api.isBrokerEvent(refusal(6, 6)), true, 'only a refusal files under the unknown category');
assert.equal(api.isBrokerEvent({...canvas(1), category: 'unknown'}), false);
for (const [name, broken] of [
  ['a header sequence other than the refused one', {...placed, sequence_number: '3'}],
  ['a category other than the refused one', {...placed, category: 'webgl'}],
  ['network fields', {...placed, status_code: 200}],
  ['a short payload', {...placed, payload: placed.payload.slice(2), payload_size: 127}],
  ['a broker stream thread', {...own, thread_id: 4}],
  ['a trailing payload byte', {...placed, payload: `${placed.payload.slice(0, 254)}01`}],
  ['a reason the fields disagree with', {...placed, payload: `${placed.payload.slice(0, 8)}0100${placed.payload.slice(12)}`}]
]) {
  assert.equal(api.decodeBrokerRefusal(broken), null, name);
  assert.equal(api.isBrokerEvent(broken), false, name);
}
// protocol/capture-completeness-v1.md: the browser's end record of one stream
// is an ordinary runtime record, so a store that holds one is not malformed.
{
  const end = {...request(9, 'capture_stream_end'), category: 'runtime', request_id: '0', resource_type: 0,
    payload_truncated: false, payload: '00'.repeat(64), payload_size: 64};
  assert.equal(api.isBrokerEvent(end), true, 'a stream end record is a known type');
  assert.equal(api.isBrokerEvent({...end, type: 'capture_stream_ends'}), false);
}
const refusals = [{category: 'canvas', reason: 'reserved', count: '2'}, {category: 'canvas', reason: 'protocol_version', count: '1'}];
const refusedResponse = {...liveResponse, events: [placed, own], count: 2, named_gaps: [], queue_drops: '0', broker_refusals: refusals};
assert.equal(api.isBrokerResponse(refusedResponse), true);
for (const broker_refusals of [
  [{category: 'canvas', reason: 'reserved', count: '0'}],
  [{category: 'canvas', reason: 'unlisted', count: '1'}],
  [{category: 'Canvas', reason: 'reserved', count: '1'}],
  [{category: 'canvas', reason: 'reserved', count: 1}],
  [refusals[0], refusals[0]],
  {category: 'canvas', reason: 'reserved', count: '1'}
]) assert.equal(api.isBrokerResponse({...refusedResponse, broker_refusals}), false, JSON.stringify(broker_refusals));
Object.assign(state, {events: [placed, own], requests: []});
api.acceptEventWindow(refusedResponse);
assert.equal(api.shownBrokerRefusals().map(entry => `${entry.reason}:${entry.count}`).join(), 'reserved:2,protocol_version:1');
// The status bar's gap chip counts them as a loss of their category, and
// its panel lists each reason as a chip with its own meaning.
{
  const chip = statusChip();
  assert.equal(chip.text, '3 canvas records refused');
  assert.equal(chip.name, '3 canvas records refused in the stored capture');
  assert.equal(chip.tone, 'loss');
  assert.equal(chip.breakdown.title, 'Canvas records refused');
  assert.equal(chip.breakdown.reasons.map(entry => `${entry.token}:${entry.count}:${entry.label}`).join(),
    'reserved:2:Reserved bytes,protocol_version:1:Protocol version');
  const bar = document.createElement('div');
  document.body.append(bar);
  chips.renderChips(bar, [chip]);
  const button = bar.querySelector('.ev-chip[data-key="gaps"]');
  assert.equal(button.dataset.tone, 'loss');
  button.click();
  const reasons = [...document.getElementById(button.getAttribute('aria-controls')).querySelectorAll('.ev-reason')];
  assert.equal(reasons.map(reason => `${reason.dataset.reason}:${reason.dataset.kind}:${reason.querySelector('.ev-reason-label').textContent}`).join(),
    'reserved:loss:Reserved bytes,protocol_version:loss:Protocol version');
  assert.equal(document.getElementById(reasons[0].getAttribute('aria-describedby')).textContent,
    'A reserved header field or record byte was not zero. Click to copy reserved.');
  assert.equal(chips.reason('reserved').meaning, '', 'a refusal reason adds no glossary entry another reason could inherit');
  bar.remove();
}
// A limit class never outranks a loss: refusals are listed before it, and one
// lost record beside limits reads as one gap.
{
  const mixed = api.captureGapStatusChip(api.captureGapClasses({namedGaps: [{category: 'vm', reason: 'native_guest_sample_limit', count: 9n}],
    brokerRefusals: [{category: 'canvas', reason: 'reserved', count: 1n}]}));
  assert.equal(mixed.text, '1 gap · some steps skipped');
  assert.deepEqual(Array.from(mixed.breakdown.rows, row => `${row.label}:${row.count}:${row.tone}`),
    ['Canvas records refused:1:loss', 'VM steps skipped:9:limit']);
  assert.doesNotMatch(mixed.breakdown.rows[1].detail, /Every Wasm record/, 'the guest adapter sets its own sample limit');
}
// The browser names each record it refused past its own limit, so those count
// as lost beside a renderer's filled limit.
{
  const refused = ['native_wasm_dispatch_browser_budget_incomplete', 'native_wasm_indirect_browser_budget_incomplete',
    'native_wasm_dispatch_browser_function_budget_incomplete', 'native_wasm_indirect_browser_function_budget_incomplete',
    'native_wasm_indirect_browser_site_budget_incomplete', 'native_wasm_execution_browser_budget_incomplete',
    'native_guest_browser_sample_budget'];
  const mixed = api.captureGapStatusChip(api.captureGapClasses({namedGaps: [
    {category: 'vm', reason: 'native_wasm_dispatch_budget_incomplete', count: 40n},
    ...refused.map(reason => ({category: 'vm', reason, count: 2n}))]}));
  assert.equal(mixed.text, '14 gaps · some steps skipped');
  assert.equal(mixed.tone, 'loss');
  assert.deepEqual(Array.from(mixed.breakdown.rows, row => `${row.label}:${row.count}:${row.tone}`),
    ['VM records over the browser\'s limit:14:loss', 'VM steps skipped:40:limit']);
}
// With another class the chip totals both, a row each.
state.sequenceGaps = 1n;
{
  const chip = statusChip();
  assert.equal(chip.text, '4 gaps');
  assert.deepEqual(Array.from(chip.breakdown.rows, row => `${row.label}:${row.count}:${row.tone}`),
    ['Record numbers missing:1:loss', 'Canvas records refused:3:loss']);
}
state.sequenceGaps = 0n;
// The Traffic and VM notices show only the refusals of their categories.
state.brokerRefusals = [{category: 'canvas', reason: 'reserved', count: 2n}, {category: 'network', reason: 'network_class', count: 1n},
  {category: 'wasm', reason: 'typed_payload', count: 4n}];
assert.equal(Array.from(api.captureGapClasses({brokerRefusals: api.namedGapsIn(api.shownBrokerRefusals(), api.vmGapCategories)}),
  entry => api.captureGapClassChip(entry).text).join(), '4 Wasm records refused');
api.renderNetworkNotice();
assert(notice().chips.includes('1 network record refused'), notice().chips.join());
assert(!notice().chips.some(text => /canvas|wasm/i.test(text)), notice().chips.join());
assert.equal(statusChip().text, '7 gaps', 'the status bar counts every category');
api.acceptEventWindow({...refusedResponse, broker_refusals: undefined});
assert.equal(api.shownBrokerRefusals().map(entry => `${entry.category}:${entry.reason}:${entry.count}`).join(),
  'canvas:reserved:1,canvas:protocol_version:1', 'without the field the visible refusals are counted');
api.acceptEventWindow({...refusedResponse, broker_refusals: []});
assert.equal(statusChip(), null, 'no refusal, no chip');
assert.equal(api.fingerprintEventsFromEvents([placed, canvas(9)]).map(event => event.type).join(), 'api_call',
  'a refused canvas record is no canvas signal');
console.log('PASS broker refusals decode strictly, are counted as a loss in the status bar and notices, and stay out of Signals');
