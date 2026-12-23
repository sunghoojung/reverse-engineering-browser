// The shipped Headers tab (apps/research-ui/traffic_headers.js) against the
// shipped decoder's blocks in a DOM model: hop order, provisional notice,
// retained reads checked by size and SHA-256, Raw and copy, and captured
// markup inserted as text. Not rendered QA.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {createRequire} from 'node:module';
import {runInContext, createContext} from 'node:vm';
import {setImmediate as nextTurn} from 'node:timers/promises';
import {countTextSource} from './count-text-source.mjs';
import {chromiumNamesSource} from './evidence-models-source.mjs';

const require = createRequire(import.meta.url);
const {parseHTML} = require('./ui-startup-deps/node_modules/linkedom');
const source = chromiumNamesSource + (await Promise.all(['traffic_view.js', 'traffic_view_rows.js', 'traffic_view_coverage.js']
  .map(name => readFile(new URL('../apps/research-ui/' + name, import.meta.url), 'utf8')))).join('') +
  countTextSource + await readFile(new URL('../apps/research-ui/traffic_headers.js', import.meta.url), 'utf8');
const {window, document} = parseHTML('<!doctype html><div id="panel"></div>');
const reads = [], copied = [];
const blobs = new Map();
let pendingDigests = 0;
const countedCrypto = {subtle: {digest: (...args) => {
  pendingDigests += 1;
  return globalThis.crypto.subtle.digest(...args).finally(() => {pendingDigests -= 1;});
}}};
const context = createContext({
  window, document, location: {protocol: 'http:'}, console, TextDecoder, Uint8Array, AbortController, Date,
  setTimeout, clearTimeout, crypto: countedCrypto, state: {events: []}, decodePayload: () => 'sensitive_capture_disabled',
  navigator: {clipboard: {writeText: async text => {copied.push(text);}}},
  fetch: async url => {
    reads.push(url);
    const id = /artifacts\/(\d+)\//.exec(url)[1];
    return blobs.has(id) ? new Response(blobs.get(id)) : new Response('', {status: 404});
  }
});
runInContext(`${source};globalThis.api={trafficHeaderLines, trafficHeaderHops, renderTrafficHeaders,
  trafficHeadersLostTotal, trafficHeadersLostLines, trafficHeadersLostNotice, trafficLateHeaderRecords};`, context);
const {api} = context;
const panel = document.getElementById('panel');
const sha = text => createHash('sha256').update(text).digest('hex');
let next = 100;
const block = (kind, source, text, extra = {}) => {
  const id = String(next++);
  blobs.set(id, text);
  return {kind, source, state: 'captured', headerCount: text.split('\r\n').length - 1, blockLength: Buffer.byteLength(text),
    hop: 0, statusCode: kind === 'response' ? 200 : 0, referrerPolicy: source === 'browser' && kind === 'request' ? 'strict-origin-when-cross-origin' : null,
    remoteAddress: kind === 'response' && source === 'browser' ? '127.0.0.1' : null, remotePort: 8443, unattributedBlocks: 0,
    sha256: sha(text), artifactId: id, sequenceNumber: id, sessionId: '7', processId: 42, ...extra};
};
let renders = 0;
const rerender = () => {renders += 1; api.renderTrafficHeaders(panel, request, rerender);};
// SHA-256 runs off the event loop, so no fixed number of turns is sure to outlast
// a digest. Settle once none is pending and the loop has stayed quiet.
const settle = async () => {for (let quiet = 0; quiet < 20;) {await nextTurn(); quiet = pendingDigests ? 0 : quiet + 1;}};

assert.deepEqual(JSON.parse(JSON.stringify(api.trafficHeaderLines(':path: /a\r\nx: y: z\r\n', 2))),
  [{name: ':path', value: '/a'}, {name: 'x', value: 'y: z'}]);
assert.equal(api.trafficHeaderLines('a: b\r\n', 2), null);
assert.equal(api.trafficHeaderLines('a:b\r\n', 1), null);

