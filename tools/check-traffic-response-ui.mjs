// The shipped Response and Preview tabs (apps/research-ui/traffic_response.js)
// against decoded response_body records in a DOM model: capture states and
// every reason a body is missing, a memory-cache reuse shown with the bytes of
// the request it names, a service worker's own fetches of the same URL, the
// artifact join, whole-body reads with progress, Cancel and Read the body,
// checked by size and SHA-256, hex paged by window to the end of the body,
// pretty print through the shared Oxc or in-page layout with raw ranges, wrap,
// Find with an exact count over the whole text or every hex row, copy, a JSON
// tree, a signature-checked image, and captured markup inserted as text. Not
// rendered QA.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {createRequire} from 'node:module';
import {runInContext, createContext} from 'node:vm';
import {setImmediate as nextTurn} from 'node:timers/promises';

const require = createRequire(import.meta.url);
const {parseHTML} = require('./ui-startup-deps/node_modules/linkedom');
const ui = name => readFile(new URL(`../apps/research-ui/${name}`, import.meta.url), 'utf8');
const sourceSyntax = (await Promise.all(['source_syntax.js', 'source_syntax_mapping.js', 'source_syntax_pretty.js', 'source_syntax_tokens.js', 'source_syntax_highlight.js'].map(ui))).join('\n');
const {window, document} = parseHTML('<!doctype html><div id="panel"></div>');
const reads = [], copied = [];
const blobs = new Map();
// Artifacts whose read the test holds open: each delivers one chunk per pull it allows.
const held = new Map();
const state = {artifacts: [], events: [], content: true};
let pendingDigests = 0;
const countedCrypto = {subtle: {digest: (...args) => {
  pendingDigests += 1;
  return globalThis.crypto.subtle.digest(...args).finally(() => {pendingDigests -= 1;});
}}};
const context = createContext({
  window, document, location: {protocol: 'http:'}, console, TextDecoder, TextEncoder, Uint8Array, AbortController, Date,
  setTimeout, clearTimeout, crypto: countedCrypto, btoa, Response, Promise, AbortSignal, URLSearchParams,
  decodePayload: event => Buffer.from(event.payload, 'hex').toString(),
  navigator: {clipboard: {writeText: async text => {copied.push(text);}}},
  fetch: async (url, init = {}) => {
    reads.push(url);
    const [, id, offset, limit] = /artifacts\/(\d+)\/content\?offset=(\d+)&limit=(\d+)/.exec(url);
    const bytes = blobs.get(id);
    if (!bytes) return new Response('', {status: 404});
    const range = bytes.subarray(Number(offset), Number(offset) + Number(limit));
    const gate = held.get(id);
    if (!gate) return new Response(range);
    let at = 0;
    init.signal?.addEventListener('abort', () => {gate.cancelled = true;});
    return new Response(new ReadableStream({async pull(controller) {
      await new Promise(resolve => gate.waiting.push(resolve));
      if (at >= range.length) {controller.close(); return;}
      controller.enqueue(range.slice(at, at += gate.chunk));
    }, cancel() {gate.cancelled = true;}}));
  }
});
runInContext(`${sourceSyntax}\n${await ui('evidence_models_responses.js')}\n${await ui('source_format.js')}\n${await ui('code_view.js')}\n${await ui('source_facts.js')}\n${await ui('traffic_view.js')}\n${await ui('traffic_view_rows.js')}\n${await ui('traffic_view_coverage.js')}\n${await ui('traffic_payload_model.js')}\n${await ui('traffic_payload.js')}\n${await ui('traffic_body_view.js')}\n${await ui('traffic_response.js')}
globalThis.api = {trafficResponseCapture, trafficResponseRows, trafficResponseArtifact, trafficImageType, createTrafficResponse, createSourceLayoutWorker, createTrafficArtifactLookup,
  responseBodyCase, trafficMemoryCacheSource, trafficServiceWorkerFetches};`, context);
const {api} = context;
const panel = document.getElementById('panel');
// SHA-256 runs off the event loop, so no fixed number of turns is sure to outlast
// a digest. Settle once none is pending and the loop has stayed quiet.
const settle = async () => {for (let quiet = 0; quiet < 30;) {await nextTurn(); quiet = pendingDigests ? 0 : quiet + 1;}};
const notes = () => [...panel.querySelectorAll('.traffic-body-note')].map(node => node.textContent).join(' ');
const until = async (condition, label) => {
  for (let i = 0; i < 400 && !condition(); i++) await new Promise(resolve => setTimeout(resolve, 5));
  assert(condition(), label);
};
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
let renders = 0;
let current = null;
// get_source_format replies queued by the test; the in-page layout runs without a worker.
const formatReplies = [], formatReads = [];
const view = api.createTrafficResponse({getArtifacts: () => state.artifacts, getEvents: () => state.events,
  contentSession: () => state.content, readable: () => true, onChange: () => {renders += 1; if (current) view.render(panel, ...current);},
  request: async url => {formatReads.push(url); return formatReplies.shift()(url);},
  worker: api.createSourceLayoutWorker({spawn: null, defer: callback => callback()})});
const show = async (request, tab = 'response') => {current = [request, tab]; view.render(panel, request, tab); await settle();};

let nextId = 500;
const retain = (bytes, mime, extra = {}) => {
  const id = String(nextId++);
  const data = typeof bytes === 'string' ? Buffer.from(bytes) : Buffer.from(bytes);
  blobs.set(id, new Uint8Array(data));
  const artifact = {artifact_id: id, session_id: '7', kind: 'response_body', capture_origin: 'network_response',
    creator_event_id: '30', mime_type: mime, url: 'https://api.fixture.test/r', byte_size: data.length,
    sha256: sha(data), sensitive: true, ...extra};
  state.artifacts.push(artifact);
  return artifact;
};
const record = (artifact, extra = {}) => ({state: 'captured', shared: false, fromCache: false, serviceWorker: false,
  stillEncoded: false, codingsOmitted: false, completionUnobserved: false, contentType: artifact?.mime_type ?? 'application/json',
  codings: [], bodyLength: String(artifact?.byte_size ?? 0), capturedLength: String(artifact?.byte_size ?? 0), partialIndex: 0,
  sha256: artifact?.sha256 ?? null, artifactId: artifact?.artifact_id ?? '0', sequenceNumber: '31', parentEventId: '30',
  sessionId: '7', processId: 42, ...extra});
const request = (body, extra = {}) => ({id: `r${nextId}`, origin: 'live', type: 'xhr', responseBody: body,
  responseStarted: {sequenceNumber: '30', sessionId: '7', processId: 42}, redirectedBody: false, ...extra});

