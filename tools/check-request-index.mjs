// The backend request index (apps/origin-trace-backend/src/request_index.rs)
// must produce the rows, orders and search matches the shipped Traffic model
// produces from the same events. The Rust ignored test writes the golden.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {evidenceModelsSource} from './evidence-models-source.mjs';

const root = new URL('../', import.meta.url);
const path = process.env.REB_REQUEST_INDEX_GOLDEN;
assert(path && fs.existsSync(path), 'set REB_REQUEST_INDEX_GOLDEN to the golden the Rust test writes');
const golden = JSON.parse(fs.readFileSync(path, 'utf8'));
const load = (files, names) => new Function(`${files.map(file => fs.readFileSync(new URL(file, root), 'utf8')).join('\n')}\nreturn {${names}};`)();
const {requestsFromEvents} = new Function(`${evidenceModelsSource()}\nreturn {requestsFromEvents};`)();
const view = load(['apps/research-ui/count_text.js', 'apps/research-ui/evidence_models_chromium.js', 'apps/research-ui/request_stack.js', 'apps/research-ui/traffic_view.js', 'apps/research-ui/traffic_view_rows.js',
  'apps/research-ui/traffic_view_coverage.js', 'apps/research-ui/traffic_filter.js',
  'apps/research-ui/traffic_response.js', 'apps/research-ui/traffic_messages.js'], `trafficSortedRequests, trafficSearchRequests,
  trafficRequestDomain, trafficIndexRequest, trafficParseFilter, trafficApplyFilter, trafficBrowserInternal, trafficSizeCell, trafficWaterfall,
  trafficInitiatorFrame, trafficStatusCell, trafficHeadersLostText, trafficHeadersLostTotal, responseBodyCase, trafficWatchText, trafficTargetParts`);

const model = requestsFromEvents(golden.events, 'live');
// Tabs and the unresolved reason come from tab sets and links, as Traffic attaches them.
const {RebRequestTabs} = load(['apps/research-ui/request_tabs.js'], 'RebRequestTabs');
RebRequestTabs.attachRequestTabs(model, golden.events);
assert.equal(golden.rows.length, model.length, 'one index row per Traffic row');
assert(model.length >= 10, 'the fixture covers every row shape');
golden.rows.forEach((row, index) => {
  const expected = model[index], shown = view.trafficIndexRequest(row, 'live');
  for (const field of ['id', 'path', 'method', 'status', 'time', 'type', 'targetKind', 'hostOnly', 'failed', 'interrupted',
    'tabId', 'operation', 'targetMalformed', 'transferSize', 'resourceSize', 'fromCache', 'fromServiceWorker', 'memoryCache',
    'staticData', 'raceNetwork', 'endLost', 'mimeType', 'protocol', 'responseTimestamp', 'errorCode', 'loaderObserved', 'initiator', 'mainFrame',
    'tabReason', 'memoryCacheSource', 'watch', 'preflightFor', 'preflights', 'shields', 'blockedReason', 'unfollowedRedirect']) {
    assert.deepEqual(shown[field], expected[field], `${expected.id} ${field}`);
  }
  // Why the body is or is not retained, decided from the row's own records.
  assert.equal(row.response_body.case, view.responseBodyCase(expected), `${expected.id} body case`);
  assert.equal(view.responseBodyCase(shown), row.response_body.case, `${expected.id} index row carries its case`);
  if (expected.responseBody && !expected.responseBody.malformed) {
    assert.equal(row.response_body.artifact_id, expected.responseBody.artifactId === '0' ? null : expected.responseBody.artifactId,
      `${expected.id} body artifact`);
    assert.equal(row.response_body.record_sequence, expected.responseBody.sequenceNumber, `${expected.id} newest body record`);
  }
  assert.equal(row.response_body.snapshots_withheld, Boolean(expected.responseBody && !expected.responseBody.malformed &&
    expected.responseBody.snapshotsWithheld), `${expected.id} snapshots withheld`);
  // A newest record without bytes names the snapshot of the same response still retained.
  assert.equal(row.response_body.earlier_snapshot?.artifact_id ?? null, expected.responseBodyEarlier?.artifactId ?? null,
    `${expected.id} earlier snapshot`);
  // Traffic tries every snapshot newest first; the index names the first.
  const snapshots = expected.responseBodySnapshots ?? [];
  assert.equal(snapshots[0] ?? null, expected.responseBodyEarlier ?? null, `${expected.id} newest snapshot first`);
  snapshots.slice(1).forEach((item, at) => assert(BigInt(item.sequenceNumber) < BigInt(snapshots[at].sequenceNumber),
    `${expected.id} snapshots newest first`));
  for (const field of ['target', 'host', 'urlTruncated', 'targetLength']) {
    assert.deepEqual(shown[field], expected[field] ?? (field === 'urlTruncated' ? false : null), `${expected.id} ${field}`);
  }
  // Traffic selects a window row without a store read only when it holds every record the index counts.
  assert.equal(expected.events.length + expected.details.length, row.records, `${expected.id} records`);
  assert.equal(row.domain, view.trafficRequestDomain(expected), `${expected.id} domain`);
  assert.equal(row.browser_internal, view.trafficBrowserInternal(expected), `${expected.id} browser-internal`);
  const root = expected.events.find(event => event.type === 'request_started' && event.request_id !== '0') ??
    expected.events.find(event => event.type === 'request_initiated' && event.request_id !== '0') ??
    expected.events.find(event => event.request_id !== '0') ?? null;
  assert.deepEqual(row.root && [row.root.session_id, row.root.process_id, row.root.sequence_number],
    root && [root.session_id, root.process_id, root.sequence_number], `${expected.id} root event`);
});
const refusedRow = model.find(item => item.id === 'S1:R62:6');
assert.deepEqual(refusedRow.responseBodySnapshots.map(item => item.artifactId).join(), '89,85',
  'a refused end lists both snapshots of its response, newest first');