const markup = '<img src=x onerror=alert(1)>';
const request = {id: 'r', origin: 'live', method: 'GET', path: 'https://echo.test/final', status: 200, hostOnly: false,
  headerBlocks: [
    block('request', 'browser', 'Accept: */*\r\n'),
    block('request', 'network', `:method: GET\r\ncookie: sid=1\r\nx-markup: ${markup}\r\n`),
    block('response', 'browser', 'Location: /final\r\n', {statusCode: 302}),
    block('response', 'network', 'Location: /final\r\nSet-Cookie: a=b\r\n', {statusCode: 302}),
    block('request', 'browser', 'Accept: */*\r\n', {hop: 1}),
    block('response', 'early_hints', 'link: </a.css>; rel=preload\r\n', {hop: 1, statusCode: 103, remoteAddress: null}),
    block('response', 'browser', `X-Large: ${'v'.repeat(200 * 1024)}\r\n`, {hop: 1}),
    {malformed: true, kind: 'request', sequenceNumber: '99'}]};
api.renderTrafficHeaders(panel, request, rerender);
assert.match(panel.textContent, /Loading retained headers/);
await settle();
const sections = [...panel.querySelectorAll('details')];
assert.deepEqual(sections.map(section => section.querySelector('summary').firstChild.textContent),
  ['General', 'Response headers · hop 1 (200)', 'Early hints · hop 1 (103)', 'Request headers · hop 1',
    'Response headers · hop 0 (302)', 'Request headers · hop 0']);
const general = sections[0].textContent;
assert.match(general, /127\.0\.0\.1:8443/);
assert.match(general, /strict-origin-when-cross-origin/);
assert.match(general, /Redirect hops1/);
// A truncated URL names that it is cut and, once loaded, reads whole.
{
  const prefix = 'https://echo.test/final?a=1';
  const cut = {id: 'cut', origin: 'live', method: 'GET', path: prefix, status: 200, hostOnly: false, urlTruncated: true, targetLength: 400,
    fullTarget: {retention: 'retained'}, headerBlocks: []};
  const cutPanel = document.createElement('div');
  const generalText = () => [...cutPanel.querySelectorAll('details')][0].textContent;
  api.renderTrafficHeaders(cutPanel, cut, () => {}, {status: 'loading'});
  assert.match(generalText(), /truncated; the original path and query are 400 bytes; loading the retained full target/);
  api.renderTrafficHeaders(cutPanel, cut, () => {}, {status: 'ready', complete: true, url: 'https://echo.test', text: '/final?a=1&b=2'});
  assert.match(generalText(), /Request URLhttps:\/\/echo\.test\/final\?a=1&b=2/);
  assert.doesNotMatch(generalText(), /truncated/);
  // A URL with no server keeps its start on purpose; past the URL limit one lost its rest.
  for (const [scheme, why] of [[null, /; of a URL with no server the capture keeps the first 116 bytes\)/],
    ['https', /; the full target was not retained: the URL is past the 2 MiB URL limit\)/]]) {
    api.renderTrafficHeaders(cutPanel, {...cut, fullTarget: {scheme, retention: 'not_retained_url'}}, () => {});
    assert.match(generalText(), why);
  }
}
assert.match(panel.textContent, /1 header record is malformed and not shown/);
// Hop 1 has only its provisional block; hop 0 shows what the network sent.
assert.match(sections[3].textContent, /Provisional headers are shown/);
assert.equal(sections[3].dataset.source, 'browser');
assert.doesNotMatch(sections[5].textContent, /Provisional headers/);
assert.equal(sections[5].dataset.source, 'network');
// Hop 0's response is what the network stack received, Set-Cookie included;
// hop 1 has only the browser's copy, which says what Chromium removed.
assert.equal(sections[4].dataset.source, 'network');
assert.doesNotMatch(sections[4].textContent, /Chromium removes/);
assert.equal(sections[1].dataset.source, 'browser');
assert.match(sections[1].textContent, /without Set-Cookie, Set-Cookie2 and Clear-Site-Data, which Chromium removes first/);
assert.equal(panel.querySelectorAll('img').length, 0, 'captured markup is text');
assert(sections[5].textContent.includes(markup));
assert(sections[1].querySelector('.traffic-header-value').textContent.length === 200 * 1024);
// Raw shows the exact block; copy writes the value or the whole block.
const raw = [...sections[4].querySelectorAll('button')].find(button => button.textContent === 'Raw');
raw.dispatchEvent(new window.Event('click'));
assert.equal(raw.getAttribute('aria-pressed'), 'true');
assert.equal(sections[4].querySelector('pre').textContent, 'Location: /final\r\nSet-Cookie: a=b\r\n');
[...sections[4].querySelectorAll('button')].find(button => button.textContent === 'Copy all').dispatchEvent(new window.Event('click'));
sections[5].querySelector('.traffic-header-copy').dispatchEvent(new window.Event('click'));
await settle();
assert.deepEqual(copied, ['Location: /final\r\nSet-Cookie: a=b\r\n', 'GET']);
assert.equal(reads.length, 5, 'one read per shown retained block; a superseded provisional block is not read');
const before = renders;
api.renderTrafficHeaders(panel, request, rerender);
await settle();
assert.equal(renders, before, 'an unchanged view does not reread or rerender');
assert.equal(panel.querySelector('pre')?.textContent, 'Location: /final\r\nSet-Cookie: a=b\r\n', 'Raw survives a refresh');