// Every case says why, and no case reads as an empty body. The request index
// decides the same case (tools/check-request-index.mjs).
const capture = api.trafficResponseCapture;
const ended = {rank: 5, events: [{}]};
for (const [input, expected] of [
  [{responseStarted: {}, type: 'xhr', events: [{}]}, 'no_record'], [{responseStarted: {}, scriptRequest: true, type: 'js', events: [{}]}, 'source_artifact'],
  // What a loader read with fetch is kept as a script too; a type alone, or what Shields answered itself, is not.
  [{responseStarted: {}, type: 'xhr', mimeType: 'text/javascript', events: [{}]}, 'source_artifact'],
  [{responseStarted: {}, type: 'xhr', mimeType: 'application/wasm', events: [{}]}, 'source_artifact'],
  [{responseStarted: {}, type: 'js', mimeType: 'text/plain', events: [{}]}, 'no_record'],
  [{responseStarted: {}, scriptRequest: true, type: 'js', mimeType: 'text/javascript', shields: 'replaced', events: [{}]}, 'no_record'],
  [{responseStarted: {}, scriptRequest: true, type: 'js', initiator: 'preflight', events: [{}]}, 'preflight'],
  [{memoryCache: true, ...ended}, 'memory_cache'], [{fromServiceWorker: true, ...ended}, 'service_worker'],
  [{fromServiceWorker: true, rank: 3, events: [{}]}, 'pending'], [{redirected: true, ...ended}, 'redirected'],
  // A redirect followed by a failure, a cancel, an ended observation or no end yet is that.
  [{redirected: true, failed: true, errorCode: -105, ...ended}, 'failed_before_response'],
  [{redirected: true, failed: true, errorCode: -3, ...ended}, 'cancelled_before_response'],
  // One that was not followed is the answer the request got, whatever ended it.
  [{redirected: true, unfollowedRedirect: {path: 'b.test/', urlTruncated: false}, failed: true, errorCode: -20, ...ended}, 'redirected'],
  // A service worker's redirect is recorded as its answer, with no body record in a session without contents.
  [{fromServiceWorker: true, responseStarted: {}, mimeType: 'text/javascript', unfollowedRedirect: {path: null, urlTruncated: false}, errorCode: -3, ...ended}, 'redirected'],
  [{redirected: true, interrupted: true, ...ended}, 'interrupted'], [{redirected: true, rank: 3, events: [{}]}, 'pending'],
  [{failed: true, errorCode: -105, ...ended}, 'failed_before_response'], [{failed: true, errorCode: -3, ...ended}, 'cancelled_before_response'],
  [{failed: true, fromServiceWorker: true, errorCode: -2, ...ended}, 'failed_before_response'],
  [{failed: true, errorCode: -32, ...ended}, 'blocked_by_orb'],
  [{interrupted: true, ...ended}, 'interrupted'], [{endLost: true, rank: 1, events: [{}]}, 'end_lost'], [{rank: 1, events: [{}]}, 'pending'],
  [{...ended, type: 'socket'}, 'websocket'], [{rank: 3, events: [{}], type: 'socket'}, 'websocket'],
  [{...ended, browserObserved: false}, 'renderer_answered'], [{...ended, browserObserved: true}, 'no_response'],
  [{responseBody: {state: 'captured', completionUnobserved: true}, events: [{}]}, 'unobserved'],
  [{responseBody: {state: 'empty', completionUnobserved: true}, events: [{}]}, 'unobserved'],
  [{responseBody: {state: 'captured_truncated', completionUnobserved: true}, events: [{}]}, 'captured_truncated'],
  [{responseBody: {malformed: true}, events: [{}]}, 'malformed'], [{events: [], responseBodyIndex: {case: 'service_worker'}}, 'service_worker']]) {
  assert.equal(api.responseBodyCase(input), expected, `case ${expected}`);
}
for (const [input, pattern] of [
  [{memoryCache: true, ...ended}, /^Reused from the memory cache: .*no request was made/],
  [{responseStarted: {}, shields: 'replaced', ...ended}, /^Shields answered this request itself/],
  [{memoryCache: true, staticData: true, ...ended}, /data: URL or MHTML archive resource itself/],
  [{fromServiceWorker: true, ...ended}, /^Served by a service worker, and its answer was not recorded/],
  [{failed: true, fromServiceWorker: true, errorCode: -2, ...ended}, /service worker ended this request without a response \(net error -2\)/],
  [{failed: true, errorCode: -105, ...ended}, /^Failed before any response \(net error -105\)/],
  [{failed: true, errorCode: -3, ...ended}, /^Cancelled before any response/],
  [{failed: true, errorCode: -32, ...ended}, /^Blocked by the browser \(net error -32\): .*gave the page a network error instead\. The body is not recorded/],
  [{redirected: true, ...ended}, /^Every response was a redirect, and the request ended without another/],
  [{redirected: true, failed: true, errorCode: -105, ...ended}, /^Failed before any response/],
  [{redirected: true, unfollowedRedirect: {path: 'https://b.test/<b>', urlTruncated: true}, errorCode: -3, ...ended},
    /^The server answered with a redirect, and its redirect to https:\/\/b\.test\/<b>… was not followed\. Chromium discards redirect bodies\.$/],
  [{fromServiceWorker: true, unfollowedRedirect: {path: null, urlTruncated: false}, errorCode: -3, ...ended},
    /^The service worker answered with a redirect, and its redirect was not followed\. Chromium discards redirect bodies\.$/],
  [{interrupted: true, ...ended}, /^Observation ended before any response/],
  [{endLost: true, rank: 1, events: [{}]}, /reused the slot that held its start/],
  [{rank: 1, events: [{}]}, /^No response yet/],
  [{...ended}, /without a URL loader \(data:, blob:/],
  [{...ended, browserObserved: true}, /ended with no response record/]]) {
  assert.match(capture(input, true), pattern, String(pattern));
}
assert.match(capture({responseStarted: {}, type: 'xhr', events: [{}]}, false), /only in content capture sessions/);
assert.match(capture({responseStarted: {}, type: 'xhr', events: [{}]}, true), /No response body record/);
assert.match(capture({responseStarted: {}, type: 'xhr', mimeType: 'text/javascript', events: [{}]}, true), /Scripts and Wasm are retained as source artifacts/);
assert.match(capture({responseBody: {malformed: true}}, true), /malformed/);
// A partial body says how much had arrived, when, and whether it was sealed at the limit.
assert.match(capture({responseStarted: {monotonicTimeNs: '1000000000'}, responseBody: record(null,
  {state: 'partial', partialIndex: 3, bodyLength: '1200', capturedLength: '1200', monotonicTimeNs: '3500000000'})}, true),
/^Still arriving: 1,200 bytes had arrived 2\.5 s after the response started, at snapshot 3\. All of them are retained/);
assert.match(capture({responseBody: record(null, {version: 2, state: 'partial', partialIndex: 1, bodyLength: String(17 * 1024 * 1024),
  capturedLength: String(16 * 1024 * 1024)})}, true),
/The first 16,777,216 bytes reached the 16 MiB limit of the browser that recorded this session .*later bytes are only counted/);
// An older seal recorded by the chunk that reached exactly 16 MiB is still a seal.
assert.match(capture({responseBody: record(null, {version: 2, state: 'partial', partialIndex: 1, bodyLength: String(16 * 1024 * 1024),
  capturedLength: String(16 * 1024 * 1024)})}, true), /reached the 16 MiB limit .*may still be arriving/);
assert.doesNotMatch(capture({responseBody: record(null, {version: 2, state: 'partial', partialIndex: 1, bodyLength: String(16 * 1024 * 1024),
  capturedLength: String(16 * 1024 * 1024)})}, true), /All of them are retained in this snapshot/);
// Version 3 keeps every body whole: a snapshot at or past 16 MiB holds all of it.
for (const length of [16 * 1024 * 1024, 80 * 1024 * 1024]) {
  const whole = capture({responseBody: record(null, {version: 3, state: 'partial', partialIndex: 1, bodyLength: String(length),
    capturedLength: String(length)})}, true);
  assert.match(whole, /All of them are retained in this snapshot/, `version 3 partial of ${length}`);
  assert.doesNotMatch(whole, /16 MiB/, `version 3 partial of ${length}`);
}
// A live row whose response_started left the retained window takes the index's answer.
const indexBody = {case: 'captured', artifact_id: '77', body_length: '9', captured_length: '9', partial_index: 0, shared: false,
  sha256: 'a'.repeat(64), record_sequence: '31', record_time_ns: '100', response_started: {session_id: '7', process_id: 42, sequence_number: '30'}};
const leftWindow = {...ended, browserObserved: true, events: [{}], responseBodyIndex: indexBody};
assert.equal(api.responseBodyCase(leftWindow), 'captured', 'the index answers when the loaded records lack the response');
assert.match(capture(leftWindow, true), /^Retained in full\./);
assert.equal(api.responseBodyCase({...leftWindow, responseStarted: {sequenceNumber: '30'}, responseBody: record(null, {state: 'empty',
  bodyLength: '0', capturedLength: '0'})}), 'empty', 'loaded records that hold the body record decide');
// A body whose end the browser did not see is not known to be whole, whichever side says so.
const unseen = record(null, {completionUnobserved: true, bodyLength: '9', capturedLength: '9'});
for (const input of [{responseBody: unseen}, {...leftWindow, responseBodyIndex: {...indexBody, case: 'unobserved'}}]) {
  assert.equal(capture(input, true), 'Not known to be whole: the end was not seen. The 9 bytes that arrived are retained.');
}
for (const input of [{responseBody: {...unseen, state: 'empty', bodyLength: '0', capturedLength: '0'}},
  {...leftWindow, responseBodyIndex: {...indexBody, case: 'unobserved', artifact_id: null, sha256: null, body_length: '0', captured_length: '0'}}]) {
  assert.equal(capture(input, true), 'Not known to be whole: no byte had arrived, and the end was not seen.');
}
const states = {captured_truncated: /truncated at 16 MiB, a limit of the browser that recorded this session/, partial: /had arrived, at snapshot 2\. All of them are retained/,
  aborted: /network failed mid-body/, cancelled: /stopped reading/, empty: /Empty body/, not_modified: /304/,
  redirected: /discards redirect bodies/,
  // An older browser's limit names no control to raise: current capture has none.
  not_captured_type: /^Not retained: the browser that recorded this session skipped images, audio, video and fonts that page elements load\. Current content sessions keep them\.$/,
  not_captured_artifact_unavailable: /artifact channel/, not_captured_transfer_refused: /in-flight memory/,
  not_captured_session_budget: /^Not retained: it arrived after the response body budget was used, a limit of the browser that recorded this session\. Current capture keeps every body whole\.$/,
  not_captured_disk_reserve: /^Not retained: storing it would have left less free disk than the artifact receiver's reserve\. Free disk space to keep later bodies\.$/};
for (const [name, pattern] of Object.entries(states)) {
  assert.match(capture({responseBody: record(null, {state: name, partialIndex: 2, bodyLength: '9', capturedLength: '9'})}, true), pattern, name);
}
assert.match(capture({responseBody: record(null, {state: 'aborted', capturedLength: '0'})}, true), /before any byte/);
// A body ORB kept from the page is no empty one: it says who withheld it, and the size the server announced.
for (const [bodyLength, sentence, length] of [['44', /The server announced 44 bytes\./, "44 bytes, by the server's Content-Length"],
  ['0', /The server announced no size\./, 'None']]) {
  const blocked = record(null, {version: 4, state: 'blocked_by_orb', bodyLength, capturedLength: '0'});
  const text = capture({responseBody: blocked}, true);
  assert.match(text, /^Blocked by the browser: another origin sent this body/);
  assert.match(text, sentence);
  assert.doesNotMatch(text, /Empty body|0 bytes/);
  assert.deepEqual([...api.trafficResponseRows(blocked).find(([label]) => label === 'Announced length')], ['Announced length', length, 'value']);
}

let withheldBytes = null;
const snapshotBytesFor = () => withheldBytes ??= retain('data: w\n\n', 'text/event-stream');
// The join: a record's own artifact by creator, a shared one by ID, scripts by response creator.
const json = '{"challenge":"c1","answers":[1,2,{"deep":[true,null]}],"html":"<b>x</b>"}';
const jsonArtifact = retain(json, 'application/json');
assert(api.trafficResponseArtifact(request(record(jsonArtifact)), state.artifacts) === jsonArtifact);
assert(api.trafficResponseArtifact(request(record(jsonArtifact, {parentEventId: '99'})), state.artifacts) === null);
assert(api.trafficResponseArtifact(request(record(jsonArtifact, {parentEventId: '99', shared: true})), state.artifacts) === jsonArtifact);
const script = retain('console.log(1)', 'text/javascript', {kind: 'javascript', sensitive: false});
assert(api.trafficResponseArtifact(request(null), state.artifacts) === script);
state.artifacts.pop();

// Response: inert syntax-colored text, then pretty print, wrap, find, copy and hex.
await show(request(record(jsonArtifact)));
assert.equal(reads.length, 1);
assert.match(panel.textContent, /Retained in full\./);
assert(panel.querySelector('b') === null, 'captured markup is text');
assert(panel.querySelector('.traffic-response-code .syntax-string'), 'JSON strings are colored');
assert.equal(panel.querySelectorAll('.traffic-response-line').length, 1);
const press = async control => {panel.querySelector(`[data-control="${control}"]`).click(); await settle();};
// The backend Oxc layout of the retained JSON body; a clicked token names its raw range.
const laid = '{\n  "challenge": "c1",\n  "answers": [1, 2, { "deep": [true, null] }],\n  "html": "<b>x</b>"\n}';
formatReplies.push(() => ({ok: true, status: 200, json: async () => ({schema: 'source-format-v2', mapping: 'whitespace-only', language: 'json',
  source: {artifact_id: jsonArtifact.artifact_id, sha256: jsonArtifact.sha256}, status: 'formatted', text: laid})}));
await press('pretty');
assert.equal(formatReads.at(-1), `/api/source-format?session_id=7&artifact_id=${jsonArtifact.artifact_id}`);
assert.equal(panel.querySelectorAll('.traffic-response-line').length, 5, 'pretty print shows the Oxc layout');
assert.equal(panel.querySelector('[data-control="pretty"]').getAttribute('aria-pressed'), 'true');
assert.match(panel.querySelector('.traffic-response-code').textContent, /"<b>x<\/b>"/);
assert.doesNotMatch(notes(), /Whitespace layout/);
[...panel.querySelectorAll('.traffic-response-code .syntax-key')].find(node => node.textContent === 'deep').click();
assert.equal(panel.querySelector('.code-view-raw').textContent,
  `Line 3, Column ${laid.split('\n')[2].indexOf('deep') + 1} · raw 1:${json.indexOf('deep') + 1}–1:${json.indexOf('deep') + 5} (offsets ${json.indexOf('deep')}–${json.indexOf('deep') + 4})`);
assert(panel.querySelector('.traffic-response-code').classList.contains('is-wrapped'));
await press('wrap');
assert(!panel.querySelector('.traffic-response-code').classList.contains('is-wrapped'));
const find = panel.querySelector('[data-control="find"]');
find.value = 'deep';
find.dispatchEvent(new window.Event('input'));
await settle();
assert.deepEqual([...panel.querySelectorAll('.traffic-response-code mark')].map(mark => mark.textContent), ['deep']);
assert.match(panel.querySelector('.traffic-response-count').textContent, /^1 of 1$/);
const enter = new window.Event('keydown');
Object.defineProperty(enter, 'key', {value: 'Enter'});
panel.querySelector('[data-control="find"]').dispatchEvent(enter);
await settle();
assert(panel.querySelector('.traffic-response-code mark.is-current'));
await press('copy');
assert.equal(copied.at(-1).split('\n').length, panel.querySelectorAll('.traffic-response-line').length);
assert.equal(copied.at(-1).replaceAll(/\s/g, ''), json.replaceAll(/\s/g, ''), 'Copy writes the shown text with its line breaks');
await press('hex');
assert.match(panel.querySelector('.traffic-response-code').textContent, /^00000000  7b 22 63 68/);
await press('hex');
// Wrap is for text: with it on, hex rows still stay whole and the control says it does not apply.
await press('wrap');
assert(panel.querySelector('.traffic-response-code').classList.contains('is-wrapped'));
await press('hex');
const wrapControl = () => panel.querySelector('[data-control="wrap"]');
assert(!panel.querySelector('.traffic-response-code').classList.contains('is-wrapped'), 'hex rows do not wrap');
assert.deepEqual([wrapControl().disabled, wrapControl().getAttribute('aria-pressed')], [true, 'false']);
await press('hex');
assert(panel.querySelector('.traffic-response-code').classList.contains('is-wrapped'), 'text keeps the chosen wrap');
await press('wrap');
await press('pretty');
// A body Oxc refuses is laid out in the page, with the reason.
const broken = retain('{"a":1,}', 'application/json');
formatReplies.push(() => ({ok: true, status: 200, json: async () => ({schema: 'source-format-v2', mapping: 'whitespace-only', language: 'json',
  source: {artifact_id: broken.artifact_id, sha256: broken.sha256}, status: 'unavailable', reason: 'parse-failed', text: null})}));
await show(request(record(broken)));
await press('pretty');
assert.match(notes(), /Whitespace layout: Oxc could not parse this file\./);
await press('pretty');
const findAgain = panel.querySelector('[data-control="find"]');
findAgain.value = '';
findAgain.dispatchEvent(new window.Event('input'));
await settle();

// Preview: the Payload tree, every value reachable by keyboard without a node cap.
await show(request(record(jsonArtifact)), 'preview');
assert.equal(panel.querySelector('.traffic-payload-tree').getAttribute('role'), 'tree');
assert(panel.querySelector('.traffic-payload-tree [role="treeitem"]'), 'the tree has tree items');
assert.match(panel.textContent, /challenge: "c1"/);
assert.match(panel.textContent, /Array\(3\)/);
assert(panel.querySelector('b') === null);
const keyInTree = key => {
  const event = new window.Event('keydown', {bubbles: true});
  Object.defineProperty(event, 'key', {value: key});
  return panel.querySelector('.traffic-payload-tree [tabindex="0"]').dispatchEvent(event);
};
const wide = retain(JSON.stringify(Object.fromEntries(Array.from({length: 3000}, (_, index) => [`k${index}`, index]))), 'application/json');
await show(request(record(wide)), 'preview');
assert.match(panel.textContent, /\[0 … 99\]/, 'a wide object folds into ranges rather than stopping');
assert.doesNotMatch(panel.textContent, /more not shown|first 2,000/);
const rows = () => panel.querySelectorAll('.traffic-payload-tree [role="treeitem"]').length;
const closed = rows();
keyInTree('ArrowDown');
keyInTree('ArrowRight');
assert(rows() > closed, 'Arrow keys open a range in the Preview tree');

// HTML is source in both tabs and never parsed into elements.
const html = '<!doctype html><title>t</title><script>alert(1)</script><img src=x onerror=alert(2)><p>body';
const htmlRequest = request(record(retain(html, 'text/html'), {codings: ['gzip']}));
await show(htmlRequest, 'preview');
assert.match(panel.textContent, /never rendered/);
assert(panel.querySelector('script, img, title, p:not(.traffic-body-note)') === null, 'no captured element exists');
assert.match(panel.textContent, /<script>alert\(1\)<\/script>/);
await show(htmlRequest);
assert(panel.querySelector('.syntax-tag'));
assert.match(panel.textContent, /gzip · bytes are decoded/);

// Images: only a raster signature that matches the bytes becomes an image.
const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52]);
assert.equal(api.trafficImageType(png, 'image/png'), 'image/png');
assert.equal(api.trafficImageType(png, 'text/html'), null);
assert.equal(api.trafficImageType(Buffer.from('<svg onload=alert(1)>'), 'image/svg+xml'), null);
assert.equal(api.trafficImageType(Buffer.from('RIFF\0\0\0\0WEBPVP8 '), 'image/webp'), 'image/webp');
assert.equal(api.trafficImageType(Buffer.from('\0\0\0\x1cftypavif'), 'image/avif'), 'image/avif');
await show(request(record(retain(png, 'image/png'))), 'preview');
assert.match(panel.querySelector('.traffic-response-image img').getAttribute('src'), /^data:image\/png;base64,iVBORw0KGgo/);
const svg = retain('<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"/>', 'image/svg+xml');
await show(request(record(svg)), 'preview');
assert(panel.querySelector('img, svg') === null, 'SVG is never rendered');
assert.match(panel.textContent, /never rendered/);