// A service worker's end that lost its start reads as such, never Pending; a
// race network row shows what the page received.
const shownRows = golden.rows.map(row => view.trafficIndexRequest(row, 'live'));
const lost = shownRows.find(row => row.endLost);
assert(lost && lost.status === 'incomplete' && view.trafficStatusCell(lost).text === 'End lost');
const raced = shownRows.find(row => row.raceNetwork);
assert(raced && raced.status === 'failed' && raced.fromServiceWorker && view.trafficStatusCell(raced).text === 'Failed');
assert.equal(shownRows.filter(row => row.endLost || row.raceNetwork).length, 4);
// A request the renderer refused says why, in both models, and never reads as
// one the network failed.
const refusals = shownRows.filter(row => row.blockedReason);
assert.deepEqual(refusals.map(row => row.blockedReason).sort(), ['csp', 'csp', 'other', 'too_many_sockets'], 'the golden holds two refused requests and two refused WebSockets');
for (const row of refusals) {
  assert.equal(view.trafficStatusCell(row).text, 'Blocked');
  assert.match(view.trafficStatusCell(row).title, row.socket ? /^Refused in the page: .+\. The browser was never asked\.$/
    : /^Blocked before it was sent: .+\. It never reached the network\.$/);
}
// A redirect that nothing followed is the answer of the request that got it,
// a service worker's as well as a server's.
const unfollowed = shownRows.filter(row => row.unfollowedRedirect);
const byWorker = unfollowed.filter(row => row.fromServiceWorker);
assert.deepEqual(byWorker.map(row => view.trafficStatusCell(row).title), [
  ...Array(3).fill('HTTP 302; its redirect was not followed.'),
  'HTTP 302; its redirect was refused: there were too many redirects · net::ERR_TOO_MANY_REDIRECTS (-310).',
  'HTTP 302; its redirect was not followed.']);
assert.deepEqual(unfollowed.filter(row => !row.fromServiceWorker).map(row => [row.method, view.trafficStatusCell(row).text, view.trafficStatusCell(row).title]), [
  ['POST', '302', 'HTTP 302; its redirect to http://b.test/end was not followed.'],
  ['GET', '301', 'HTTP 301; its redirect to http://b.test/third was not followed.'],
  ['GET', '302', 'HTTP 302; Shields blocked its redirect to http://b.test/tracker.js.'],
  ['GET', '303', 'HTTP 303; its redirect to chrome://settings was refused: the redirect was not safe · net::ERR_UNSAFE_REDIRECT (-311).'],
  ['GET', '307', 'HTTP 307; its redirect was refused: there were too many redirects · net::ERR_TOO_MANY_REDIRECTS (-310).'],
  ['GET', '302', 'HTTP 302; its redirect to http://b.test/over was not followed.'],
  ['GET', '302', 'HTTP 302; its redirect to http://b.test/kept was not followed.'],
  ['GET', '302', 'HTTP 302; its redirect to myapp:open?a=1 was not followed.'],
  ['GET', '302', 'HTTP 302; its redirect to unknown:open?a=1 was not followed.']]);