// A request sent twice, as for a sign-in or a WebSocket on a connection that was
// closed meanwhile, shows both: the last as the request, the one before as earlier.
{
  const twice = {id: 'twice', origin: 'live', type: 'socket', method: 'GET', path: 'wss://echo.test/', status: 101, hostOnly: false, headerBlocks: [
    block('request', 'browser', 'Upgrade: websocket\r\n', {hop: 4}),
    block('request', 'network', 'x-try: 1\r\n', {hop: 4}), block('response', 'network', 'x-ask: 1\r\n', {hop: 4, statusCode: 401}),
    block('request', 'network', 'x-try: 2\r\n', {hop: 4}), block('response', 'network', 'x-done: 1\r\n', {hop: 4, statusCode: 101})]};
  const both = document.createElement('div'), draw = () => api.renderTrafficHeaders(both, twice, draw);
  draw();
  await settle();
  assert.deepEqual([...both.querySelectorAll('details')].slice(1).map(section => [section.querySelector('summary').firstChild.textContent,
    section.querySelector('.traffic-header-row').textContent]), [['Response headers (101)', 'x-done1Copy'], ['Earlier response headers (401)', 'x-ask1Copy'],
    ['Request headers', 'x-try2Copy'], ['Earlier request headers', 'x-try1Copy']]);
}