// Binary bodies are hex only.
const binary = retain(Uint8Array.from([0, 1, 2, 0xff, 0xfe, 0x41]), 'application/octet-stream');
await show(request(record(binary)));
assert.match(panel.querySelector('.traffic-response-code').textContent, /^00000000  00 01 02 ff fe 41/);
assert.equal(panel.querySelector('[data-control="hex"]').disabled, true);
await show(request(record(binary)), 'preview');
assert.match(panel.textContent, /Binary body: no preview/);

// A body of any size is read whole in one request and verified; no range control remains.
const large = 'x'.repeat(2 * 1024 * 1024 + 100);
const largeRequest = request(record(retain(large, 'text/plain')));
const readsBefore = reads.length;
await show(largeRequest);
assert.equal(reads.length, readsBefore + 1, 'one read for the whole body');
assert.match(reads.at(-1), new RegExp(`content\\?offset=0&limit=${large.length}$`));
assert.doesNotMatch(notes(), /Showing the first|could not be rechecked/);
assert.equal(panel.querySelector('.traffic-body-more, .traffic-body-read'), null);
await press('copy');
assert.equal(copied.at(-1), large, 'every byte is shown');
// While the bytes arrive the panel says how many, with Cancel; a cancel offers Read the body.
{
  const slow = retain('s'.repeat(300000), 'text/plain');
  const gate = {chunk: 65536, waiting: [], cancelled: false};
  held.set(slow.artifact_id, gate);
  const pull = async () => {await until(() => gate.waiting.length, 'the read waits for its next chunk'); gate.waiting.shift()(); await settle();};
  await show(request(record(slow)));
  await pull();
  await until(() => /Reading the retained body: 65,536 bytes of 300,000 bytes…/.test(notes()), 'progress names the bytes read so far');
  const cancel = panel.querySelector('[data-control="cancel"]');
  assert.equal(cancel?.textContent, 'Cancel');
  cancel.click();
  await settle();
  assert(gate.cancelled, 'Cancel stops the read');
  assert.match(notes(), /Reading the retained body was cancelled\./);
  assert.equal(panel.querySelector('[data-control="cancel"]'), null);
  // A cancelled body is not read again by a refresh, only by Read the body.
  const afterCancel = reads.length;
  view.render(panel, ...current);
  await settle();
  assert.equal(reads.length, afterCancel, 'a refresh does not read a cancelled body');
  held.delete(slow.artifact_id);
  panel.querySelector('[data-control="read"]').click();
  await until(() => panel.querySelector('.traffic-response-code'), 'Read the body reads it again');
  assert.equal(reads.length, afterCancel + 1);
  await press('copy');
  assert.equal(copied.at(-1).length, 300000);
}
// Preview reads the whole body once, then shows it.
const autoRequest = request(record(retain(JSON.stringify({text: 'x'.repeat(2 * 1024 * 1024 + 100)}), 'application/json')));
await show(autoRequest, 'preview');
await until(() => panel.querySelector('.traffic-payload-tree'), 'Preview shows the whole body');
assert.equal(reads.filter(url => url.includes(`/${state.artifacts.at(-1).artifact_id}/content`)).length, 1, 'The body is read once');
// Copy writes the whole body, and survives a denied clipboard.
const partialRequest = request(record(retain('y'.repeat(2 * 1024 * 1024 + 50), 'text/plain')));
await show(partialRequest);
await press('copy');
await settle();
assert.equal(panel.querySelector('.traffic-response-status').textContent, 'Copied.');
assert.equal(copied.at(-1).length, 2 * 1024 * 1024 + 50, 'Copy writes every byte');
const clipboard = context.navigator.clipboard.writeText;
context.navigator.clipboard.writeText = async () => {throw new Error('denied');};
await press('copy');
await settle();
assert.match(panel.querySelector('.traffic-response-status').textContent, /Copy failed/);
context.navigator.clipboard.writeText = clipboard;
// Typing in Find reveals the first match, and Enter then moves to the next.
await show(request(record(jsonArtifact)));
let revealed = 0;
const scrollIntoView = window.HTMLElement.prototype.scrollIntoView;
window.HTMLElement.prototype.scrollIntoView = function reveal() {revealed += 1;};
const typing = panel.querySelector('[data-control="find"]');
typing.value = 'deep';
typing.dispatchEvent(new window.Event('input'));
await settle();
assert.equal(panel.querySelector('.code-view-mark.is-current').textContent, 'deep');
assert(revealed > 0, 'typing reveals the first match');
window.HTMLElement.prototype.scrollIntoView = scrollIntoView;
const emptied = panel.querySelector('[data-control="find"]');
emptied.value = '';
emptied.dispatchEvent(new window.Event('input'));
await settle();
// Text that is not UTF-8 keeps a text view and enables Hex.
const latin = retain(Uint8Array.from(Buffer.from('caf\xe9 cr\xe8me\n', 'latin1')), 'text/plain');
await show(request(record(latin)));
assert.equal(panel.querySelector('[data-control="hex"]').disabled, false);
assert.match(notes(), /Not valid UTF-8; shown with replacement characters/);
assert.match(panel.querySelector('.traffic-response-code').textContent, /caf\uFFFD cr\uFFFDme/);
await show(request(record(latin)), 'preview');
assert.match(notes(), /Not valid UTF-8/);
// A partial, aborted or cancelled UTF-8 body ending inside a character is text.
for (const name of ['partial', 'aborted', 'cancelled', 'captured_truncated']) {
  const cut = retain(new Uint8Array([...Buffer.from('{"k":"caf'), 0xc3]), 'application/json');
  await show(request(record(cut, {state: name, partialIndex: 1, capturedLength: '10', bodyLength: '20'})));
  assert.equal(panel.querySelector('[data-control="hex"]').disabled, false, `${name} keeps a text view`);
  assert.doesNotMatch(panel.querySelector('.traffic-response-code').textContent, /^00000000/, `${name} is not shown as hex`);
  assert.doesNotMatch(notes(), /Not valid UTF-8/, `${name} has no lossy notice: the character was cut`);
  await show(request(record(cut, {state: name, partialIndex: 1, capturedLength: '10', bodyLength: '20'})), 'preview');
  assert.doesNotMatch(panel.textContent, /Binary body/, `${name} keeps a preview`);
}
{
  const cut = retain(new Uint8Array([...Buffer.from('{"k":"caf'), 0xc3]), 'application/json');
  await show(request(record(cut, {completionUnobserved: true})));
  assert.match(panel.textContent, /Not known to be whole: the end was not seen\. The 10 bytes that arrived are retained\./);
  assert.equal(panel.dataset.state, 'unobserved');
  assert.doesNotMatch(notes(), /Not valid UTF-8/, 'a body with no end has no lossy notice: the character was cut');
  state.artifacts.pop();
}
// A character across the old 2 MiB range boundary is one character of text.
await show(request(record(retain('a'.repeat(2 * 1024 * 1024 - 1) + 'é' + 'b'.repeat(100), 'text/plain'))));
assert.equal(panel.querySelector('[data-control="hex"]').disabled, false, 'a split character is not binary');
assert.doesNotMatch(notes(), /Not valid UTF-8/);