// What the index says was lost of a row reads in the words of the interface.
const lossy = shownRows.filter(row => row.headersLost.length);
assert(lossy.length >= 2, 'the golden holds rows that lost headers');
for (const row of lossy) {
  assert.match(view.trafficHeadersLostText(row), /^Not recorded: /);
  assert.doesNotMatch(view.trafficHeadersLostText(row), /_|undefined/, `${row.id}: every part and reason has words`);
}
// What a service worker answered is the row's response and body, although the
// network attempt that raced it was answered later.
const answered = model.filter(row => row.fromServiceWorker && row.responseStarted);
assert.deepEqual(answered.filter(row => row.path.startsWith('made.test')).map(row => [row.mimeType, row.responseBody?.artifactId ?? null, row.raceNetwork]),
  [['application/json', '601', false], ['text/javascript', null, false], ['text/plain', null, false], ['text/plain', '602', true]],
  'a worker\'s answer decides its row');
// A watched request names its rule and its first match record, from the backend's decode.
const watched = shownRows.filter(row => row.watch);
const matches = golden.events.filter(event => event.type === 'request_watch_match');
assert(matches.length === 2 && matches[0].debugger_observation.detail.rule === 3 && matches[1].debugger_observation.detail.rule === 5,
  'the golden holds two matches of one request');
assert(watched.length === 1 && watched[0].watch.rule === 3 && watched[0].watch.methodMatched === true &&
  watched[0].watch.sequenceNumber === matches[0].sequence_number, 'one watched row, with its first match');
// Without the decode (the polling window carries none) the same match is
// named, with no rule; Traffic then takes the rule from the index row.
const bare = requestsFromEvents(golden.events.map(({debugger_observation, ...event}) => event), 'live')
  .find(row => row.id === watched[0].id);
assert.deepEqual({...bare.watch}, {...watched[0].watch, rule: null, methodMatched: null, ruleRead: false}, 'an undecoded match names the same record');
assert.match(view.trafficWatchText(bare.watch), /not read here/, 'an undecoded rule reads as not read here');
assert.match(view.trafficWatchText({...bare.watch, ruleRead: true}), /names no rule it could decode/, 'a refused record names no rule');
// A WebSocket the browser opened, one that was lost and one the page refused
// are rows of one type, and an end without a byte is known, not unknown. So are
// three whose start was lost, which what a connection says of itself tells.
const sockets = shownRows.filter(row => row.type === 'socket');
assert.deepEqual(sockets.map(row => [row.failed, row.transferSize]), [[true, 0], [false, 120], [true, 0], [true, 0],
  [false, null], [false, null], [false, 0]], 'seven WebSockets');
// An MHTML archive reuse has no HTTP status, yet it finished: never No loader.
const archive = shownRows.find(row => row.memoryCache && row.status === 'finished');
const archiveCell = archive && view.trafficStatusCell(archive);
assert(archiveCell && archiveCell.text === 'Finished' && archiveCell.title.startsWith('No HTTP status: archive resource') &&
  archive.time !== 'pending', 'an archive reuse reads Finished with no HTTP status');
// Every body case the fixture holds, and a reuse naming the request whose
// response it reused, which the index answers with that request's body.
const cases = new Set(golden.rows.map(row => row.response_body.case));
for (const kind of ['captured', 'not_modified', 'malformed', 'redirected', 'cancelled_before_response', 'service_worker',
  'memory_cache', 'failed_before_response', 'renderer_answered', 'pending', 'end_lost', 'no_record', 'partial',
  'captured_truncated', 'aborted', 'cancelled', 'empty', 'no_response', 'not_captured_session_budget', 'source_artifact', 'preflight', 'blocked_by_orb', 'websocket', 'unobserved']) {
  assert(cases.has(kind), `the fixture has a ${kind} row`);
}
// The browser says which answers it keeps as a script or a module; both models
// ask for the same types.
const quoted = (file, start, end) => {
  const source = fs.readFileSync(new URL(file, root), 'utf8'), from = source.indexOf(start);
  assert(from >= 0, `${file} has ${start}`);
  return [...source.slice(from, source.indexOf(end, from)).matchAll(/["']((?:application|text)\/[^"']+)["']/g)].map(match => match[1]).sort();
};
const keptTypes = quoted('browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_artifact_capture_sink.cc',
  'bool IsJavaScriptMimeType', 'return NativeArtifactKind::kUnknown;');