// A hop without the headers the network sent says why, from the row's
// browser records ("Missing final blocks"); renderer records do not count.
{
  const browser = (type, extra = {}) => ({category: 'network', type, flags: 0, browser_context_id_high: '5',
    browser_context_id_low: '6', ...extra});
  const row = (events, extra = []) => ({id: `m${next}`, origin: 'live', method: 'GET', path: 'https://echo.test/m',
    status: 200, hostOnly: false, events, headerBlocks: [block('request', 'browser', 'Accept: */*\r\n'), ...extra]});
  const cases = [
    [[browser('request_started'), browser('response_started', {flags: 2}), browser('request_completed')], /The HTTP cache answered it without sending a request/],
    [[browser('request_started'), browser('request_failed')], /It failed before the network stack reported the headers it sent/],
    [[browser('request_started', {loader_kind: 2}), browser('response_started'), browser('request_completed')], /Downloads load through the browser's own factory/],
    [[browser('request_started'), browser('response_started', {flags: 4}), browser('request_completed')], /A service worker answered it/],
    // A service worker that answered from its cache answered without the network either.
    [[browser('request_started'), browser('response_started', {flags: 6}), browser('request_completed')], /A service worker answered it/],
    [[browser('request_started'), browser('response_started'), browser('request_completed')], /its factory had no DevTools observer/],
    [[browser('request_started'), {category: 'network', type: 'request_completed', flags: 0, browser_context_id_high: '0', browser_context_id_low: '0'}],
      /The request has not ended/]];
  const rows = [];
  for (const [events, expected] of cases) {
    const missing = row(events);
    rows.push(missing);
    const view = document.createElement('div');
    api.renderTrafficHeaders(view, missing, () => {});
    await settle();
    const section = [...view.querySelectorAll('details')].find(node => node.dataset.section === 'request-0');
    assert.match(section.textContent, /Provisional headers are shown/);
    assert.match(section.textContent, expected);
  }
  // A drop gap of the session while the request ran, of any category, makes
  // a reason drawn from an absence unsure; a cached answer stands. Past the
  // report slack after an ended request a drop does not count.
  {
    const timed = (events, extra = []) => Object.assign(row(events.map(event => ({...event, session_id: '7'})), extra),
      {firstTimestamp: 10n, lastTimestamp: 20n});
    const gapAt = time => ({type: 'gap', category: 'canvas', session_id: '7', monotonic_time_ns: String(time),
      payload: Buffer.from('2').toString('hex')});
    const reasonOf = async (request, gaps) => {
      context.state.events = gaps;
      const view = document.createElement('div');
      api.renderTrafficHeaders(view, request, () => {});
      await settle();
      context.state.events = [];
      return [...view.querySelectorAll('details')].find(node => node.dataset.section === 'request-0').textContent;
    };
    const unexplained = timed([browser('request_started'), browser('response_started'), browser('request_completed')]);
    assert.match(await reasonOf(unexplained, [gapAt(15)]), /A full queue dropped records while this request ran/);
    assert.match(await reasonOf(unexplained, [gapAt(20 + 2000000000)]), /its factory had no DevTools observer/);
    const cachedRow = timed([browser('request_started'), browser('response_started', {flags: 2}), browser('request_completed')]);
    assert.match(await reasonOf(cachedRow, [gapAt(15)]), /The HTTP cache answered it/);
  }
  // An earlier hop without its block is never blamed on the final response.
  const redirected = row([browser('request_started'), browser('request_redirected'), browser('response_started', {flags: 2}),
    browser('request_completed')], [block('request', 'browser', 'Accept: */*\r\n', {hop: 1})]);
  const view = document.createElement('div');
  api.renderTrafficHeaders(view, redirected, () => {});
  await settle();
  const byHop = hop => [...view.querySelectorAll('details')].find(node => node.dataset.section === `request-${hop}`).textContent;
  assert.match(byHop(1), /The HTTP cache answered it/);
  assert.match(byHop(0), /its factory had no DevTools observer/);
  // When a later hop was reported, an earlier hop without a block sent nothing:
  // an internal or cached redirect, never a missing observer.
  const reported = row([browser('request_started'), browser('request_redirected'), browser('response_started'),
    browser('request_completed')], [block('request', 'browser', 'Accept: */*\r\n', {hop: 1}),
    block('request', 'network', ':method: GET\r\n', {hop: 1})]);
  const reportedView = document.createElement('div');
  api.renderTrafficHeaders(reportedView, reported, () => {});
  await settle();
  const hopZero = [...reportedView.querySelectorAll('details')].find(node => node.dataset.section === 'request-0').textContent;
  assert.match(hopZero, /Nothing was sent for this redirect hop: it was an internal redirect, such as an HSTS upgrade/);
  assert.doesNotMatch(hopZero, /DevTools observer/);
  // The footer counts the rows that list a loss, by the parts they list: an
  // answer of the cache or a failure before anything was sent is none.
  const lost = (...pairs) => ({headersLost: pairs.map(([part, reason]) => ({part, reason}))});
  const marked = [lost(['request_headers', 'no_record'], ['sent_cookies', 'no_record']), lost(['request_headers', 'no_record'], ['sent_cookies', 'no_record']),
    lost(['response_headers', 'not_captured_block_limit']), lost(['sent_cookies', 'no_record'])];
  const total = api.trafficHeadersLostTotal([...marked, lost(), {}]);
  const texts = (counted, late) => [...api.trafficHeadersLostLines(counted, late)].map(({text}) => text);
  assert.deepEqual([total.requests, total.cookies_only], [4, 1]);
  assert.equal(api.trafficHeadersLostNotice(total, null), 'Headers lost in 3 requests, cookies in 1');
  assert.equal(api.trafficHeadersLostNotice(api.trafficHeadersLostTotal([marked[3]]), null), 'Cookies lost in 1 request');
  assert.deepEqual(texts(total, null), ['Request headers of 2 requests, sent cookies of 3 requests: no record of them arrived',
    'Response headers of 1 request: too large']);
  assert.deepEqual(texts(api.trafficHeadersLostTotal([marked[0]]), null), ['Request headers and sent cookies of 1 request: no record of them arrived']);
  // Records that came after their request belong to no row: named, not counted.
  const late = api.trafficLateHeaderRecords([row([], [block('request', 'network', 'a: b\r\n', {unattributedBlocks: 2}),
    block('response', 'network', 'a: b\r\n', {unattributedBlocks: 3})]), {cookieLists: [{direction: 'sent', state: 'captured', hop: 0, unattributedLists: 1}]}]);
  assert.deepEqual({...late}, {blocks: 3, lists: 1});
  assert.equal(api.trafficHeadersLostNotice(total, late), 'Headers lost in 3 requests, cookies in 1');
  assert.equal(texts(total, late).at(-1), '3 header sets and 1 cookie list arrived too late to belong to a request');
  // With no row marked the footer still says that they came.
  const none = api.trafficHeadersLostTotal([lost(), {}]);
  assert.equal(api.trafficHeadersLostNotice(none, late), '3 header sets and 1 cookie list too late');
  assert.equal(api.trafficHeadersLostNotice(none, api.trafficLateHeaderRecords(rows)), '');
}

// Integrity failure, refusal and every not-retained state read as sentences.
const wrong = block('request', 'network', 'a: b\r\n');
blobs.set(wrong.artifactId, 'a: c\r\n');
const refused = block('response', 'browser', 'b: c\r\n');
context.state.events = [{type: 'artifact_capture_failed', artifact_id: refused.artifactId, session_id: '7'}];
const states = {id: 's', origin: 'live', method: 'GET', path: 'https://echo.test/', status: 200,
  headerBlocks: [wrong, refused, {...block('request', 'browser', 'x: y\r\n'), hop: 2, state: 'not_captured_session_budget', artifactId: '0'},
    {...block('response', 'browser', 'x: y\r\n'), hop: 2, state: 'not_captured_block_limit', artifactId: '0', sha256: null}]};
const statesRender = () => api.renderTrafficHeaders(panel, states, statesRender);
statesRender();
await settle();
assert.match(panel.textContent, /do not match the recorded SHA-256/);
assert.match(panel.textContent, /receiver refused this block: sensitive_capture_disabled/);
assert.match(panel.textContent, /after 64 MiB of header blocks were retained, a limit of the browser that recorded this session/);
assert.match(panel.textContent, /320 KiB block limit of the browser that recorded this session/);

// Metadata-only and legacy rows say why there is nothing to show.
api.renderTrafficHeaders(panel, {id: 'm', origin: 'live', method: 'GET', path: 'echo.test', status: 200, hostOnly: true, headerBlocks: []}, () => {});
assert.match(panel.textContent, /recorded only in content capture sessions/);
api.renderTrafficHeaders(panel, {id: 'l', origin: 'sample', method: 'GET', path: 'x', status: 200}, () => {});
assert.match(panel.textContent, /no native header record/);
// A request that failed before a response has no status code, but it has a reason.
api.renderTrafficHeaders(panel, {id: 'f', origin: 'live', method: 'GET', path: 'https://echo.test/', status: 'failed', failed: true,
  errorCode: -102, headerBlocks: [block('request', 'browser', 'Accept: */*\r\n')]}, () => {});
await settle();
assert.match(panel.textContent, /Status codeFailed: the server refused the connection · net::ERR_CONNECTION_REFUSED \(-102\)/);
// A partial store read must not state that nothing was retained.
api.renderTrafficHeaders(panel, {id: 'p', origin: 'live', method: 'GET', path: 'https://echo.test/a', status: 200, hostOnly: false, headerBlocks: [], recordsPartial: true}, () => {});
assert.match(panel.textContent, /unknown rather than missing/);
assert.doesNotMatch(panel.textContent, /No header record was retained/);
api.renderTrafficHeaders(panel, {id: 'c', origin: 'live', method: 'GET', path: 'https://echo.test/a', status: 200, hostOnly: false, headerBlocks: []}, () => {});
assert.match(panel.textContent, /No header record was retained/, 'A complete read may still state absence');
console.log('PASS Traffic Headers tab: hops newest first, provisional notice with why each hop lacks the sent headers, footer coverage counts, size and SHA-256 checked reads, raw and copy, ' +
  'text-only values, refusal, integrity and not-retained states, metadata-only and legacy rows (DOM model; not rendered QA)');