// Find counts every match of the whole body, past any former cap, and marks a
// match that continues past a 4,096-unit row of a long line.
{
  const many = retain('ab'.repeat(600000), 'text/plain');
  await show(request(record(many)));
  const findInput = () => panel.querySelector('[data-control="find"]');
  const count = () => panel.querySelector('.traffic-response-count').textContent;
  findInput().value = 'a';
  findInput().dispatchEvent(new window.Event('input'));
  assert.match(count(), /^1 of [\d,]+\+ · finding \d+%$|^1 of 600,000$/, 'a running count says so');
  await until(() => count() === '1 of 600,000', 'every match is counted, not the first 1,000');
  const step = new window.Event('keydown');
  Object.defineProperty(step, 'key', {value: 'Enter'});
  Object.defineProperty(step, 'shiftKey', {value: true});
  findInput().dispatchEvent(step);
  assert.equal(count(), '600,000 of 600,000', 'Shift+Enter from the first match wraps to the last');
  findInput().value = 'needle';
  findInput().dispatchEvent(new window.Event('input'));
  await settle();
  assert.equal(count(), 'No matches');
  const split = retain(`${'x'.repeat(4093)}needle${'x'.repeat(100)}`, 'text/plain');
  await show(request(record(split)));
  await until(() => count() === '1 of 1', 'a match across rows is found');
  assert.deepEqual([...panel.querySelectorAll('.traffic-response-code mark')].map(mark => mark.textContent), ['nee', 'dle'],
    'the match is marked on both rows of its line');
  findInput().value = '';
  findInput().dispatchEvent(new window.Event('input'));
  await settle();
  assert.equal(panel.querySelectorAll('.traffic-response-code mark').length, 0, 'an empty Find clears the marks');
}