assert(keptTypes.length > 10 && keptTypes.includes('application/wasm'));
assert.deepEqual(quoted('apps/research-ui/traffic_response.js', 'const TRAFFIC_SOURCE_TYPES', ']);'), keptTypes, 'Traffic keeps to the browser\'s types');
assert.deepEqual(quoted('apps/origin-trace-backend/src/request_index/records.rs', 'fn source_mime', '\n}'), keptTypes, 'the index keeps to the browser\'s types');
const named = golden.rows.find(row => row.memory_cache_source);
assert(named && named.memory_cache_source.found && named.memory_cache_source.response_body.case === 'captured' &&
  named.memory_cache_source.response_body.artifact_id === '78' && named.memory_cache_source.response_body.partial_index === 0,
'a reuse names its source row and that row\'s ended body, not its snapshot');
assert.equal(golden.rows.find(row => row.id === named.memory_cache_source.id)?.response_body.case, 'captured');
// A redirect that then fails, is cancelled or stays open reads as that, in both models.
const byId = new Map(golden.rows.map(row => [row.id, row.response_body.case]));
for (const [id, kind] of [['S1:R62:9', 'failed_before_response'], ['S1:R62:10', 'cancelled_before_response'],
  ['S1:R62:11', 'pending'], ['S1:R62:8', 'not_modified'], ['S1:R61:25', 'redirected']]) {
  assert.equal(byId.get(id), kind, `${id} after a redirect`);
}
assert(golden.rows.some(row => row.response_body.earlier_snapshot?.artifact_id === '89'), 'a refused end keeps its newest snapshot');
assert(golden.rows.some(row => row.response_body.snapshots_withheld), 'the fixture has a body whose snapshots were withheld');
// The fixture's names sort differently in a language's order, so equal orders say both follow the contract's.
const namesShown = view.trafficSortedRequests(model.filter(request => view.trafficRequestDomain(request) === 'names.example.test'), 'name').map(request => view.trafficTargetParts(request).name);
assert.equal(namesShown.join(' '), '10.js 9.js a-b.js a.js a_b.js AB.js Ab.js ab.js B.js b.js z.js é.js ｚ.js 🙂.js', 'names by code point, folded first');
for (const [sort, orders] of Object.entries(golden.orders)) {
  for (const [direction, sign] of [['asc', 1], ['desc', -1]]) {
    assert.deepEqual(orders[direction], view.trafficSortedRequests(model, sort, sign).map(request => request.id), `${sort} ${direction}`);
  }
}
for (const [needle, ids] of Object.entries(golden.searches)) {
  assert.deepEqual(ids, [...view.trafficSearchRequests(model, needle).matches.keys()], `search ${needle}`);
}
for (const [raw, expected] of Object.entries(golden.filters)) {
  const query = new URLSearchParams(raw), filter = view.trafficParseFilter(query.get('q') ?? '');
  const flags = {failed: query.has('failed'), invert: query.has('invert'), hideInternal: query.has('hide_internal'), thirdParty: query.has('third_party')};
  const range = query.has('from_ns') || query.has('to_ns')
    ? {from: BigInt(query.get('from_ns') ?? 0), to: BigInt(query.get('to_ns') ?? '18446744073709551615')} : null;
  const result = view.trafficApplyFilter(model, view.trafficSearchRequests(model, filter.text).matches, filter, {flags, range});
  assert.deepEqual([...result.matches.keys()], expected.ids, `filter ${raw}`);
  assert.deepEqual(result.sizes, expected.sizes, `filter ${raw} sizes`);
  assert.equal(result.hiddenInternal, expected.hidden_internal, `filter ${raw} hidden`);
  // The footer's count is of the rows that are marked, whichever side counts them.
  const parts = total => ({...total, parts: total.parts.map(({part, reason, requests}) => `${part} ${reason} ${requests}`).sort()});
  assert.deepEqual(parts(expected.headers_lost), parts(view.trafficHeadersLostTotal(shownRows.filter(row => expected.ids.includes(row.id)))),
    `filter ${raw} lost headers`);
  assert.deepEqual([result.timeline.first?.toString() ?? null, result.timeline.last?.toString() ?? null, result.timeline.buckets],
    [expected.timeline.first_time_ns, expected.timeline.last_time_ns, expected.timeline.buckets], `filter ${raw} timeline`);
}
// Size and the waterfall come from the recorded lengths and timestamps.
const timeline = golden.filters['hide_internal=1'].timeline;
const scale = {start: BigInt(timeline.first_time_ns), end: BigInt(timeline.last_time_ns)};
let measured = 0;
golden.rows.forEach(row => {
  const shown = view.trafficIndexRequest(row, 'live'), records = golden.events.filter(event => model.find(request => request.id === row.id).events.includes(event));
  const terminal = records.filter(event => ['request_completed', 'request_failed', 'response_completed'].includes(event.type)).at(-1);
  if (shown.socket) {
    // A WebSocket's size is what its messages held, not the bytes of its handshake.
    assert.match(view.trafficSizeCell(shown).title, /^Received: 0 messages, 0 bytes\.\nSent: 0 messages, 0 bytes\.$/, `${row.id} messages`);
  } else if (terminal && BigInt(terminal.encoded_data_length) >= 0n && shown.transferSize !== null && !shown.fromCache && !shown.fromServiceWorker) {
    assert.match(view.trafficSizeCell(shown).title, new RegExp(`Transferred: ${Number(terminal.encoded_data_length).toLocaleString('en-US')} byte`), `${row.id} transferred`);
    assert.match(view.trafficSizeCell(shown).title, new RegExp(`Resource: ${Number(terminal.decoded_body_length).toLocaleString('en-US')} byte`), `${row.id} resource`);
    measured += 1;
  }
  const times = records.map(event => BigInt(event.monotonic_time_ns)), span = Number(scale.end - scale.start);
  const first = times.reduce((a, b) => a < b ? a : b), last = times.reduce((a, b) => a > b ? a : b);
  const response = records.find(event => event.type === 'response_started');
  const bar = view.trafficWaterfall(shown, scale);
  const percent = value => Number(value - scale.start) * 100 / span;
  assert(Math.abs(bar.left - percent(first)) < 1e-9, `${row.id} waterfall start`);
  if (shown.time !== 'pending') assert(Math.abs(bar.left + bar.width - percent(last)) < 1e-9, `${row.id} waterfall end`);
  if (response) assert(Math.abs(bar.left + bar.wait - percent(BigInt(response.monotonic_time_ns))) < 1e-9, `${row.id} response start`);
});
assert(measured >= 3, 'the fixture records completion lengths');
// The page of each tab, named from the loaded rows as from the index.
assert.deepEqual(golden.pages, golden.pages.map(([tab]) => [tab, RebRequestTabs.tabPage(model.filter(row => row.tabIds.includes(tab)))]));
assert(golden.pages.length >= 3 && golden.rows.some(row => row.transfer_size === null && row.resource_size > 0),
  'the fixture has tabs that saved files and a stopped request whose bytes are known');
// The index resolves a script start's innermost frame; the column names it file:line.
const scripted = view.trafficIndexRequest({...golden.rows[0], initiator: 'script', initiator_frame: {status: 'resolved', artifact_id: '21',
  url: 'https://app.test/static/a.js?v=2', line: 3, column: 7, function_name: 'load'}}, 'live');
assert.deepEqual(view.trafficInitiatorFrame(scripted), {label: 'a.js:3', title: 'https://app.test/static/a.js?v=2:3:7 in load. The Initiator tab shows the call stack.'});
assert.equal(view.trafficInitiatorFrame({...scripted, initiatorFrame: {status: 'unresolved', reason: 'source_not_retained'}}), null);
console.log(`PASS request index: ${model.length} rows, ${Object.keys(golden.orders).length} sorts, ${Object.keys(golden.searches).length} searches and ${Object.keys(golden.filters).length} filters match the shipped Traffic model; Size and waterfall follow the recorded lengths and timestamps; a resolved initiator frame reads file:line`);