// Integrity failures stay explicit and are not retried; refusals name their reason.
const tampered = retain('{"a":1}', 'application/json');
tampered.sha256 = '0'.repeat(64);
await show(request(record(tampered)));
await until(() => /SHA-256/.test(notes()), 'a digest mismatch is reported');
assert.match(notes(), /do not match the retained SHA-256/);
assert.doesNotMatch(notes(), /read again/);
const refused = record({artifact_id: '900', byte_size: 4, sha256: 'a'.repeat(64), mime_type: 'application/json'});
state.events.push({type: 'artifact_capture_failed', artifact_id: '900', session_id: '7', parent_event_id: '30',
  payload: Buffer.from('sensitive_capture_disabled').toString('hex')});
await show(request(refused));
assert.match(panel.textContent, /not started for sensitive capture/);
// A response still open when the capture ended has a record that the receiver
// had not answered yet. It answered by storing the bytes, so they are shown.
const openArtifact = retain('data: open at the end', 'text/event-stream');
state.events.push({type: 'artifact_capture_failed', artifact_id: openArtifact.artifact_id, session_id: '7', parent_event_id: '30',
  payload: Buffer.from('capture_ended_before_acknowledgment').toString('hex')});
await show(request(record(openArtifact, {state: 'partial', partialIndex: 1})));
await until(() => /open at the end/.test(panel.textContent), 'a stored body whose answer came late is shown');
assert.doesNotMatch(panel.textContent, /did not retain it/);
// A script a service worker answered, kept without its request's end, says so
// once its record is read.
const unended = retain('self.made = 1', 'text/javascript', {kind: 'javascript', sensitive: false});
await show(request(null));
assert.match(panel.textContent, /Retained as a source artifact by this response\./);
assert.doesNotMatch(panel.textContent, /cut short/);
const acknowledged = {type: 'artifact_captured', artifact_id: unended.artifact_id, session_id: '7', parent_event_id: '30',
  payload: Buffer.from('accepted').toString('hex')};
state.events.push(acknowledged);
await show(request(null));
assert.doesNotMatch(panel.textContent, /cut short/);
acknowledged.payload = Buffer.from('completion_unobserved').toString('hex');
await show(request(null));
assert.match(panel.textContent, /by this response\. May be cut short: the end of the answer was not seen\./);
// What the artifact itself says comes first, and a browser that marked none
// leaves it to the outcome of the request.
acknowledged.payload = Buffer.from('accepted').toString('hex');
for (const [completion, outcome, said] of [
  ['aborted', {}, /Cut short: the answer broke off/], ['cancelled', {failed: true, errorCode: -355}, /Cut short: the load was stopped/],
  ['unobserved', {}, /May be cut short/], [undefined, {failed: true, errorCode: -354}, /Cut short: the answer broke off/],
  [undefined, {failed: true, errorCode: -3}, /Cut short: the load was stopped/],
  // Its request had no end, or its observation ended first.
  [undefined, {time: 'pending'}, /May be cut short/], [undefined, {interrupted: true}, /May be cut short/]]) {
  unended.completion = completion;
  await show({...request(null), ...outcome});
  assert.match(panel.textContent, said);
}
delete unended.completion;
state.artifacts.pop();
// Half a script can end inside a character, and is text all the same.
retain(new Uint8Array([...Buffer.from('const word = "caf'), 0xc3]), 'text/javascript', {kind: 'javascript', sensitive: false, completion: 'aborted'});
for (const tab of ['response', 'preview']) {
  await show(request(null), tab);
  assert.match(panel.textContent, /const word/);
  assert.doesNotMatch(notes(), /Not valid UTF-8/, `${tab}: the character was cut`);
}
state.artifacts.pop();
await show(request(record({artifact_id: '901', byte_size: 4, sha256: 'b'.repeat(64), mime_type: 'application/json'})));
assert.match(panel.textContent, /not in the artifact manifest: its acknowledgment is pending/);

// A body past the catalog is read by ID; a refusal is read by ID too.
const lookupReads = [];
const manifestRecord = retain('{"late":true}', 'application/json');
state.artifacts.pop();
let manifestAnswer = {artifacts: [manifestRecord], query: {next_after: '9', limited: false, budget_exhausted: false}};
let eventAnswer = {events: [], query: {next_after: '9', limited: false, budget_exhausted: false}};
const reply = body => new Response(JSON.stringify(body));
const lookups = api.createTrafficArtifactLookup({onChange: () => {if (current) view.render(panel, ...current);},
  valid: body => Array.isArray(body?.artifacts), refusalText: event => `refused:${event.artifact_id}`,
  fetcher: async url => {lookupReads.push(url); return reply(url.startsWith('/api/artifacts?') ? manifestAnswer : eventAnswer);}});
const byIdRecord = record(manifestRecord);
let entry = lookups.lookup(byIdRecord, '1500');
assert.equal(entry.status, 'loading');
await settle();
entry = lookups.lookup(byIdRecord, '1500');
assert.equal(entry.status, 'found');
assert.equal(entry.artifact.artifact_id, manifestRecord.artifact_id);
assert.equal(lookupReads.length, 1, 'A found artifact is read once');
assert.match(lookupReads[0], /artifact_id=\d+&session_id=7&after=0&limit=1/);
// Neither manifest nor event scan reached it: unknown, not absent.
const missing = record({artifact_id: '902', byte_size: 2, sha256: 'c'.repeat(64), mime_type: 'application/json'});
manifestAnswer = {artifacts: [], query: {next_after: '64', limited: false, budget_exhausted: false}};
eventAnswer = {events: [], query: {next_after: '64', limited: false, budget_exhausted: true}};
lookups.lookup(missing, '1500');
await settle();
assert.equal(lookups.lookup(missing, '1500').status, 'unknown');
assert.match(lookupReads.at(-1), /type=artifact_capture_failed&artifact_id=902&session_id=7&after=1500&limit=1/);
// A whole-manifest miss with no refusal is pending; a refusal names its reason.
const pending = record({artifact_id: '903', byte_size: 2, sha256: 'c'.repeat(64), mime_type: 'application/json'});
eventAnswer = {events: [], query: {next_after: '64', limited: false, budget_exhausted: false}};
lookups.lookup(pending);
await settle();
assert.equal(lookups.lookup(pending).status, 'absent');
const reads0 = lookupReads.length;
assert.equal(lookups.lookup(pending).status, 'absent');
assert.equal(lookupReads.length, reads0, 'No extra reads inside the retry interval');
const refusedById = record({artifact_id: '904', byte_size: 2, sha256: 'c'.repeat(64), mime_type: 'application/json'});
eventAnswer = {events: [{artifact_id: '904'}], query: {next_after: '64', limited: false, budget_exhausted: false}};
lookups.lookup(refusedById);
await settle();
assert.deepEqual({status: lookups.lookup(refusedById).status, reason: lookups.lookup(refusedById).reason}, {status: 'refused', reason: 'refused:904'});
const byIdView = api.createTrafficResponse({getArtifacts: () => state.artifacts, getEvents: () => state.events, contentSession: () => true,
  readable: () => true, onChange: () => {}, lookup: item => lookups.lookup(item)});
const lookupPanel = document.createElement('div');
byIdView.render(lookupPanel, request(byIdRecord), 'response');
await settle();
byIdView.render(lookupPanel, request(byIdRecord), 'response');
assert(lookupPanel.querySelector('.traffic-response-code'), 'A body past the catalog renders after an ID read');
byIdView.render(lookupPanel, request(refusedById), 'response');
assert.match(lookupPanel.textContent, /did not retain it \(refused:904\)/);
const unknownRecord = record({artifact_id: '905', byte_size: 2, sha256: 'c'.repeat(64), mime_type: 'application/json'});
manifestAnswer = {artifacts: [], query: {next_after: '64', limited: false, budget_exhausted: false}};
eventAnswer = {events: [], query: {next_after: '64', limited: false, budget_exhausted: true}};
byIdView.render(lookupPanel, request(unknownRecord), 'response');
await settle();
byIdView.render(lookupPanel, request(unknownRecord), 'response');
assert.match(lookupPanel.textContent, /not in the scanned range of the artifact manifest/);

// A memory-cache reuse shows the bytes of the request it names, and links it.
const opened = [];
let windowRows = [];
let relatedAnswer = async () => ({status: 'ready', rows: []});
const linked = api.createTrafficResponse({getArtifacts: () => state.artifacts, getEvents: () => state.events, contentSession: () => true,
  readable: () => true, onChange: () => {if (linkedShown) linked.render(panel, ...linkedShown);}, getRequests: () => windowRows,
  related: target => relatedAnswer(target), open: id => opened.push(id)});
let linkedShown = null;
const showLinked = async (item, tab = 'response') => {current = null; linkedShown = [item, tab]; linked.render(panel, item, tab); await settle();};
const sourceBytes = retain('{"reused":"from the cache"}', 'application/json', {creator_event_id: '60'});
const sourceBody = {case: 'captured', artifact_id: sourceBytes.artifact_id, shared: false, body_length: String(sourceBytes.byte_size),
  captured_length: String(sourceBytes.byte_size), sha256: sourceBytes.sha256, partial_index: 0,
  response_started: {session_id: '7', process_id: 42, sequence_number: '60'}};
const reuse = (row = undefined) => ({id: 'S7:R42:900', origin: 'live', type: 'xhr', memoryCache: true, ...ended,
  memoryCacheSource: row === null ? null : 'S7:R42:41', ...(row ? {memoryCacheSourceRow: row} : {})});
await showLinked(reuse({id: 'S7:R42:41', found: true, path: '/r/41', type: 'xhr', response_body: sourceBody}));
assert.match(panel.querySelector('.traffic-response-code').textContent, /from the cache/, 'the reused request\'s bytes are shown');
assert.match(panel.textContent, /Reused from the memory cache/);
assert.match(panel.textContent, /That request's retained body is shown here/);
assert.match(panel.textContent, /Artifact \(reused request\)/);
assert.equal(panel.dataset.state, 'memory_cache');
panel.querySelector('.traffic-response-open').click();
assert.deepEqual(opened, ['S7:R42:41'], 'the reuse opens the request it names');
await showLinked(reuse({id: 'S7:R42:41', found: true, path: '/r/41', type: 'img',
  response_body: {case: 'not_captured_type', artifact_id: null, response_started: sourceBody.response_started}}));
assert.match(panel.textContent, /Its body was not retained: media or a font the recording browser skipped/);
assert(!panel.querySelector('.traffic-response-code'), 'nothing stands in for bytes that were not retained');
await showLinked(reuse({id: 'S7:R42:41', found: false, response_body: null}));
assert.match(panel.textContent, /names request S7:R42:41 of this renderer .*did not record/);
assert(!panel.querySelector('.traffic-response-open'), 'a request this session did not record is not offered');
await showLinked(reuse(null));
assert.match(panel.textContent, /names no request of this renderer/);
// Without the index, a reuse finds its source among the loaded rows.
windowRows = [{id: 'S7:R42:41', type: 'xhr', path: '/r/41', events: [{}], responseStarted: {sequenceNumber: '60', sessionId: '7', processId: 42},
  responseBody: record(sourceBytes, {parentEventId: '60'})}];
await showLinked(reuse());
assert.match(panel.querySelector('.traffic-response-code').textContent, /from the cache/);
await showLinked(reuse(), 'preview');
assert.match(panel.textContent, /Reused from/);
await until(() => panel.querySelector('.traffic-payload-tree'), 'the reused bytes preview as JSON');
windowRows = [];

// A service worker's answer names the worker's own fetches of the same URL while it was open.
const answered = {id: 'S7:R42:950', origin: 'live', type: 'xhr', fromServiceWorker: true, ...ended, host: 'api.fixture.test',
  target: '/sw?x=1', firstTimestamp: 100n, lastTimestamp: 200n};
const fetchRow = (id, fields) => ({id, initiator: 'worker', host: 'api.fixture.test', target: '/sw?x=1', firstTimestamp: 150n,
  responseBodyIndex: {case: 'captured'}, events: [], ...fields});
const workerRows = [fetchRow('w1'), fetchRow('w-late', {firstTimestamp: 300n}), fetchRow('w-other', {target: '/other'}),
  fetchRow('page', {initiator: 'renderer'})];
assert.deepEqual([...api.trafficServiceWorkerFetches(answered, workerRows)].map(row => row.id), ['w1']);
assert.equal(api.trafficServiceWorkerFetches({...answered, fromServiceWorker: false}, workerRows).length, 0);
relatedAnswer = async target => ({status: 'ready', rows: target.id === answered.id ? workerRows : []});
opened.length = 0;
await showLinked(answered);
await until(() => /requested this URL while this request was open/.test(panel.textContent), 'the worker fetch is found');
assert.match(panel.textContent, /\(one request\)\. The records do not say whether it answered with those bytes/);
panel.querySelector('.traffic-response-open').click();
assert.deepEqual(opened, ['w1']);
assert.match(panel.querySelector('.traffic-response-open').textContent, /Open the worker's request \(retained in full\)/);
// No match is said with what was searched, never as proof the bytes are nowhere.
relatedAnswer = async () => ({status: 'ready', rows: []});
await showLinked({...answered, id: 'S7:R42:951'});
await until(() => /No request the service worker made for this URL started while this request was open, among the request index's rows of this request's time range\./.test(panel.textContent), 'no worker fetch is said');
assert.doesNotMatch(panel.textContent, /retained nowhere/);
assert.match(panel.textContent, /fetched before this request opened, fetched another URL, read Cache Storage or built the response/);
relatedAnswer = async () => ({status: 'ready', rows: [], capped: true});
await showLinked({...answered, id: 'S7:R42:953'});
await until(() => /cut at its first 500 rows, so later ones were not searched/.test(panel.textContent), 'a capped search is said');
relatedAnswer = async () => {throw new Error('offline');};
await showLinked({...answered, id: 'S7:R42:952'});
await until(() => /among the loaded rows only: the request index could not be read/.test(panel.textContent), 'a failed lookup is said');
// A metadata-only row has no path, so nothing is searched or claimed.
const searches = [];
relatedAnswer = async target => {searches.push(target.id); return {status: 'ready', rows: workerRows};};
await showLinked({...answered, id: 'S7:R42:954', target: undefined, hostOnly: true, path: 'api.fixture.test'});
assert.match(panel.textContent, /has no path to match \(a metadata-only session records the host alone\)/);
assert.deepEqual(searches, [], 'nothing is searched without a path');

// Response bodies bit 7 (version 2 and later): a byte bound withheld a snapshot the spacing allowed.
await showLinked(request(record(snapshotBytesFor(), {state: 'partial', partialIndex: 2, snapshotsWithheld: true})));
assert.match(panel.textContent, /Snapshots.*A snapshot the schedule allowed was withheld: this body's snapshots had copied four times what it kept plus 64 MiB/s);
await showLinked(request(record(snapshotBytesFor(), {state: 'partial', partialIndex: 2})));
assert.doesNotMatch(panel.textContent, /was withheld/);
// A refused end does not hide a snapshot of the same response that is retained.
const snapshotBytes = retain('data: kept\n\n', 'text/event-stream');
const refusedEnd = request(record(null, {state: 'not_captured_session_budget', bodyLength: '90', capturedLength: '0', artifactId: '0'}),
  {responseBodyEarlier: record(snapshotBytes, {state: 'partial', partialIndex: 4, bodyLength: '40'})});
await showLinked(refusedEnd);
assert.match(panel.textContent, /Not retained: it arrived after the response body budget was used/);
assert.match(panel.textContent, /Earlier snapshot.*Snapshot 4: 12 bytes of the 40 bytes that had arrived\. The receiver retains it, and it is shown below\./);
assert.match(panel.querySelector('.traffic-response-code').textContent, /data: kept/, 'the earlier snapshot opens');
assert.match(panel.textContent, /Artifact \(earlier snapshot\)/);
// The index names it when the loaded records lack it.
await showLinked({...refusedEnd, responseBodyEarlier: null, events: [], responseBodyIndex: {case: 'not_captured_session_budget',
  artifact_id: null, body_length: '90', captured_length: '0', record_sequence: '33', response_started: {session_id: '7', process_id: 42, sequence_number: '30'},
  earlier_snapshot: {artifact_id: snapshotBytes.artifact_id, body_length: '40', captured_length: '12', partial_index: 4,
    sha256: snapshotBytes.sha256, record_sequence: '32', record_time_ns: '0'}}});
assert.match(panel.querySelector('.traffic-response-code').textContent, /data: kept/, 'the index\'s earlier snapshot opens');
// What the receiver kept is said from the lookup: a refused snapshot falls
// back to the newest one it kept, and is never said to be retained.
const refusedSnapshot = (id, partialIndex) => {
  state.events.push({type: 'artifact_capture_failed', artifact_id: id, session_id: '7', parent_event_id: '30',
    payload: Buffer.from(`refused:${id}`).toString('hex')});
  return record({artifact_id: id, byte_size: 30, sha256: 'c'.repeat(64), mime_type: 'text/event-stream'},
    {state: 'partial', partialIndex, bodyLength: '60', sequenceNumber: String(32 + partialIndex)});
};
const keptSnapshot = record(snapshotBytes, {state: 'partial', partialIndex: 4, bodyLength: '40'});
const refusedFive = refusedSnapshot('905', 5);
await showLinked({...refusedEnd, responseBodyEarlier: refusedFive, responseBodySnapshots: [refusedFive, keptSnapshot]});
assert.match(panel.textContent, /Snapshot 4: 12 bytes of the 40 bytes that had arrived\. The receiver retains it, and it is shown below\. The receiver did not retain the later snapshot 5\./);
assert.match(panel.querySelector('.traffic-response-code').textContent, /data: kept/, 'the newest kept snapshot opens');
assert.doesNotMatch(panel.textContent, /refused:905/);
await showLinked({...refusedEnd, responseBodyEarlier: refusedFive, responseBodySnapshots: [refusedFive]});
assert.match(panel.textContent, /Snapshot 5: 30 bytes of the 60 bytes that had arrived\. The receiver did not retain it\./);
assert.match(panel.textContent, /did not retain it \(refused:905\)/);
assert.doesNotMatch(panel.textContent, /retains it/);
assert(!panel.querySelector('.traffic-response-code'), 'a refused snapshot shows no bytes');
const refusedThree = refusedSnapshot('906', 3);
await showLinked({...refusedEnd, responseBodyEarlier: refusedFive, responseBodySnapshots: [refusedFive, refusedThree]});
assert.match(panel.textContent, /Snapshot 5: .*The receiver did not retain it or any earlier snapshot of this response\./);
const unacknowledged = record({artifact_id: '907', byte_size: 30, sha256: 'd'.repeat(64), mime_type: 'text/event-stream'},
  {state: 'partial', partialIndex: 6, bodyLength: '60'});
await showLinked({...refusedEnd, responseBodyEarlier: unacknowledged, responseBodySnapshots: [unacknowledged]});
assert.match(panel.textContent, /Snapshot 6: .*Whether the receiver retains it is not known yet\./);
assert.doesNotMatch(panel.textContent, /retains it, and it is shown below/);
// An index-decided row keeps the withheld note the index carries.
await showLinked({...leftWindow, id: 'left-window-withheld', responseBodyIndex: {...indexBody, case: 'partial', partial_index: 2,
  snapshots_withheld: true}});
assert.match(panel.textContent, /Snapshots.*A snapshot the schedule allowed was withheld/s, 'the index row keeps its withheld note');
// A record-backed index answer for a row whose response left the window opens its bytes.
await showLinked({...leftWindow, id: 'left-window', responseBodyIndex: {...indexBody, artifact_id: jsonArtifact.artifact_id,
  body_length: String(jsonArtifact.byte_size), captured_length: String(jsonArtifact.byte_size), sha256: jsonArtifact.sha256}});
assert.match(panel.textContent, /Retained in full\..*Read from the request index/s);
assert.match(panel.querySelector('.traffic-response-code').textContent, /"challenge"/);

// The reuse states what was retained of its source, and guards the link.
const sourceRow = (body, extra = {}) => reuse({id: 'S7:R42:41', found: true, path: '/r/41', type: 'xhr', response_body: body, ...extra});
const truncated = {...sourceBody, case: 'captured_truncated', body_length: String(20 * 1024 * 1024), captured_length: String(16 * 1024 * 1024)};
await showLinked(sourceRow(truncated));
assert.match(panel.textContent, /Source body.*Truncated: the first 16,777,216 bytes of 20,971,520 bytes are retained\./s);
assert.match(panel.textContent, /What was retained of that request's body is shown here; its state is below\./);
assert.doesNotMatch(panel.textContent, /the bytes Blink held/);
await showLinked(sourceRow({...sourceBody, case: 'unobserved', body_length: '10', captured_length: '10'}));
assert.match(panel.textContent, /Source body.*Not known to be whole: its end was not seen\. 10 bytes are retained\./s);
await showLinked({...sourceRow({...sourceBody, case: 'partial', partial_index: 2, captured_length: '10', body_length: '10',
  record_time_ns: '1500000000'}), firstTimestamp: 3000000000n});
assert.match(panel.textContent, /Partial: snapshot 2 holds 10 bytes of the 10 bytes that had arrived, recorded 1\.5 s before this reuse\./);
await showLinked(sourceRow(sourceBody));
assert.match(panel.textContent, /Source body.*Complete: \d+ bytes\./s);
await showLinked(sourceRow(sourceBody, {mime_type: 'multipart/x-mixed-replace; boundary=x'}));
assert.match(panel.textContent, /Blink holds its last part, while the retained body has every part/);
for (const [reason, pattern] of [['host_differs', /requested from another host/], ['started_after', /started after this reuse/]]) {
  await showLinked(reuse({id: 'S7:R42:41', found: false, reason, response_body: null}));
  assert.match(panel.textContent, pattern, reason);
  assert(!panel.querySelector('.traffic-response-open'), `${reason}: no link is offered`);
}
// Without the index the same guards apply to the loaded rows.
windowRows = [{id: 'S7:R42:41', type: 'xhr', path: 'other.test', hostOnly: true, firstTimestamp: 1n, events: [{}],
  responseStarted: {sequenceNumber: '60', sessionId: '7', processId: 42}, responseBody: record(sourceBytes, {parentEventId: '60'})}];
await showLinked({...reuse(), host: 'cdn.fixture.test', firstTimestamp: 5n});
assert.match(panel.textContent, /requested from another host/);
windowRows = [{...windowRows[0], path: 'cdn.fixture.test', firstTimestamp: 9n}];
await showLinked({...reuse(), host: 'cdn.fixture.test', firstTimestamp: 5n});
assert.match(panel.textContent, /started after this reuse/);
windowRows = [];

// Hex pages by range to the end of the retained body, a window at a time.
const longBinary = new Uint8Array(2 * 1024 * 1024 + 300 * 1024);
for (let offset = 0; offset < longBinary.length; offset += 1) longBinary[offset] = (offset * 7) & 0xff;
longBinary[0] = 0;
const hexRequest = request(record(retain(longBinary, 'application/octet-stream')));
await show(hexRequest);
const hexCode = () => panel.querySelector('.traffic-response-code').textContent;
assert.match(hexCode(), /^00000000  00 07 0e/);
assert.match(notes(), /Hex shows bytes 0 to 262,143 of 2,404,352 bytes/);
assert.equal(panel.querySelector('[data-control="hex-previous"]').getAttribute('aria-disabled'), 'true');
const step = async control => {panel.querySelector(`[data-control="${control}"]`).click(); await settle();};
await step('hex-next');
assert.match(hexCode(), /^00040000  /, 'the next window starts at 256 KiB');
assert.match(notes(), /Hex shows bytes 262,144 to 524,287/);
await press('copy');
await settle();
assert.match(panel.querySelector('.traffic-response-status').textContent, /Copied the hex of bytes 262,144 to 524,287 of 2,404,352 bytes/);
assert.match(copied.at(-1), /^00040000  /);
await step('hex-previous');
assert.match(hexCode(), /^00000000  /);
const hexReads = reads.length;
for (let index = 0; index < 8; index += 1) await step('hex-next');
assert.match(hexCode(), /^00200000  /);
assert.equal(reads.length, hexReads, 'every window comes from the one read of the body');
await step('hex-next');
assert.match(notes(), /Hex shows bytes 2,359,296 to 2,404,351 of 2,404,352 bytes/);
assert.equal(panel.querySelector('[data-control="hex-next"]').getAttribute('aria-disabled'), 'true', 'the last window ends the body');
// The view draws rows as they scroll; Copy holds the whole window.
await press('copy');
assert.match(copied.at(-1).split('\n').at(-1), /^0024aff0  /, 'the last row is the body\'s last 16 bytes');
// Find in Hex counts every row of the body and opens the window of a match.
await step('hex-previous');
for (let index = 0; index < 8; index += 1) await step('hex-previous');
assert.match(hexCode(), /^00000000  /);
const hexFind = panel.querySelector('[data-control="find"]');
hexFind.value = '0024aff0';
hexFind.dispatchEvent(new window.Event('input'));
await until(() => /Hex shows bytes 2,359,296 to 2,404,351/.test(notes()), 'a match in the last window opens it');
assert.equal(panel.querySelector('.traffic-response-count').textContent, '1 of 1');
assert.equal(panel.querySelector('.traffic-response-code mark.is-current')?.textContent, '0024aff0');
hexFind.value = '';
hexFind.dispatchEvent(new window.Event('input'));
await settle();

// Unchanged inputs do not rebuild the panel.
await show(request(record(jsonArtifact)));
const before = panel.firstChild;
view.render(panel, ...current);
assert(panel.firstChild === before, 'an unchanged render keeps its nodes');
assert(renders > 0);
// A parsed preview counts toward the byte budget and goes with its view, so a
// tree cannot outlive the bytes it came from. A low budget makes eviction observable.
{
  const scriptText = `${sourceSyntax}\n${await ui('source_format.js')}\n${await ui('code_view.js')}\n${await ui('source_facts.js')}\n${await ui('traffic_view.js')}\n${await ui('traffic_view_rows.js')}\n${await ui('traffic_view_coverage.js')}\n${await ui('traffic_payload_model.js')}\n${await ui('traffic_payload.js')}\n${await ui('traffic_body_view.js')}\n${(await ui('traffic_response.js')).replace('TRAFFIC_RESPONSE_CACHE_BYTES = 48 * 1024 * 1024', 'TRAFFIC_RESPONSE_CACHE_BYTES = 200')}\nglobalThis.api = {createTrafficResponse, createSourceLayoutWorker};`;
  const small = createContext({window, document, location: {protocol: 'http:'}, console, TextDecoder, TextEncoder, Uint8Array, AbortController, Date,
    setTimeout, clearTimeout, crypto: countedCrypto, btoa, Response, Promise, AbortSignal, URLSearchParams,
    decodePayload: () => '', navigator: {clipboard: {writeText: async () => {}}},
    fetch: async url => {
      reads.push(url);
      const [, id, offset, limit] = /artifacts\/(\d+)\/content\?offset=(\d+)&limit=(\d+)/.exec(url);
      const bytes = blobs.get(id);
      return new Response(bytes.subarray(Number(offset), Number(offset) + Number(limit)));
    }});
  runInContext(scriptText, small);
  let drawn = null;
  const reduced = small.api.createTrafficResponse({getArtifacts: () => state.artifacts, getEvents: () => state.events,
    contentSession: () => state.content, readable: () => true, onChange: () => {if (drawn) reduced.render(panel, ...drawn);},
    request: async () => {throw new Error('unused');},
    worker: small.api.createSourceLayoutWorker({spawn: null, defer: callback => callback()})});
  const render = async doc => {drawn = [request(record(doc)), 'preview']; reduced.render(panel, ...drawn); await settle();};
  const first = retain(JSON.stringify({value: 'a'.repeat(70)}), 'application/json');
  const second = retain(JSON.stringify({value: 'b'.repeat(70)}), 'application/json');
  await render(first);
  await render(second);
  const before = reads.length;
  await render(first);
  assert(reads.length > before, 'The first preview was evicted, because bytes and parsed source together passed the budget');
}
console.log(`PASS traffic response UI: every capture state and body case with its reason, a partial body's arrived bytes and seal, ` +
  `a memory-cache reuse showing and opening the request it names, a service worker's own fetches of the same URL, hex paged by window to the end, artifact join, pretty print by the Oxc layout with token raw ranges or the in-page layout with its reason, wrap/copy/hex, ` +
  `Find counting all 600,000 matches and opening a match in another hex window, JSON tree bound, inert HTML and SVG, signature-checked image, ` +
  `whole verified reads with progress, Cancel and Read the body, integrity and refusal notes ` +
  `(${reads.length} reads; DOM model, not rendered QA)`);
