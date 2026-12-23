#!/usr/bin/env node
// Native-only shipped UI contract. Static source checks plus every shipped
// script executed in an offline DOM model; not rendered browser QA. Rendered
// layout/focus acceptance is the separate packaged-app WebKit gate.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile, readdir, access} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {runInContext} from 'node:vm';
import {setImmediate as nextTurn} from 'node:timers/promises';
import {readResearchUiApp, researchUiAppFiles} from './research-ui-app.mjs';
import {readResearchUiStylesheets} from './research-ui-stylesheets.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const ui = join(root, 'apps/research-ui');
const html = await readFile(join(ui, 'index.html'), 'utf8');
const css = await readResearchUiStylesheets(ui);

// State that only a CDP debugger session ever populated. Reading it is dead
// code at best and a silent "unavailable" branch in the shipped UI at worst.
const removedState = ['debuggerSession', 'debuggerError', 'liveScriptContent', 'staleScriptIds', 'selectedScriptId',
  'openScriptIds', 'selectedRuntimeHookRequest', 'selectedCallFrameId', 'pendingSourceLine'];
const removedCalls = ['debuggerAction', 'refreshDebugger', 'scheduleDebuggerRefresh', 'loadScriptContent', 'toggleLineBreakpoint',
  'runExperimentAction', 'runMemoryOriginTrace', 'runCollectionRequest', 'installCapturedClientWorkflow', 'runtimeHooksState',
  'renderRuntimeHookTraffic', 'bindRuntimeFieldTest', 'selectScript',
  'markLiveSourceStale', 'breakpointLinesForSource', 'memoryOriginTraceActive', 'selectedCallFrame',
  'requestsFromDebuggerNetwork', 'trafficRowsForLiveCapture', 'isDebuggerResponse', 'isDebuggerNetwork', 'installApiObservationCatalog',
  'installTrafficCaptureExport', 'installPassiveSecurityReport', 'evidenceDebuggerRequest', 'devtoolsJoinedNativeEvents',
  // Native rows carry no CDP request/response exchange, call sites or live script catalog.
  'trafficExchange', 'createTrafficPane', 'trafficBodyModel', 'trafficHtmlPreview', 'trafficPaneSignature', 'renderTrafficComparison',
  'createTrafficComparisonController', 'syncTrafficComparison', 'trafficCompareRequests', 'openFieldProvenance', 'renderFieldProvenance',
  'decodedFieldCandidate', 'searchDecodedFieldSources', 'renderDecoderFieldOrigin', 'isFieldCallSites', 'vmLiveCatalogMatchesSession', 'vmLiveScriptRank'];
// Data shapes only a CDP session produced. Saved-capture documents keep their
// own captureRecord fields; these are reads of the live Traffic row or catalog.
const removedShapes = [[/\b(?:request|baseline|selected|left|right|value)\??\.exchange\b/, 'a CDP request/response exchange'],
  [/\brequest\??\.initiator\??\.sites\b/, 'CDP initiator call sites'], [/cdp-script|scriptParsed/, 'the live Debugger.scriptParsed catalog'],
  [/source_type\s*===\s*['"]script['"]/, 'a live debugger script source'], [/liveSessionJoined|Live scripts/, 'live script analysis'],
  [/requestSearchScope|Include headers and bodies/, 'request content search']];
const sources = [];
for (const file of (await readdir(ui)).filter(name => name.endsWith('.js')).sort()) {
  sources.push([file, await readFile(join(ui, file), 'utf8')]);
}
for (const [file, source] of sources) {
  assert(!/fetch(?:er)?\s*\(\s*['"`]\/api\/debugger/.test(source), `${file} must not call the removed debugger API`);
  assert(!/new\s+WebSocket\s*\(/.test(source), `${file} must not open a debugger websocket`);
  for (const key of removedState) assert(!new RegExp(`\\bstate\\s*(?:\\?\\.|\\.)\\s*${key}\\b|\\b${key}\\s*:`).test(source), `${file} must not read or declare removed state ${key}`);
  for (const name of removedCalls) assert(!new RegExp(`\\b${name}\\s*\\(`).test(source), `${file} must not call or define removed live control ${name}`);
  for (const [pattern, label] of removedShapes) assert(!pattern.test(source), `${file} must not depend on ${label}`);
}
// Self-test the scanner so a regex typo cannot turn this gate into a no-op.
assert(/\bstate\s*(?:\?\.|\.)\s*debuggerSession\b/.test("x = state.debuggerSession?.network"));
assert(/\bstate\s*(?:\?\.|\.)\s*debuggerSession\b/.test("state?.debuggerSession"));
assert(removedShapes[0][0].test('if (request?.exchange) return request.exchange;') && removedShapes[1][0].test('request.initiator.sites'));
assert(!removedShapes[0][0].test('record.initiator?.sites') && !removedShapes[1][0].test('record.initiator?.sites'), 'saved-capture records stay exportable');

const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]));
for (const id of ['screen-memory', 'screen-experiments', 'debug-resume', 'watch-form', 'source-tab-page', 'source-hook-pivot',
  'collection-run', 'collection-create-context', 'captured-client-review', 'runtime-hook-traffic',
  'request-memory-pivot', 'open-api-catalog', 'api-catalog', 'passive-security', 'passive-security-open', 'traffic-capture-export',
  'request-search-scope', 'request-search-status',
  'inspector-tab-compare', 'traffic-comparison', 'screen-field-provenance', 'decoder-field-origin', 'decoder-find-sources']) {
  assert(!ids.has(id), `${id} must be removed, not hidden`);
}
for (const id of ['screen-sources', 'source-code', 'source-sidebar', 'screen-api-collection', 'screen-vm', 'vm-owned-debugger',
  'native-console-panel', 'captured-export-dialog', 'console-experiment-traffic', 'investigation-source-search',
  'inspector-tab-general', 'exchange-inspector', 'open-captured-export', 'xrefs-dock', 'xrefs-toggle']) {
  assert(ids.has(id), `native/static feature ${id} must remain`);
}
for (const selector of ['.runtime-hook-traffic', '.element-screenshot', '#screen-memory',
  '#screen-experiments', '.source-line.breakpoint', 'data-hooks-open', '.api-catalog', '#api-catalog', '#traffic-capture-export',
  '.traffic-comparison', '.request-search-scope', '.request-search-status', '.field-provenance', '#screen-field-provenance', '.exchange-pane',
  '.exchange-html-preview', '.exchange-tab']) {
  assert(!css.includes(selector), `stylesheet must not keep removed ${selector} rules`);
}
// Screens style their selects with the background shorthand, which clears the
// arrow that tells a select from a text field unless the shared rule holds it.
const selectRule = css.match(/:root select \{([^}]*)\}/)?.[1] ?? '';
for (const property of ['padding-right', 'background-image', 'background-position', 'background-repeat', 'background-size']) {
  assert.match(selectRule, new RegExp(`${property}: [^;]+!important;`), `a screen rule must not clear a select's ${property}`);
}
for (const match of html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/g)) await access(join(ui, match[1]));
for (const file of ['element_screenshot.js', 'local_override_manager.js', 'captured_vm_lab.js', 'request_value_test.js', 'api_catalog.js', 'passive_security.js',
  'traffic_comparison.js', 'field_provenance.js']) {
  await assert.rejects(access(join(ui, file)), {code: 'ENOENT'}, `removed executable asset ${file} must not ship`);
}
const coordinator = await readFile(join(ui, 'macos/LiveSessionCoordinator.swift'), 'utf8');
assert(!/OriginTraceDebuggerTransport|REB_DEBUGGER_TRANSPORT_BINARY|REB_CDP_NETWORK_CAPTURE/.test(coordinator));
console.log('PASS native-only static contract: no removed state reads, live-control calls, markup ids or stylesheet rules');

// Behavior: execute the actual shipped scripts, trap every removed state key,
// then drive each screen and inspect the controls a researcher can reach.
const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const {window, context, forbidden, asyncErrors, release} = loadShippedUi();
context.removedState = removedState;
context.removedReads = [];
assert.equal(runInContext('removedState.filter(key => Object.hasOwn(state, key)).length', context), 0,
  'removed state must not be declared in app_state.js');
runInContext(`for (const key of removedState) Object.defineProperty(state, key, {configurable: true,
  get() { removedReads.push(key); return undefined; }, set() { removedReads.push(key + '='); }});`, context);
const screens = [...new Set([...html.matchAll(/data-screen="([^"]+)"/g)].map(match => match[1]))];
assert(screens.includes('traffic') && screens.includes('sources') && screens.includes('vm'));
for (const screen of screens) runInContext(`showScreen(${JSON.stringify(screen)})`, context, {timeout: 10000});
runInContext(`renderRequests(); renderSources(); renderInspector();
  renderNativeWasmObservations({native_guest_sample_count: 1, native_guest_samples: [{event: {session_id: '1', process_id: 1, sequence_number: '2'},
    instruction_pointer: 0, opcode: 1, instance_id: '1', interpretation: 'explicit-adapter'}], native_wasm_observation_count: 0, native_wasm_observations: []});`,
context, {timeout: 10000});
await nextTurn();
await nextTurn();
assert.deepEqual(context.removedReads, [], 'shipped UI must not read removed debugger/live-script state');

const document = window.document;
// "Request call stack" is the native initiator stack (protocol/native-network-v3.md).
const removedFeature = /breakpoint|paused frame|(?<!request )call stack|step over|step into|cookie import|import cookies|element screenshot|screenshot markup|marker (?:execution|run|fuzz)|run marker|local override|runtime hook|hook pivot|live script|page scripts|find in memory|memory origin/i;
// The pausing vocabulary has a native meaning only inside the debugger
// sidebar (#debugger-sidebar): the statement of the availability
// get_native_debugger reports (data-debugger-native="availability"), and
// sections registered with native: 'pausing' (data-debugger-native="pausing"),
// which present that debugger. Within them only the paused-state words are
// exempt; every other removed feature (cookie import, find in memory
// and the rest) still fails there. A marker anywhere else, or with
// another value, exempts nothing and fails on its own.
const nativeAvailability = '#debugger-sidebar [data-debugger-native="availability"]';
const nativeMarkers = new Set(['availability', 'pausing']);
const nativeExempt = node => {
  const marker = node.closest?.('[data-debugger-native]');
  return Boolean(marker && nativeMarkers.has(marker.dataset.debuggerNative) && marker.parentElement?.closest('#debugger-sidebar'));
};
const nativeMarkerProblems = () => [...window.document.querySelectorAll('[data-debugger-native]')].filter(node => !nativeExempt(node))
  .map(node => `${node.tagName.toLowerCase()}[data-debugger-native="${node.dataset.debuggerNative}"] ${node.textContent.slice(0, 60)}`);
const pausedWords = /breakpoint|paused frame|(?<!request )call stack|step over|step into/gi;
const pausedFree = text => text.replace(pausedWords, ' ');
const reachable = node => {
  const own = nativeExempt(node);
  let text = own ? pausedFree(node.textContent) : node.textContent;
  if (!own) for (const native of node.querySelectorAll?.('[data-debugger-native]') ?? []) if (nativeExempt(native)) text = text.replace(native.textContent, pausedFree(native.textContent));
  const labels = [node.getAttribute('aria-label'), node.getAttribute('title')].filter(Boolean).map(value => own ? pausedFree(value) : value);
  return [text, ...labels].join(' ');
};
// Every element in a native pausing section a researcher could activate must
// be a form control that is really disabled; aria-disabled leaves its handler
// running, and a details element (the browser draws its own toggle when it
// has no summary), a summary, a link, an editable region or any element given
// a role (other than presentation or none) cannot be disabled.
const pausingControls = 'button, input, select, textarea, a[href], details, summary, [tabindex], [role]:not([role="presentation"]):not([role="none"]), [contenteditable]:not([contenteditable="false"])';
const reallyDisabled = control => ['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA'].includes(control.tagName) &&
  (control.disabled === true || Boolean(control.closest('fieldset[disabled]')));
// Only the sidebar's registry writes the marker.
for (const [file, source] of [...sources, ['index.html', html]]) {
  if (file !== 'debugger_sidebar.js') assert(!/data-debugger-native|debuggerNative/.test(source), `${file} must not mark text as native debugger text`);
}
{
  // Self-test: a marker outside the sidebar, or with another value, exempts nothing.
  const outside = window.document.createElement('button');
  outside.dataset.debuggerNative = 'pausing';
  outside.textContent = 'Breakpoints';
  window.document.getElementById('screen-traffic').append(outside);
  const inside = window.document.createElement('span');
  inside.dataset.debuggerNative = 'cdp';
  inside.textContent = 'Step over';
  window.document.getElementById('debugger-sidebar').append(inside);
  assert(!nativeExempt(outside) && removedFeature.test(reachable(outside)), 'self-test: a marker outside the sidebar exempts nothing');
  assert(!nativeExempt(inside) && removedFeature.test(reachable(inside)), 'self-test: an unknown marker value exempts nothing');
  assert.equal(nativeMarkerProblems().length, 2, 'self-test: stray markers are reported');
  outside.remove();
  inside.remove();
  assert.deepEqual(nativeMarkerProblems(), []);
}
for (const id of ['screen-traffic', 'screen-sources', 'screen-vm', 'investigation-navigation']) {
  const screen = document.getElementById(id);
  assert(screen, `missing ${id}`);
  // Hidden descendants count: removed controls must be gone, not hidden.
  for (const control of screen.querySelectorAll('button, summary, [role="tab"], [role="button"], label, h1, h2, h3, h4, section, details, a')) {
    assert(!removedFeature.test(reachable(control)), `${id} exposes a removed CDP control: ${reachable(control).slice(0, 160)}`);
  }
}
for (const button of document.querySelectorAll('nav button, .nav-button')) {
  assert(!removedFeature.test(reachable(button)), `navigation exposes a removed CDP feature: ${reachable(button)}`);
}
// Traffic offers only what native rows carry: Headers and Cookies from native
// header and cookie records, Payload from the native target and request_body
// records, Preview and Response from native response_body records and
// artifacts (protocol/native-network-v3.md), no Compare, content search or
// field trace. Removed globals are absent, not stubbed.
assert.deepEqual([...document.querySelectorAll('#screen-traffic .inspector-tab')].map(tab => tab.dataset.inspectorTab),
  ['general', 'messages', 'headers', 'payload', 'preview', 'response', 'cookies', 'initiator', 'timing', 'signals', 'evidence']);
for (const control of document.getElementById('screen-traffic').querySelectorAll('button, summary, [role="tab"], label, select, option')) {
  assert(!/\bCompare\b|baseline|Include headers and bodies|Field trace/i.test(reachable(control)),
    `Traffic exposes a CDP-only control: ${reachable(control).slice(0, 160)}`);
}
assert.equal(runInContext('typeof renderTrafficRows', context), 'function', 'self-test: shipped globals are visible');
for (const name of ['trafficExchange', 'renderTrafficComparison', 'openFieldProvenance', 'vmLiveCatalogMatchesSession', 'isFieldCallSites']) {
  assert.equal(runInContext(`typeof ${name}`, context), 'undefined', `${name} must not ship`);
}
// A legacy CDP exchange on a row is never rendered or searched.
runInContext(`state.requests = [{id: 'legacy', path: 'legacy.invalid', method: 'GET', status: 200, type: 'xhr', origin: 'live',
  hostOnly: true, tabId: '0', events: [], operation: 'request_completed', time: 1,
  exchange: {response: {state: 'available', text: 'cdp-body-needle', headers: [['x-cdp', 'cdp-header-needle']]}}}];
  state.selectedRequestId = 'legacy'; state.trafficDetailOpen = true; state.inspectorTab = 'compare'; renderInspector();`, context);
assert.equal(runInContext('state.inspectorTab', context), 'general', 'unknown restored tabs fall back to General');
const general = document.getElementById('exchange-inspector').textContent;
assert.match(general, /Response bodies are on the Response tab\./);
assert.doesNotMatch(general, /cdp-body-needle|cdp-header-needle/);
// Response and Preview read native records only, never a CDP exchange.
for (const tab of ['response', 'preview']) {
  runInContext(`state.inspectorTab = ${JSON.stringify(tab)}; renderInspector();`, context);
  const panel = document.getElementById('response-inspector');
  assert.equal(panel.hidden, false, `${tab} shows its panel`);
  assert.equal(panel.getAttribute('aria-labelledby'), `inspector-tab-${tab}`);
  assert.match(panel.textContent, /recorded no response for this request/);
  assert.doesNotMatch(panel.textContent, /cdp-body-needle|cdp-header-needle/);
}
// A row with native records names its exact body case in both tabs: a
// service worker's answer and a memory-cache reuse never read as a missing
// or empty body (protocol/native-network-v3.md "Bodies the proxy never sees").
for (const [fields, pattern] of [[`fromServiceWorker: true`, /Served by a service worker/],
  [`memoryCache: true`, /Reused from the memory cache/]]) {
  for (const tab of ['response', 'preview']) {
    runInContext(`state.requests = [{id: 'native', path: 'cdn.invalid', method: 'GET', status: 200, type: 'img', origin: 'live',
      hostOnly: true, tabId: '0', events: [{}], rank: 5, operation: 'request_completed', time: 1, ${fields}}];
      state.selectedRequestId = 'native'; state.inspectorTab = ${JSON.stringify(tab)}; renderInspector();`, context);
    const panel = document.getElementById('response-inspector');
    assert.match(panel.textContent, pattern, `${tab}: ${pattern}`);
    assert.doesNotMatch(panel.textContent, /Empty body|recorded no response/, `${tab} names the case`);
  }
}
// A memory-cache reuse names the request whose response Blink reused through
// its initiator fields; Initiator shows the reuse's own renderer request and
// names the source apart, never as its initiator.
runInContext(`state.requests = [{id: 'S1:R61:21', path: 'cdn.invalid', method: 'GET', status: 200, type: 'img', origin: 'live',
  hostOnly: true, tabId: '0', rank: 5, memoryCache: true, memoryCacheSource: 'S1:R61:20', operation: 'memory_cache_reuse', time: 1,
  events: [{protocol_version: 3, type: 'memory_cache_reuse', category: 'network', session_id: '1', process_id: 61, request_id: '21',
    frame_id: '7', sequence_number: '5', initiator_process_id: 61, initiator_request_id: 20}]}];
  state.selectedRequestId = 'S1:R61:21'; state.inspectorTab = 'initiator'; renderInspector();`, context);
const initiatorRows = Object.fromEntries([...document.querySelectorAll('#screen-traffic .field-row')]
  .map(row => [row.querySelector('.field-key').textContent, row.querySelector('.field-value').textContent]));
assert.equal(initiatorRows['Renderer request'], '21', 'a reuse shows its own renderer request, not its source');
assert.match(initiatorRows['Reused response of'] ?? '', /^S1:R61:20: Blink reused this request's response; it did not start this load$/);
// Timing gives each recorded step in words and in ms after the first; the
// record's own name and nanoseconds are in the tooltip, never in the row.
const timingRows = fields => {
  runInContext(`state.requests = [{id: 'timed', path: 'cdn.invalid', method: 'GET', status: 200, type: 'img', origin: 'live', hostOnly: true, tabId: '0', rank: 5, ${fields}}];
    state.selectedRequestId = 'timed'; state.inspectorTab = 'timing'; renderInspector();`, context);
  return [...document.querySelectorAll('#screen-traffic .field-row')].map(row => ['.field-key', '.field-value', '.field-type']
    .map(name => row.querySelector(name).textContent).concat(row.querySelector('.field-value').title ?? ''));
};
const step = (type, time, extra = '') => `{type: '${type}', category: 'network', monotonic_time_ns: '${time}'${extra}}`;
const browser = ", browser_context_id_high: '1', browser_context_id_low: '2'";
let timing = timingRows(`firstTimestamp: 849596609954000n, lastTimestamp: 849596611378000n, time: '1.424 ms', operation: 'request_completed',
  events: [${step('request_completed', '849596611378000', browser)}, ${step('request_initiated', '849596609954000')}, ${step('response_started', '849596611312000', browser)}]`);
assert.deepEqual(timing.slice(0, 4), [['Requested', '0.000 ms', 'renderer', 'request_initiated \u00b7 849596609954000 ns on the capture clock'],
  ['Response started', '1.358 ms', 'browser', 'response_started \u00b7 849596611312000 ns on the capture clock'],
  ['Completed', '1.424 ms', 'browser', 'request_completed \u00b7 849596611378000 ns on the capture clock'],
  ['Duration', '1.424 ms', 'total', '1424000 ns']]);
// A row known only from the request index has times, no records.
timing = timingRows("firstTimestamp: 5000000n, lastTimestamp: 9000000n, responseTimestamp: 7000000n, time: 'pending', operation: 'response_started', events: []");
assert.deepEqual(timing.slice(0, 3).map(row => row.slice(0, 2)), [['Request started', '0.000 ms'], ['Response started', '2.000 ms'],
  ['Duration', 'Not known: no end was recorded']]);
for (const row of timing) assert.doesNotMatch(row.slice(0, 3).join(' '), /_/, 'no record name in the row itself');
// Evidence stays Evidence. Selected, it goes back to the tab it came from.
{
  const toggle = document.getElementById('request-evidence-toggle');
  for (const [tab, pressed] of [['evidence', 'true'], ['timing', 'false']]) {
    toggle.click();
    assert.equal(runInContext('state.inspectorTab', context), tab);
    assert.deepEqual([toggle.textContent, toggle.getAttribute('aria-pressed')], ['Evidence', pressed]);
  }
}
// Response and Payload hex page every byte by window, never a fixed first read.
// The Payload tab's hex window is read in traffic_payload_model.js and paged in traffic_payload.js.
// Response shares its body view, in traffic_body_view.js, with a WebSocket message.
const tabParts = {'traffic_payload.js': ['traffic_payload_model.js', 'traffic_payload.js'], 'traffic_response.js': ['traffic_body_view.js', 'traffic_response.js']};
for (const file of ['traffic_response.js', 'traffic_payload.js']) {
  const source = (tabParts[file] ?? [file]).map(part => sources.find(([name]) => name === part)[1]).join('\n');
  assert(/codeViewHexWindow\(/.test(source) && /trafficHexPager\(/.test(source), `${file} hex pages every byte by window`);
  assert(!/formatWasmHex\(|subarray\(0, \w*HEX_BYTES\)/.test(source), `${file} never cuts hex at a fixed read`);
}
// The Headers tab reads native header records only, never a CDP exchange.
runInContext(`state.inspectorTab = 'headers'; renderInspector();`, context);
const headersPanel = document.getElementById('headers-inspector');
assert.equal(headersPanel.hidden, false);
assert.match(headersPanel.textContent, /This row has no native header record/);
assert.doesNotMatch(headersPanel.textContent, /cdp-header-needle/);
// The Cookies tab reads native cookie records only.
runInContext(`state.inspectorTab = 'cookies'; renderInspector();`, context);
const cookiesPanel = document.getElementById('cookies-inspector');
assert.equal(cookiesPanel.hidden, false);
assert.equal(headersPanel.hidden, true);
assert.match(cookiesPanel.textContent, /This row has no native cookie record/);
assert.doesNotMatch(cookiesPanel.textContent, /cdp-header-needle/);
// Its "Show request" opens the row as every other link does: the list scrolls
// to it, however far away. check-traffic-selection-work.mjs covers the focus.
{
  const rowsList = document.getElementById('request-rows');
  const before = runInContext(`({requests: state.requests, id: state.selectedRequestId, detail: state.trafficDetailOpen, tab: state.inspectorTab,
    filter: elements.requestFilter.value, indexActive: trafficIndexActive, cookies: renderTrafficCookies})`, context);
  let scrollTop = 0;
  Object.defineProperties(rowsList, {clientHeight: {configurable: true, value: 480},
    scrollTop: {configurable: true, get: () => scrollTop, set: value => { scrollTop = value; }}});
  rowsList.dataset.rowHeight = '24';
  const open = target => runInContext(`(() => {
    let given = null;
    renderTrafficCookies = (panel, request, rerender, options) => { given = options; };
    state.inspectorTab = 'cookies'; renderInspector();
    return given.openRequest(${JSON.stringify(target)});
  })()`, context);
  const mounted = id => [...rowsList.querySelectorAll('.request-row')].find(row => row.dataset.requestId === id);
  try {
    runInContext(`trafficIndexActive = () => false; elements.requestFilter.value = '';
      state.requests = Array.from({length: 600}, (_, index) => ({...state.requests[0], id: 'far-' + index, firstTimestamp: BigInt(index), time: index}));
      showScreen('traffic'); selectRequest('far-0'); renderRequests();`, context);
    const place = id => runInContext(`state.trafficRenderedView.positionOf(${JSON.stringify(id)})`, context);
    const far = place('far-599') > place('far-0') ? 'far-599' : 'far-0', near = far === 'far-0' ? 'far-599' : 'far-0';
    runInContext(`selectRequest(${JSON.stringify(near)})`, context);
    scrollTop = 0; runInContext('renderRequests()', context);
    assert(mounted(near) && !mounted(far), 'the far row is not drawn yet');
    await open(far);
    assert.equal(runInContext('state.selectedRequestId', context), far);
    const top = place(far) * 24;
    assert(mounted(far) && top >= scrollTop && top + 24 <= scrollTop + 480, 'Show request scrolls the list to its row');
  } finally {
    delete rowsList.clientHeight; delete rowsList.scrollTop; delete rowsList.dataset.rowHeight;
    context.beforeCookies = before;
    runInContext(`renderTrafficCookies = beforeCookies.cookies; trafficIndexActive = beforeCookies.indexActive; elements.requestFilter.value = beforeCookies.filter;
      state.requests = beforeCookies.requests; state.selectedRequestId = beforeCookies.id; state.trafficDetailOpen = beforeCookies.detail;
      state.inspectorTab = beforeCookies.tab; renderRequests(); renderInspector();`, context);
    delete context.beforeCookies;
  }
}
// The Traffic footer counts the rows that lost headers or cookies, each part
// with its reason, and names the records that came too late for any row.
runInContext(`state.lateHeaderRecords = trafficLateHeaderRecords([{headerBlocks: [
  {kind: 'response', source: 'browser', state: 'not_captured_session_budget', hop: 0, unattributedBlocks: 1}]}]);
  renderTrafficWindowStatus(5, 5, false, '', {headersLost: {requests: 3, cookies_only: 1, parts: [
    {part: 'request_headers', reason: 'no_record', requests: 1}, {part: 'response_headers', reason: 'not_captured_session_budget', requests: 1},
    {part: 'sent_cookies', reason: 'no_record', requests: 2}]}});`, context);
// One footer item, whatever the number of reasons: a button whose breakdown
// opens below it and closes with Escape, returning focus to the button.
assert.doesNotMatch(document.getElementById('request-window-status').textContent, /not kept|lost|header set/);
const gapsButton = document.getElementById('request-header-gaps');
const gapsDetail = document.getElementById('request-header-gaps-detail');
assert.equal(gapsButton.hidden, false);
assert.equal(gapsButton.textContent, 'Headers lost in 2 requests, cookies in 1');
assert.equal(gapsButton.getAttribute('aria-controls'), 'request-header-gaps-detail');
assert.equal(gapsButton.getAttribute('aria-expanded'), 'false');
assert.equal(gapsDetail.hidden, true);
gapsButton.dispatchEvent(new window.Event('click'));
assert.equal(gapsButton.getAttribute('aria-expanded'), 'true');
assert.equal(gapsDetail.hidden, false);
assert.deepEqual([...gapsDetail.querySelectorAll('li')].map(item => item.textContent),
  ['Request headers of 1 request, sent cookies of 2 requests: no record of them arrived',
    'Response headers of 1 request: past the limit of an older browser', '1 header set arrived too late to belong to a request']);
assert.deepEqual([...gapsDetail.querySelectorAll('li')].map(item => item.title),
  ['no_record: request_headers ×1, sent_cookies ×2', 'not_captured_session_budget: response_headers ×1', 'unattributed_header_blocks ×1'],
  'each line keeps its recorded reason names');
// Rows that wait for another query's answer keep the count of theirs, open or not.
runInContext(`renderTrafficWindowStatus(null, 5, false, 'reading the request index', {headersLost: null});`, context);
assert.equal(gapsButton.textContent, 'Headers lost in 2 requests, cookies in 1');
assert.equal(gapsDetail.hidden, false);
{
  let focused = null;
  const focus = window.HTMLElement.prototype.focus;
  window.HTMLElement.prototype.focus = function focusTracked() { focused = this; };
  gapsDetail.dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true}), {key: 'Escape'}));
  window.HTMLElement.prototype.focus = focus;
  assert.equal(gapsDetail.hidden, true, 'Escape closes the breakdown');
  assert.equal(gapsButton.getAttribute('aria-expanded'), 'false');
  assert.equal(focused, gapsButton, 'Escape returns focus to the button');
}
runInContext('state.lateHeaderRecords = null; renderTrafficWindowStatus(1, 1, false);', context);
assert.equal(gapsButton.hidden, true, 'no gap, no button');
// Each footer item is its own span, the counts marked to stay on one line,
// and the text reads as the items joined by " · ".
// An item's leading number is kept on the line of the word it counts.
runInContext(`state.captureExclusions = {serviceWorker: 2n};
  renderTrafficWindowStatus(98, 98, true, '', {sizes: {transferred: 98000, resources: 764000}, hiddenInternal: 3});
  state.captureExclusions = null;`, context);
const footerStatus = document.getElementById('request-window-status');
assert.deepEqual([...footerStatus.children].map(item => [item.className, item.textContent]), [['request-window-count', '98 requests · '],
  ['request-window-count', '98.0\u00a0kB transferred · '], ['request-window-count', '764\u00a0kB resources · '],
  ['request-window-count', '3\u00a0browser-internal hidden · '], ['', '2\u00a0service worker requests not recorded · '],
  ['', 'Selection outside filter']]);
assert.equal(footerStatus.textContent, '98 requests · 98.0\u00a0kB transferred · 764\u00a0kB resources · 3\u00a0browser-internal hidden · ' +
  '2\u00a0service worker requests not recorded · Selection outside filter');
// The listed part of the requests is named only while a filter leaves some out.
runInContext('renderTrafficWindowStatus(2, 98, false);', context);
assert.equal(footerStatus.textContent, '2 / 98 requests');
// The totals say how many sizes they leave out, after the counts.
for (const [transferred, resources, text] of [[0, 0, null], [1, 1, '1\u00a0size unknown'], [1200, 1200, '1,200\u00a0sizes unknown'],
  [3, 2, '3\u00a0transfer and 2\u00a0resource sizes unknown'], [0, 1, '1\u00a0resource size unknown']]) {
  runInContext(`renderTrafficWindowStatus(4, 4, false, 'note', {sizes: {transferred: 10, resources: 20,
    transferred_unknown: ${transferred}, resources_unknown: ${resources}}});`, context);
  assert.equal(footerStatus.textContent, `4 requests · 10\u00a0B transferred · 20\u00a0B resources · ${text === null ? '' : `${text} · `}note`);
  if (text !== null) assert.deepEqual([footerStatus.children[3].className, footerStatus.children[3].title],
    ['', 'Left out of the totals: still open, or ended before the browser recorded a size.']);
}
// Payload reads the native body record and target only, never a CDP exchange.
runInContext(`state.inspectorTab = 'payload'; renderInspector();`, context);
const payload = document.getElementById('payload-inspector');
assert.equal(payload.hidden, false);
assert.equal(document.getElementById('exchange-inspector').hidden, true);
assert.match(payload.textContent, /No body record for this request/);
assert.doesNotMatch(payload.textContent, /cdp-body-needle|cdp-header-needle/);
runInContext(`state.inspectorTab = 'general'; renderInspector();`, context);
assert.equal(payload.hidden, true);
assert.equal(document.getElementById('response-inspector').hidden, true);
assert.equal(headersPanel.hidden, true);
assert.equal(cookiesPanel.hidden, true);
assert.equal(runInContext("trafficSearchRequests(state.requests, 'cdp-body-needle').matches.size", context), 0);
// One code view: Payload, Response, Native Console and Analyst share the Sources lexer, theme and layouts.
for (const name of ['createCodeView', 'codeViewColor', 'createCodeLayouts', 'mountCodeEditor']) {
  assert.equal(runInContext(`typeof ${name}`, context), 'function', `${name} ships`);
}
const app = await readResearchUiApp();
for (const [file, pattern] of [['traffic_payload.js', /createCodeView\(/], ['traffic_body_view.js', /createCodeView\(/],
  ['native_console.js', /codeViewColor\(/], ['app.js', /mountCodeEditor\(/]]) {
  assert(pattern.test(file === 'app.js' ? app : sources.find(([name]) => name === file)[1]), `${file} uses the shared code view`);
}
const analystContent = document.getElementById('analyst-content');
assert.equal(analystContent.tagName, 'TEXTAREA', 'Analyst keeps editing in a textarea');
assert(analystContent.parentElement.classList.contains('code-edit'));
assert.equal(document.getElementById('analyst-content-colors').getAttribute('aria-hidden'), 'true', 'the colored mirror is not read twice');
// Traffic mounts only the rows near the view of the list it reads.
runInContext(`state.requests = Array.from({length: 300}, (_, index) => ({id: 'row-' + index, path: 'row-' + index + '.invalid', method: 'GET',
  status: 200, type: 'xhr', origin: 'live', hostOnly: true, tabId: '0', events: [], operation: 'request_completed', time: 1}));
  state.selectedRequestId = null; showScreen('traffic'); renderRequests();`, context);
const mountedRows = document.querySelectorAll('#request-rows .request-row').length;
const listedRows = Number(document.querySelector('#request-rows .request-row')?.getAttribute('aria-setsize') ?? 0);
assert.equal(listedRows, 300);
assert(mountedRows > 0 && mountedRows <= runInContext('TRAFFIC_ROW_UNMEASURED + 2 * TRAFFIC_ROW_OVERSCAN', context), `${mountedRows} of ${listedRows} rows mounted`);
// Guest bytecode buffers are binary: hex view, never decoded text.
assert.equal(runInContext("sourceHexArtifact({kind: 'bytecode_buffer'}) && sourceHexArtifact({kind: 'wasm'}) && !sourceHexArtifact({kind: 'wasm_guest_adapter'})", context), true);
assert.equal(runInContext("sourceSyntaxLabel(sourceSyntaxLanguage({kind: 'bytecode_buffer', mime_type: 'application/octet-stream', url: 'fixture://guest'}))", context), 'Guest bytecode hex');
assert.equal(runInContext("formatWasmHex(new Uint8Array([0, 0x42, 0, 0, 0x3c, 0xff]))", context), '00000000  00 42 00 00 3c ff' + ' '.repeat(32) + '|.B..<.|');
assert(/if \(sourceHexArtifact\(artifact\)\) \{[^}]*artifact\.hexBytes = buffer;/.test(app), 'the artifact loader keeps the bytes of every hex artifact kind for paged hex');
for (const [file, source] of sources.filter(([file]) => ['evidence_package.js', 'investigation_navigation.js', 'investigation_notebook.js'].includes(file))) {
  assert(/['"]bytecode_buffer['"]/.test(source), `${file} must offer the Sources hex view for guest bytecode`);
}
// The launcher's URL says what this session retains. The packaged app starts
// content capture without a dialog, so the titlebar labels it for the session.
const contentLabel = document.getElementById('session-content');
const shell = (mode, requestContent, canvasImages) => runInContext(`state.sessionMode = ${JSON.stringify(mode)};
  state.broker = 'connected'; state.requestContentCaptureEnabled = ${requestContent};
  state.canvasImageCaptureEnabled = ${canvasImages}; renderShellStatus();`, context);
shell('live', true, true);
assert.equal(contentLabel.hidden, false);
assert.equal(contentLabel.textContent, 'Content capture');
assert.match(contentLabel.getAttribute('title'), /request paths, queries and bodies, every response body whole with media and fonts, request and response headers, cookies and Canvas images/);
assert.doesNotMatch(contentLabel.getAttribute('title'), /Budget|16 MiB/, 'a content session names no size limit');
// A session opened from disk is neither "no session" nor an empty "ready".
{
  const labels = () => [document.getElementById('session-mode').textContent, document.querySelector('#capture-state span:last-child').textContent];
  runInContext('globalThis.keptEvents = state.events; state.events = [{}];', context);
  shell('idle', false, false);
  assert.deepEqual(labels(), ['Stored session', 'Stored']);
  assert.match(document.getElementById('session-mode').title, /stored session opened for review/);
  runInContext('state.events = [];', context);
  shell('idle', false, false);
  assert.deepEqual(labels(), ['No session', 'No session'], 'an empty window has one name for itself');
  runInContext('state.events = keptEvents;', context);
}
// The bar's Back names the step it goes to, and is the only way back drawn.
{
  runInContext("showScreen('backtrace'); investigationNavigation.clear(); investigationNavigation.record(); showScreen('tools');", context);
  assert.equal(document.getElementById('investigation-back').textContent, 'Back to Flow');
  assert.equal(document.getElementById('investigation-navigation').hidden, false);
  assert.deepEqual([...document.querySelectorAll('.screen-head button')].map(button => button.getAttribute('aria-label') ?? button.textContent)
    .filter(name => /^(?:←|Back to )/.test(name)), [], 'no screen repeats it in its own head');
  runInContext('investigationNavigation.clear();', context);
}
// The stacked footer's not-kept sentence closes when focus leaves it, on a press
// anywhere else and when the request detail closes or changes, so it never
// stays over the ledger's rows unasked.
{
  const notice = document.getElementById('request-not-kept');
  const toggle = document.getElementById('request-not-kept-toggle');
  const open = () => { runInContext('toggleTrafficNotKept(true)', context); assert.equal(notice.dataset.expanded, 'true'); };
  open();
  const leave = new window.Event('focusout');
  leave.relatedTarget = document.getElementById('request-order');
  notice.dispatchEvent(leave);
  assert.equal(notice.dataset.expanded, 'false', 'focus leaving the notice closes the sentence');
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  open();
  const inside = new window.Event('focusout');
  inside.relatedTarget = document.getElementById('request-not-kept-text');
  notice.dispatchEvent(inside);
  assert.equal(notice.dataset.expanded, 'true', 'focus moving inside the notice keeps it open');
  document.getElementById('request-rows').dispatchEvent(new window.Event('pointerdown', {bubbles: true}));
  assert.equal(notice.dataset.expanded, 'false', 'a press elsewhere closes the sentence');
  open();
  document.getElementById('request-not-kept-text').dispatchEvent(new window.Event('pointerdown', {bubbles: true}));
  assert.equal(notice.dataset.expanded, 'true', 'a press on the sentence keeps it open');
  runInContext(`state.trafficDetailOpen = true; renderInspector();`, context);
  open();
  runInContext(`state.trafficDetailOpen = false; renderInspector();`, context);
  assert.equal(notice.dataset.expanded, 'false', 'closing the request closes the sentence');
  runInContext(`state.trafficDetailOpen = true; renderInspector();`, context);
  assert.equal(notice.dataset.expanded, 'false', 'a request opened again starts with it closed');
  // Beside the footer's header gaps breakdown, each Escape closes only its own.
  const gaps = document.getElementById('request-header-gaps');
  const gapsDetail = document.getElementById('request-header-gaps-detail');
  const escape = target => { const key = new window.Event('keydown', {bubbles: true}); key.key = 'Escape'; target.dispatchEvent(key); };
  const gapsOpen = () => gaps.getAttribute('aria-expanded') === 'true';
  runInContext(`setTrafficHeaderGapsOpen(document.getElementById('request-header-gaps'), document.getElementById('request-header-gaps-detail'), true)`, context);
  open();
  escape(toggle);
  assert.equal(notice.dataset.expanded, 'false', 'Escape on the not-kept button closes the sentence');
  assert.equal(gapsOpen(), true, 'and leaves the header gaps breakdown open');
  open();
  escape(gaps);
  assert.equal(gapsOpen(), false, 'Escape on the header gaps button closes its breakdown');
  assert.equal(notice.dataset.expanded, 'true', 'and leaves the not-kept sentence open');
  runInContext(`setTrafficHeaderGapsOpen(document.getElementById('request-header-gaps'), document.getElementById('request-header-gaps-detail'), true)`, context);
  escape(gapsDetail);
  assert.equal(gapsOpen(), false, 'Escape inside the breakdown closes it');
  assert.equal(notice.dataset.expanded, 'true', 'and not the not-kept sentence');
  gaps.dispatchEvent(new window.Event('pointerdown', {bubbles: true}));
  assert.equal(notice.dataset.expanded, 'false', 'pressing the header gaps button closes the not-kept sentence');
}
// No content limit remains to read or name: the session context carries none.
for (const [file, source] of sources.filter(([file]) => [...researchUiAppFiles, 'app_state.js', 'traffic_view.js', 'traffic_view_rows.js', 'traffic_view_coverage.js'].includes(file))) {
  assert.doesNotMatch(source, /budget_mib|content_limits|sessionContentLimits|response_media/, `${file} reads no content limit`);
}
shell('live', false, true);
assert.equal(contentLabel.hidden, false);
assert.match(contentLabel.getAttribute('aria-label'), /^Content capture: Canvas images$/);
shell('live', false, false);
assert.equal(contentLabel.hidden, true, 'a metadata-only session shows no content label');
shell('demo', true, true);
assert.equal(contentLabel.hidden, true, 'only a live session is labeled');
// Cross-references dock: no work while closed, inert captured names, one window
// of rows, and a stored-evidence window that says it cannot read the backend.
{
  const dock = document.querySelector('#xrefs-dock'), toggle = document.querySelector('#xrefs-toggle');
  assert.equal(dock.hidden, true, 'the cross-references dock starts closed');
  const rows = document.querySelector('#xrefs-rows');
  Object.defineProperty(rows, 'clientHeight', {value: 400}); rows.scrollTop = 0;
  context.__xrefRequests = [];
  context.__xrefDocument = {contract_version: 1, document_kind: 'reb-xrefs', selection: {kind: 'request', status: 'resolved', label: null}, filter: '', snapshot: '42',
    counts: {in: {total: 1, matching: 1}, out: {total: 200, matching: 200}}, gaps: {in: [{reason: 'no-initiator-stack', name: 'No initiator recorded', detail: 'No caller is inferred.'}], out: []},
    pages: {in: {offset: 0, limit: 128, returned: 1, rows: [{direction: 'in', kind: 'parent_event', name: '<img id=xref-injected src=x>', detail: '<b>detail</b>', source: 'network', operation: 'request_started', state: 'observed',
      evidence: {type: 'event', session_id: '7', process_id: 1, sequence_number: '1'}, ids: {session_id: '7', process_id: 1, sequence_number: '1'}, time_ns: '1'}]}, out: {offset: 0, limit: 128, returned: 0, rows: []}},
    coverage: {status: 'complete', scanned_bytes: '42', snapshot_bytes: '42', malformed_records: 0}};
  runInContext(`const __priorFetch = fetch; globalThis.fetch = async (input, init) => {
    if (String(input).startsWith('/api/xrefs')) { __xrefRequests.push(String(input)); return new Response(JSON.stringify(__xrefDocument), {status: 200}); }
    return __priorFetch(input, init); };`, context);
  await nextTurn();
  assert.equal(context.__xrefRequests.length, 0, 'a closed dock must not query cross-references');
  toggle.click();
  await nextTurn();
  assert.equal(dock.hidden, false, 'the toggle opens the dock');
  assert.equal(context.__xrefRequests.length, 0, 'the offline file window has no backend to query');
  assert.match(dock.textContent, /Open Traffic|stored-evidence|no exact retained identity|Select a request/, 'an unavailable selection stays visible text');
  // The pane is measured as it opens, which must not take that text away.
  const laterFrame = context.requestAnimationFrame;
  context.requestAnimationFrame = callback => { callback(); return 0; };
  rows.dispatchEvent(new window.Event('scroll'));
  assert.match(dock.textContent, /Open Traffic|stored-evidence|no exact retained identity|Select a request/, 'and stays after a repaint');
  // Enter on a function in Flow opens it in Sources. Flow's canvas goes away
  // with its screen, so the code has to take the keyboard, but only then.
  const code = document.querySelector('#source-code-wrap');
  let taken = 0;
  code.focus = () => { taken += 1; };
  for (const [holder, expected] of [['#screen-backtrace button', 1], ['#xrefs-toggle', 0]]) {
    taken = 0;
    runInContext("showScreen('backtrace')", context);
    Object.defineProperty(document, 'activeElement', {value: document.querySelector(holder), configurable: true});
    runInContext("showScreen('sources')", context);
    assert.equal(taken, expected, `${holder} had the keyboard when Sources opened`);
  }
  delete document.activeElement; delete code.focus;
  context.requestAnimationFrame = laterFrame;
  toggle.click();
  await nextTurn();
  assert.equal(dock.hidden, true, 'the toggle closes the dock');
  window.location.protocol = 'http:';
  runInContext(`showScreen('traffic'); state.requests = [{id: 'r1', origin: 'live', method: 'GET', path: 'x.test', hostOnly: true, traceable: false}]; state.selectedRequestId = 'r1'; investigationRequestIdentity = () => ({type: 'captured-request', session: '7', process: '1', sequence: '1', request: '5'});`, context);
  // A native request traces whole: Evidence says so, never that Payload's fields were not captured.
  runInContext("state.inspectorTab = 'evidence'; renderFields(); state.inspectorTab = 'general';", context);
  assert.equal(document.querySelector('#field-tree').textContent, 'Tracing starts from the whole request, not from one of its fields. The Payload tab shows its captured query and body.');
  assert.equal(document.querySelector('#request-decoder-pivot').hidden, true, 'no field to decode, so no button that cannot work');
  toggle.click();
  for (let turn = 0; turn < 8; turn += 1) await nextTurn();
  assert.equal(context.__xrefRequests.length, 1, 'one query for one selection');
  assert.match(context.__xrefRequests[0], /kind=request&session_id=7&process_id=1&sequence_number=1&request_id=5/, context.__xrefRequests[0]);
  assert.match(context.__xrefRequests[0], /limit=128/, 'the first page is bounded');
  const mounted = [...dock.querySelectorAll('.xrefs-row')];
  assert(mounted.length > 0 && mounted.length < 200, `only visible rows mount: ${mounted.length}`);
  assert(mounted.some(row => row.textContent.includes('<img id=xref-injected')), 'captured names render as literal text');
  assert.equal(dock.querySelector('#xref-injected'), null, 'captured names never become elements');
  assert(mounted.some(row => row.textContent.includes('No initiator recorded')), 'a missing link is an explicit gap row');
  toggle.click();
  await nextTurn();
  assert.equal(dock.querySelectorAll('.xrefs-row').length, 0, 'closing releases the rows');
  await nextTurn();
  assert.equal(context.__xrefRequests.length, 1, 'closed dock stays idle');

  // A reference opens its exact stored record, wherever in the session it is.
  // Until it is found, and when it is not, the workspace and the dock stay.
  const turns = async () => { for (let turn = 0; turn < 12; turn += 1) await nextTurn(); };
  const text = Buffer.from('Date.now'), record = {protocol_version: 3, session_id: '7', sequence_number: '4', monotonic_time_ns: '4000', navigation_id: '0', frame_id: '0',
    artifact_id: '0', parent_event_id: '0', request_id: '0', process_id: 1, thread_id: 1, browser_context_id_high: '0', browser_context_id_low: '0', tab_id: 1,
    initiator_request_id: 0, initiator_process_id: 0, encoded_data_length: '0', decoded_body_length: '0', status_code: 0, error_code: 0, resource_type: 0, flags: 0,
    category: 'runtime', type: 'api_call', payload_encoding: 'hex', payload_size: text.length, payload: text.toString('hex'), payload_truncated: false};
  context.__xrefDocument = {...context.__xrefDocument, gaps: {in: [], out: []}, counts: {in: {total: 1, matching: 1}, out: {total: 0, matching: 0}},
    pages: {in: {offset: 0, limit: 128, returned: 1, rows: [{...context.__xrefDocument.pages.in.rows[0], name: 'Date.now', source: 'runtime', operation: 'api_call',
      evidence: {type: 'event', session_id: '7', process_id: 1, sequence_number: '4', category: 'runtime', request_id: '0'}}]}, out: {offset: 0, limit: 128, returned: 0, rows: []}}};
  context.__records = []; context.__recordReads = [];
  runInContext(`state.eventStoreEnd = '900'; const __xrefFetch = fetch; globalThis.fetch = async (input, init) => {
    if (!String(input).startsWith('/api/events?')) return __xrefFetch(input, init);
    __recordReads.push(String(input)); await __recordGate;
    return new Response(JSON.stringify({count: __records.length, events: __records, network_events: [], event_window: {scan_start: '0'},
      query: {store_end: '900', limited: false, budget_exhausted: false, malformed_lines: 0, next_before: null, next_after: '900'}}), {status: 200}); };`, context);
  const screenOf = () => runInContext('investigationScreen()', context), selectedOf = () => runInContext('evidenceWorkspace.selectedEvent()', context);
  const openFirst = () => { rows.dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}), {key: 'Home'}));
    rows.dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}), {key: 'Enter'})); };
  let openGate; context.__recordGate = new Promise(resolve => { openGate = resolve; });
  toggle.click(); await turns();
  const query = context.__xrefRequests.length;
  openFirst(); await turns();
  assert.match(dock.textContent, /Finding event 4 in the stored session…/, 'a read of the stored session is stated in the dock');
  assert.match(context.__recordReads[0], /session_id=7&process_id=1&sequence_number=4&/);
  assert.equal(screenOf(), 'traffic', 'the workspace waits for the record');
  openGate(); await turns();
  assert.match(dock.textContent, /Event 4 of process 1 is not in the stored session\. Nothing was opened\./, 'a missing record is refused where it was asked for');
  assert.equal(screenOf(), 'traffic');
  context.__records = [record]; openFirst(); await turns();
  assert.equal(screenOf(), 'evidence'); assert.equal(selectedOf()?.sequence_number, '4', 'the exact record is selected, not the newest one');
  assert.doesNotMatch(dock.textContent, /Finding event|Nothing was opened/);
  assert.equal(context.__xrefRequests.length, query, 'the dock keeps the selection its reference belongs to');
  assert(dock.querySelector('.xrefs-row').textContent.includes('Date.now'));
  toggle.click(); await nextTurn();
  window.location.protocol = 'file:';
}

// Debugger sidebar (debugger_sidebar.js, docs/product/native-debugger-v1.md):
// a closed sidebar asks nothing, its labels come from get_native_debugger,
// pausing is one stated availability and never a control, captured names stay
// text, only rows in view mount, and an observed frame scopes the Sources tree.
{
  // The registry first and the mount file, which calls into the others, last.
  const sidebarScripts = [...html.matchAll(/<script src="(debugger_sidebar\w*\.js)"><\/script>/g)].map(match => match[1]);
  assert.equal(sidebarScripts[0], 'debugger_sidebar.js', 'the section registry loads before its parts');
  assert.equal(sidebarScripts.at(-1), 'debugger_sidebar_mount.js', 'the sidebar mounts after all its parts');
  const sidebarAssets = [...sidebarScripts, 'debugger_sidebar.css'];
  for (const [path, assets] of [['scripts/build-research-app.sh', sidebarAssets],
    ['apps/origin-trace-backend/src/app.rs', sidebarAssets.map(asset => `"${asset}"`)],
    ['apps/research-ui/macos/OriginTraceApp.swift', sidebarAssets.map(asset => `/${asset}`)]]) {
    const text = await readFile(join(root, path), 'utf8');
    for (const asset of assets) assert(text.includes(asset), `${path} ships ${asset}`);
  }
  const sidebar = document.querySelector('#debugger-sidebar'), toggle = document.querySelector('#source-debugger-toggle');
  assert.equal(sidebar.hidden, true, 'the debugger sidebar starts closed');
  context.__debuggerRequests = [];
  const site = {script_id: 7, position: 40, function_start: 40};
  const record = (index, type, detail, extra = {}) => ({type, session_id: '1', process_id: 42, frame_id: index % 2 ? '7101' : '200',
    sequence_number: String(5000 - index), parent_event_id: '0', request_id: '0', monotonic_time_ns: String(1e9 + index), detail,
    stack: {state: 'no_script', total_depth: 0, recorded: 0, async_frames: 0, digest: null, innermost: null}, ...extra});
  // One row fails the sidebar's own checks: it is counted, never shown.
  const records = Array.from({length: 128}, (_, index) => index === 9 ? record(index, 'timer_observation', {}, {sequence_number: 'x'}) : index === 3
    ? record(index, 'listener_dispatch', {rule: 0, target: 'element', node_type: 1, listener: site, event_type: '<img/src=x/onerror=f()>'})
    : index === 5 ? record(index, 'request_watch_match', {rule: 0, method_matched: true}, {request_id: '77', parent_event_id: '4000'})
      : record(index, 'timer_observation', {phase: 'fired', kind: 'timeout', string_callback: false, timer_id: index, delay_ms: 0, callback: site}));
  const observed = Array.from({length: 40}, (_, index) => ({session_id: '1', process_id: 42, frame_id: String(index ? 7100 + index : 200),
    last_sequence: String(9000 - index), records: 60}));
  const answer = (overrides = {}) => ({contract_version: 1, availability: 'unsupported', reason: 'browser_debugger_unsupported',
    experiment_flag: '--reb-native-debugger', policy: 'proposed_pending_approval', detectable: true, lease_limit_ms: 60000, lease: null,
    paused: false, breakpoints: [], threads: {console: 'idle', frames: [{target_id: '22', label: 'top #22', origin: 'https://a.test', frame: 'top', out_of_process: false}],
      workers: [{kind: 'dedicated_worker', session_id: '1', process_id: 42, context_id: '9001', last_sequence: '12', requests: 3}], observed},
    watch: {state: 'none', armed: null, kept: null}, observations: records, observations_malformed: 2,
    observations_query: {type: null, thread: null, scope: 'bounded_range', direction: 'backward', limit: 128, returned: 128, store_end: '9000',
      next_after: '9000', next_before: '4000', limited: true, budget_exhausted: false},
    observation_budget_gaps: [{session_id: '1', process_id: 42, frame_id: '7101', sequence_number: '9001'}], ...overrides});
  context.__debuggerAnswer = () => answer();
  context.__stackAnswer = () => ({status: 'recorded', request: {session_id: '1', process_id: 42, sequence_number: '4997'}, state: 'no_script', frames: [],
    observation: {type: 'listener_dispatch', detail: {}, site: {index: 0, kind: 'javascript', script_id: 7, position: 40, function_position: 40,
      resolution: {status: 'resolved', artifact_id: '350', url: 'https://app.test/handlers.js', artifact_line: 2, artifact_column: 9, line: 2, column: 9, function_name: 'onTap'}}}});
  runInContext(`const __debuggerPriorFetch = fetch; globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (!url.startsWith('/api/native-debugger') && !url.startsWith('/api/request-stack')) return __debuggerPriorFetch(input, init);
    __debuggerRequests.push(url);
    const body = url.startsWith('/api/native-debugger') ? __debuggerAnswer() : __stackAnswer();
    if (body instanceof Error) throw body;
    return new Response(JSON.stringify(body), {status: 200});
  };`, context);
  const settle = async () => { for (let turn = 0; turn < 10; turn += 1) await nextTurn(); };
  window.AbortSignal ??= AbortSignal;
  const click = node => node.dispatchEvent(new window.Event('click', {bubbles: true}));
  // The kind menu, chosen as a change of the select's value.
  const chooseKind = kind => {
    const select = sidebar.querySelector('.debugger-kind-select');
    [...select.options].find(option => option.value === kind).selected = true;
    select.dispatchEvent(new window.Event('change', {bubbles: true}));
  };
  runInContext(`showScreen('sources')`, context);
  await settle();
  assert.equal(context.__debuggerRequests.length, 0, 'a closed sidebar makes no requests');
  toggle.click();
  await settle();
  assert.equal(sidebar.hidden, false, 'the toggle opens the sidebar');
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  assert.equal(document.querySelector('#source-sidebar').hidden, true, 'Details and the debugger share one column');
  assert.equal(context.__debuggerRequests.length, 0, 'the offline file window has no backend to ask');
  assert.match(sidebar.querySelector('.debugger-sidebar-status').textContent, /No backend serves this window/);
  toggle.click();
  window.location.protocol = 'http:';
  toggle.click();
  await settle();
  assert.match(context.__debuggerRequests[0], /^\/api\/native-debugger\?limit=128$/, context.__debuggerRequests[0]);
  const sectionIds = () => [...sidebar.querySelectorAll('.debugger-section')].map(node => node.dataset.debuggerSection);
  assert.deepEqual(sectionIds().slice(0, 4), ['threads', 'watch-rules', 'observations', 'pausing'], 'the phase 1 sections come first');
  const rows = [...sidebar.querySelectorAll('#debugger-observations .debugger-list-row')];
  assert(rows.length > 0 && rows.length < 40, `only rows in view mount: ${rows.length} of 128`);
  assert.equal(rows[0].getAttribute('aria-setsize'), '127');
  assert(rows.some(row => row.textContent.includes('<img/src=x/onerror=f()> listener on element')), 'a captured event type renders as text');
  assert.equal(sidebar.querySelector('img'), null, 'captured names never become elements');
  for (const text of [/3 records in these reads were malformed/, /Renderer 42, from an earlier build, reached its 1,024 observation records in frame 7101/]) {
    assert.match(sidebar.querySelector('.debugger-observation-notes').textContent, text);
  }
  const threadRows = sidebar.querySelectorAll('#debugger-threads .debugger-list-row');
  assert(threadRows.length > 0 && threadRows.length < 42, `thread rows mount by view: ${threadRows.length} of 42`);
  // Pausing is one statement of the reported availability, with no control.
  const statement = sidebar.querySelector(nativeAvailability);
  assert.equal(statement.dataset.availability, 'unsupported');
  assert.equal(statement.closest('[data-debugger-section]').dataset.debuggerSection, 'pausing');
  assert.match(statement.textContent, /^Off\. This session did not turn on the pausing debugger experiment, so nothing is attached or paused\./);
  // The reason code stays readable beside the policy, not inside the sentence.
  const reason = [...statement.closest('.debugger-section-body').querySelectorAll('.debugger-fields dt')].find(term => term.textContent === 'Reason');
  assert.equal(reason?.nextElementSibling?.textContent, 'browser_debugger_unsupported');
  assert.equal(statement.querySelectorAll('button, input, select, textarea, a, summary, [tabindex]').length, 0, 'the pausing state is text');
  assert.equal(document.querySelectorAll(nativeAvailability).length, 1, 'the availability statement appears once');
  // Outside native sections the paused-state words never appear, and inside
  // them only those words. While the backend reports the debugger anything but
  // available, or the sidebar's last read is not ready, every control in a
  // native pausing section's body is a really disabled form control.
  const checkVocabulary = () => {
    for (const control of sidebar.querySelectorAll('button, summary, [role="option"], label, h1, h2, h3, h4, section, details, a')) {
      assert(!removedFeature.test(reachable(control)), `the debugger sidebar implies a CDP control: ${reachable(control).slice(0, 160)}`);
    }
    assert.deepEqual(nativeMarkerProblems(), [], 'native debugger markers appear only inside the sidebar, with a known value');
    if (sidebar.querySelector(nativeAvailability)?.dataset.availability === 'available' && sidebar.dataset.state === 'ready') return;
    for (const section of sidebar.querySelectorAll('.debugger-section[data-debugger-native="pausing"]')) {
      for (const body of section.querySelectorAll(':scope > .debugger-section-body')) {
        for (const control of body.querySelectorAll(pausingControls)) {
          assert(reallyDisabled(control),
            `every control of ${section.dataset.debuggerSection} stays disabled while the debugger is unsupported: ${control.tagName} ${control.textContent.slice(0, 60)}`);
        }
      }
    }
  };
  checkVocabulary();
  // A record opens its own resolved frame in Sources.
  context.__opened = [];
  runInContext(`var __selectArtifact = selectArtifact; selectArtifact = (...args) => { __opened.push(args); return true; };`, context);
  click(sidebar.querySelector('#debugger-observations .debugger-list-row[data-kind="listener_dispatch"]'));
  await settle();
  assert.match(context.__debuggerRequests.at(-1), /^\/api\/request-stack\?session_id=1&process_id=42&observation_sequence=4997$/);
  const open = sidebar.querySelector('.debugger-open-source');
  assert.equal(open?.textContent, 'Open onTap @ handlers.js:2:9');
  for (const text of ['Operation', 'listener_dispatch', 'Category', 'runtime', 'Time', 'Source', 'renderer process 42, frame 7101', 'sequence 4997']) {
    assert(sidebar.querySelector('.debugger-detail').textContent.includes(text), `details name ${text}`);
  }
  open.click();
  assert.equal(JSON.stringify(context.__opened), JSON.stringify([['350', 1, {column: 8}]]), 'Sources opens at the one-based resolved line and column');
  runInContext(`selectArtifact = __selectArtifact;`, context);
  // A failed stack read says why and is not retried until its pause has passed.
  context.__stackAnswer = () => new Error('store offline');
  const stackReads = () => context.__debuggerRequests.filter(url => url.startsWith('/api/request-stack')).length;
  const readsBefore = stackReads();
  click(sidebar.querySelector('#debugger-observations .debugger-list-row[data-kind="timer_observation"]'));
  await settle();
  assert.equal(stackReads(), readsBefore + 1, 'one read per record, not a loop');
  assert.match(sidebar.querySelector('.debugger-detail').textContent, /Positions unavailable: store offline/);
  // A watched request opens its Traffic row only when that exact row is loaded.
  click(sidebar.querySelector('#debugger-observations .debugger-list-row[data-kind="request_watch_match"]'));
  await settle();
  [...sidebar.querySelectorAll('.debugger-detail button')].find(button => button.textContent === 'Open request in Traffic').click();
  await settle();
  assert.match(sidebar.querySelector('.debugger-detail').textContent, /Request 77 of renderer 42 is not among the Traffic rows loaded now/);
  // An observed frame scopes Observations and the Sources tree by exact identity.
  click(sidebar.querySelector('#debugger-threads .debugger-list-row[data-key="F:1:42:200"]'));
  await settle();
  assert.match(context.__debuggerRequests.at(-1), /^\/api\/native-debugger\?limit=128&session_id=1&process_id=42&frame_id=200$/, context.__debuggerRequests.at(-1));
  const scope = runInContext('RebDebuggerSidebar.sourceScope()', context);
  assert.equal(scope.includes({session_id: '1', frame_id: '200'}), true);
  assert.equal(scope.includes({session_id: '1', frame_id: '2000'}), false);
  assert.equal(scope.includes({session_id: '2', frame_id: '200'}), false);
  assert.match(document.querySelector('#source-tree').textContent, /Frame 200 of session 1, selected in Debugger Threads/);
  // A malformed or failed read keeps the last understandable evidence.
  for (const [body, text, why] of [[{contract_version: 2}, 'Malformed answer: an unknown contract version', /^The answer was not used\. Showing what was read at /],
    [new Error('offline'), 'Disconnected: offline', /^Showing what was read at .+\. Reading again every \d+ seconds\.$/]]) {
    context.__debuggerAnswer = () => body;
    chooseKind('timer_observation');
    await settle();
    assert.equal(sidebar.querySelector('.debugger-status-state').textContent, text);
    assert.match(sidebar.querySelector('.debugger-status-time').textContent, /^last read /);
    assert.match(sidebar.querySelector('.debugger-sidebar-status').title, why);
    assert(sidebar.querySelectorAll('#debugger-observations .debugger-list-row').length > 0, 'rows stay after a failed read');
    assert.equal(sidebar.querySelector('[data-debugger-section="threads"]').dataset.stale, 'true', 'a stale section says so');
  }
  // Arming goes through the Console's live document only, and invalid rules send nothing.
  // The stub Console arms the way the renderer confirms: later reads report the set.
  // A kept scope is the armed set without DOM rules, named by the browser.
  context.__debuggerAnswer = () => {
    const rules = context.__debuggerArmed ? JSON.parse(context.__debuggerArmed) : null;
    const {dom, ...keptRules} = rules ?? {};
    return answer(rules ? {watch: {state: context.__debuggerNavigated ? 'none' : 'armed',
      armed: context.__debuggerNavigated ? null : {session_id: '5', target_id: '22', rules},
      kept: context.__debuggerKept ? {session_id: '5', target_id: '22', origin: 'https://a.test', frame: 'top', rules: keptRules} : null}} : {});
  };
  context.__watchCalls = [];
  context.__keepCalls = [];
  runInContext(`globalThis.RebNativeConsole = {liveDocument: () => ({session_id: '5', target_id: '22', label: 'top #22'}),
    watch: async (rules, keep) => { __watchCalls.push(JSON.stringify(rules)); __keepCalls.push(Boolean(keep));
      globalThis.__debuggerArmed = rules ? JSON.stringify(rules) : null; globalThis.__debuggerKept = Boolean(rules && keep);
      return {status: 'ok', text: 'Armed', ...(keep ? {kept: {origin: 'https://a.test', frame: 'top'}} : {})}; }};`, context);
  chooseKind('all');
  await settle();
  const form = sidebar.querySelector('.debugger-watch-form');
  assert(form, 'a live Console document offers the rules form');
  assert.equal(form.querySelector('.debugger-arm').textContent, 'Arm on document 22');
  form.querySelector('textarea').value = 'POST /api/x\n/collect';
  form.querySelector('input[type="text"]').value = 'click, submit';
  form.querySelector('input[type="checkbox"]').checked = true;
  form.querySelector('select').value = 'uncaught';
  form.dispatchEvent(new window.Event('submit', {cancelable: true}));
  await settle();
  assert.deepEqual(context.__watchCalls.map(text => JSON.parse(text)), [{requests: [{method: 'POST', url_contains: '/api/x'}, {url_contains: '/collect'}],
    events: ['click', 'submit'], timers: true, csp: false, exceptions: 'uncaught', dom: []}]);
  assert.match(form.querySelector('.debugger-watch-result').textContent, /Armed on document 22/);
  // Where a rule is armed, what it cannot observe is said (protocol/native-debugger-observation-v1.md).
  for (const limit of [/^Main thread of armed documents only/, /never workers or other documents/, /Navigation clears these rules/,
    /kept rules arm later documents from their first script/, /not ones already open\.$/]) {
    assert.match(form.querySelector('.debugger-watch-limits').textContent, limit);
  }
  // Keep names the document's own origin and frame kind, and the browser's
  // answer says what it kept; the scope outlives the document's navigation.
  const keep = form.querySelector('.debugger-keep input');
  assert.equal(form.querySelector('.debugger-keep-text').textContent, 'Keep for every later https://a.test top-frame document');
  assert.equal(keep.checked, false, 'nothing kept yet');
  keep.checked = true;
  form.dispatchEvent(new window.Event('submit', {cancelable: true}));
  await settle();
  assert.deepEqual(context.__keepCalls, [false, true]);
  assert.match(form.querySelector('.debugger-watch-result').textContent, /Kept for every later https:\/\/a\.test top-frame document/);
  assert.match(sidebar.querySelector('.debugger-watch-state').textContent, /Kept for every later https:\/\/a\.test top-frame document from document 22/);
  context.__debuggerNavigated = true;
  chooseKind('all');
  await settle();
  const navigated = sidebar.querySelector('.debugger-watch-state').textContent;
  assert.match(navigated, /No Console document holds rules of its own now/);
  assert.match(navigated, /Kept for every later https:\/\/a\.test/);
  assert.match(navigated, /click, submit/, 'the kept rules are listed once no armed set shows them');
  assert.doesNotMatch(navigated, /DOM mutations/, 'a scope never holds DOM rules');
  assert.equal(form.querySelector('.debugger-arm').disabled, false);
  const clear = [...form.querySelectorAll('button')].find(button => button.textContent === 'Clear rules');
  assert.equal(clear.disabled, false, 'Clear forgets a kept scope after its document navigated');
  click(clear);
  await settle();
  assert.equal(context.__watchCalls.at(-1), 'null', 'Clear sends unwatch');
  assert.match(sidebar.querySelector('.debugger-watch-state').textContent, /No rules armed/);
  context.__debuggerNavigated = false;
  form.querySelector('input[type="text"]').value = 'x'.repeat(28);
  form.dispatchEvent(new window.Event('submit', {cancelable: true}));
  await settle();
  assert.equal(context.__watchCalls.length, 3, 'invalid rules send nothing');
  assert.match(form.querySelector('.debugger-watch-result').textContent, /At most 64 event types/);
  runInContext(`delete globalThis.RebNativeConsole;`, context);
  // The registry: later sections join in order; malformed ones are refused.
  assert.throws(() => runInContext(`RebDebuggerSidebar.addSection({id: 'Bad id', title: 'x', order: 1, render() {}})`, context), /lowercase/);
  assert.throws(() => runInContext(`RebDebuggerSidebar.addSection({id: 'later', title: 'x', order: 1, native: 'cdp', render() {}})`, context), /native must be pausing/);
  // A native section may name what it presents. While unsupported, an enabled
  // control in it fails whatever it is called; disabled, the section passes.
  runInContext(`RebDebuggerSidebar.addSection({id: 'later', title: 'Paused frames', order: 55, native: 'pausing', render(body) {
    body.textContent = 'from the registry';
    const go = document.createElement('button'); go.textContent = 'Go'; body.append(go);
  }})`, context);
  assert.throws(checkVocabulary, /every control of later stays disabled/, 'self-test: an enabled control in a pausing section fails');
  // Self-tests: no control escapes by aria-disabled, a role, a nested summary
  // or an editable region, and only paused-state words are exempt.
  for (const [label, make, failure] of [
    ['an aria-disabled button', "const b = document.createElement('button'); b.textContent = 'Go'; b.setAttribute('aria-disabled', 'true'); b.addEventListener('click', () => {}); body.append(b);", /stays disabled/],
    ['a div with role button', "const d = document.createElement('div'); d.setAttribute('role', 'button'); d.textContent = 'Go'; body.append(d);", /stays disabled/],
    ['a nested summary', "const d = document.createElement('details'); const m = document.createElement('summary'); m.textContent = 'More'; d.append(m); body.append(d);", /stays disabled/],
    ['a details element with no summary', "const d = document.createElement('details'); d.textContent = 'More'; body.append(d);", /stays disabled/],
    ['an editable region', "const d = document.createElement('div'); d.setAttribute('contenteditable', 'true'); body.append(d);", /stays disabled/],
    ['a tab', "const d = document.createElement('div'); d.setAttribute('role', 'tab'); body.append(d);", /stays disabled/],
    ...['link', 'menuitem', 'switch', 'radio', 'treeitem'].map(role => [`a div with role ${role}`,
      `const d = document.createElement('div'); d.setAttribute('role', '${role}'); d.textContent = 'Go'; d.addEventListener('click', () => {}); body.append(d);`, /stays disabled/]),
    ['another removed feature', "const b = document.createElement('button'); b.textContent = 'Import cookies'; b.disabled = true; body.append(b);", /implies a CDP control/]]) {
    runInContext(`RebDebuggerSidebar.addSection({id: 'later', title: 'Paused frames', order: 55, native: 'pausing', render(body) {
      body.textContent = 'from the registry'; ${make}
    }})`, context);
    assert.throws(checkVocabulary, failure, `self-test: ${label} in a pausing section fails`);
  }
  const remove = runInContext(`RebDebuggerSidebar.addSection({id: 'later', title: 'Paused frames', order: 55, native: 'pausing', render(body) {
    body.textContent = 'from the registry';
    const step = document.createElement('button'); step.textContent = 'Step over'; step.disabled = true; body.append(step);
  }})`, context);
  assert.match(sidebar.querySelector(nativeAvailability).textContent,
    /The controls in .*Paused frames.* sections? stay disabled\./,
    'the Pausing statement names the native sections registered');
  const ids = sectionIds();
  assert(ids.indexOf('pausing') < ids.indexOf('later'), `sections join by order: ${ids}`);
  // The built-in sections cannot be replaced, so the statement stays.
  for (const id of ['threads', 'watch-rules', 'observations', 'pausing']) {
    assert.throws(() => runInContext(`RebDebuggerSidebar.addSection({id: '${id}', title: 'x', order: 1, render() {}})`, context), /built-in section/);
  }
  const later = sidebar.querySelector('[data-debugger-section="later"]');
  assert.match(later.textContent, /from the registry/);
  assert.equal(later.dataset.debuggerNative, 'pausing', 'a native section is marked for the guards');
  checkVocabulary();
  remove();
  assert.equal(sidebar.querySelector('[data-debugger-section="later"]'), null, 'a removed section leaves');
  assert.doesNotMatch(sidebar.querySelector(nativeAvailability).textContent, /Paused frames/,
    'a removed native section is no longer named');
  // A request a watch rule matched is marked on its Traffic row and in General
  // with its rule, captured text stays text, and Show in debugger opens its
  // observation: Sources, the Requests kind, the record chosen, and an
  // observed-frame scope that would hide it cleared.
  runInContext(`showScreen('traffic'); state.requests = [{id: 'watched', path: '<img id=watch-injected src=x>', method: 'POST', status: 200, type: 'xhr',
    origin: 'live', hostOnly: true, tabId: '0', events: [], details: [], operation: 'request_completed', time: 1,
    watch: {sessionId: '1', processId: 42, sequenceNumber: '4995', frameId: '7101', rule: 0, methodMatched: true}},
    {id: 'plain', path: 'plain.invalid', method: 'GET', status: 200, type: 'xhr', origin: 'live', hostOnly: true, tabId: '0', events: [], details: [],
    operation: 'request_completed', time: 1, watch: null}];
    state.selectedRequestId = 'watched'; state.trafficDetailOpen = true; state.inspectorTab = 'general'; renderRequests(); renderInspector();`, context);
  const watchedRow = document.querySelector('#request-rows .request-row[data-request-id="watched"]');
  assert.equal(watchedRow.querySelector('.request-watched')?.textContent, 'Watched', 'the watched row carries its mark');
  // The color system (README, Interface styling): the chip is a network record,
  // so the network kind's color, and an unavailable debugger the failed color.
  const rule = selector => css.match(new RegExp(`${selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} \\{([^}]*)\\}`))?.[1] ?? '';
  assert.match(rule('.request-name > .request-watched'), /color: var\(--kind-request\)/, 'the Watched chip takes the network kind color');
  assert.doesNotMatch(rule('.request-name > .request-watched'), /--cyan|--rp-foam|--kind-script|--state-ok/, 'never foam, the script kind and ready state');
  assert.match(rule('#screen-traffic .traffic-watch-status'), /color: var\(--state-danger\)/, 'an unavailable debugger reads as unavailable');
  assert.match(watchedRow.getAttribute('aria-label'), /Request watch rule 1 matched, method too/);
  assert.equal(document.querySelector('#request-rows .request-row[data-request-id="plain"] .request-watched'), null, 'only the watched row');
  assert.equal(document.querySelector('#watch-injected'), null, 'captured paths never become elements');
  // A row whose headers or cookies the capture lost says so itself, and a
  // request Blink refused says Blocked and why. A row's facts end with it.
  runInContext(`state.requests = [...state.requests, {...state.requests[1], id: 'lost', headersLost: [{part: 'request_headers', reason: 'no_record'},
      {part: 'response_headers', reason: 'no_record'}, {part: 'sent_cookies', reason: 'not_captured_block_limit'}]},
    {...state.requests[1], id: 'lost-cookies', headersLost: [{part: 'received_cookies', reason: 'a_later_reason'}]},
    {...state.requests[1], id: 'refused', status: 'failed', failed: true, errorCode: -30, operation: 'request_failed', blockedReason: 'csp'}]; renderRequests();`, context);
  const rowOf = id => document.querySelector(`#request-rows .request-row[data-request-id="${id}"]`);
  const lostChip = rowOf('lost').querySelector('.request-lost');
  assert.equal(lostChip.textContent, 'Headers lost');
  assert.equal(lostChip.title, 'Not recorded: request headers, response headers (no record of them arrived); sent cookies (too large).');
  assert(rowOf('lost').getAttribute('aria-label').endsWith(lostChip.title), 'the accessible name says what is lost');
  assert.equal(rowOf('lost-cookies').querySelector('.request-lost').textContent, 'Cookies lost');
  assert.equal(rowOf('lost-cookies').querySelector('.request-lost').title, 'Not recorded: received cookies (a later reason).');
  assert.match(rule('.request-name > .request-lost'), /color: var\(--state-warn\)/, 'lost evidence takes the warning color');
  const refusedStatus = rowOf('refused').querySelector('.status-error');
  assert.match(refusedStatus.textContent, /^Blocked/);
  assert.match(rowOf('refused').innerHTML, /Blocked before it was sent: the page's Content Security Policy does not allow it\. It never reached the network\./);
  for (const id of ['plain', 'watched', 'refused']) assert.equal(rowOf(id).querySelector('.request-lost'), null, `${id} lost nothing`);
  runInContext(`state.requests = state.requests.map(request => request.id === 'lost' ? {...request, headersLost: []} : request); renderRequests();`, context);
  assert.equal(rowOf('lost').querySelector('.request-lost'), null, 'a list that arrives later takes the mark away');
  runInContext(`state.requests = state.requests.slice(0, 2); renderRequests();`, context);
  const watchSection = document.querySelector('#exchange-inspector .traffic-watch');
  assert.match(watchSection.textContent, /Request watch rule 1 matched, method too/);
  assert.match(watchSection.textContent, /request_watch_match #4995 · renderer 42 · frame 7101/);
  const readsBeforeShow = context.__debuggerRequests.length;
  watchSection.querySelector('.traffic-watch-open').click();
  await settle();
  assert.equal(document.querySelector('#screen-sources').hidden, false, 'Show in debugger opens Sources');
  assert.equal(sidebar.hidden, false);
  const shownRead = context.__debuggerRequests.slice(readsBeforeShow).find(url => url.startsWith('/api/native-debugger'));
  assert.match(shownRead, /^\/api\/native-debugger\?limit=128&type=request_watch_match$/, `the frame 200 scope is cleared: ${shownRead}`);
  assert.equal(sidebar.querySelector('#debugger-observations [aria-selected="true"]')?.dataset.key, '1:42:4995', 'the observation is chosen');
  assert.match(sidebar.querySelector('.debugger-detail').textContent, /sequence 4995/);
  runInContext(`showScreen('traffic'); state.requests = state.requests.map(request => ({...request, watch: null})); renderRequests(); renderInspector();`, context);
  assert.equal(document.querySelector('#exchange-inspector .traffic-watch'), null, 'a row without a match has no watch section');
  runInContext(`showScreen('sources')`, context);
  await settle();
  // Closing stops every read and releases rows and the tree scope.
  toggle.click();
  await settle();
  const asked = context.__debuggerRequests.length;
  await settle();
  assert.equal(context.__debuggerRequests.length, asked, 'a closed sidebar stays idle');
  assert.equal(sidebar.querySelectorAll('.debugger-list-row').length, 0, 'closing releases the rows');
  assert.equal(runInContext('RebDebuggerSidebar.sourceScope()', context), null, 'a closed sidebar scopes nothing');
  assert.doesNotMatch(document.querySelector('#source-tree').textContent, /selected in Debugger Threads/);
  window.location.protocol = 'file:';
}

// Sources Map: production controller driven through scripted responses.
assert.match(html, /id="source-map"/, 'Sources offers the Map view');
for (const [path, assets] of [['scripts/build-research-app.sh', ['entropy_map.js', 'entropy_map.css']], ['apps/origin-trace-backend/src/app.rs', ['"entropy_map.js"', '"entropy_map.css"']],
  ['apps/research-ui/macos/OriginTraceApp.swift', ['/entropy_map.js', '/entropy_map.css']]]) {
  const text = await readFile(join(root, path), 'utf8');
  for (const asset of assets) assert(text.includes(asset), `${path} ships ${asset}`);
}
const mapCss = await readFile(join(ui, 'entropy_map.css'), 'utf8');
assert.equal((mapCss.replace(/:root(\[data-theme="light"\])? \{[^}]*\}/g, '').match(/#[0-9a-f]{3,8}\b/gi) ?? []).length, 0, 'map colors are tokens in both themes');
for (const block of [/:root \{([^}]*)\}/, /:root\[data-theme="light"\] \{([^}]*)\}/]) {
  const tokens = [...block.exec(mapCss)[1].matchAll(/--map-[a-z0-9-]+/g)].map(match => match[0]);
  assert.equal(tokens.length, 14, 'both themes define the whole ramp and every kind');
}
for (const [side, ...rest] of [[1], [2], [8], [64], [128]]) {
  const round = `Array.from({length: ${side * side}}, (_, i) => entropyMapHilbertIndex(${side}, ...entropyMapHilbertPoint(${side}, i)) === i).every(Boolean)`;
  assert.equal(runInContext(round, context), true, `Hilbert order round-trips at side ${side}`);
}
assert.deepEqual(JSON.parse(runInContext("JSON.stringify(entropyMapTextPosition('ab\\nc', 3))", context)), {line: 1, column: 0});
assert.equal(runInContext("entropyMapTextPosition('ab', 9)", context), null, 'an offset past the text is not placed');
const mapDocument = (id, cells, side) => ({version: 1, schema: 'artifact-map-v1', artifact_id: id, session_id: '1', sha256: 'a'.repeat(64),
  artifact_kind: 'wasm', byte_length: 1024 * side * side, integrity: 'verified',
  grid: {order: 'hilbert', side, cell_count: side * side, window_bytes: 1024, min_window_bytes: 256, below_min_window: false},
  entropy: {encoding: 'base64', units_per_bit: 30, cells, mean_bits: 3.25, max_bits: 7.5},
  high_entropy: {threshold_bits: 7, threshold_units: 210, windows: 1, bytes: 1024},
  kind_map: {encoding: 'base64', mixed_flag: 128, cells: Buffer.alloc(side * side).toString('base64'),
    kinds: [{id: 'section_code', label: '<b>code section</b>', group: 'code', bytes: 1024, windows: 1}]},
  facts: {source: 'wasm_section_frames', complete: true, sections: 3, data_segments: 1, notes: ['<img src=x onerror=alert(1)> note']},
  highest_ranges: [{start: 0, end: 1024, peak_bits: 7.5, high: true}]});
const mapSource = (id = '901', size = 4096) => ({artifact_id: id, sha256: 'a'.repeat(64), byte_size: size, source_type: 'artifact', kind: 'wasm'});
context.mapReady = mapDocument('901', Buffer.from([225, 0, 0, 0]).toString('base64'), 2);
context.mapMalformed = {...mapDocument('901', Buffer.from([225, 0, 0, 0]).toString('base64'), 2), grid: {order: 'hilbert', side: 3, cell_count: 9, window_bytes: 1024, min_window_bytes: 256, below_min_window: false}};
context.mapEmpty = {...mapDocument('901', '', 0), byte_length: 4096, grid: {order: 'hilbert', side: 0, cell_count: 0, window_bytes: 0, min_window_bytes: 256, below_min_window: false}};
context.mapSourceValue = mapSource();
runInContext(`var mapFixture = (() => {
  const make = tag => { const node = document.createElement(tag); document.body.append(node); return node; };
  const button = make('button'), root = make('section'), codeWrap = make('div'), viewKind = make('span'), toolbar = make('div');
  button.classList.add('source-tool'); viewKind.textContent = 'Original · truncated';
  root.hidden = true; let source = mapSourceValue; let revealed = [];
  const controller = createEntropyMap({button, root, codeWrap, viewKind, toolbar, getSource: () => source, identityOf: value => value ? value.artifact_id + ':' + value.sha256 : null,
    reveal: (value, offset, leave) => { revealed.push(offset); return offset > 2048 ? 'Past the hex view.' : (leave(), ''); }});
  return {controller, button, root, codeWrap, viewKind, revealed, setSource(value) { source = value; }};
})();`, context);
const mapRoot = runInContext('mapFixture.root', context), mapWrap = runInContext('mapFixture.codeWrap', context);
const openMap = async response => {
  context.mapFetch = response;
  runInContext(`fetch = async () => mapFetch(); mapFixture.controller.close(); mapFixture.controller.open();`, context);
  await nextTurn(); await nextTurn(); await nextTurn();
};
const mapText = selector => mapRoot.querySelector(selector)?.textContent ?? '';
const mapHidden = selector => mapRoot.querySelector(selector)?.hidden;
let pendingMap; context.mapFetch = () => new Promise(resolve => { pendingMap = resolve; });
runInContext(`fetch = async () => mapFetch(); mapFixture.controller.open();`, context);
assert.equal(mapRoot.hidden, false); assert.equal(mapWrap.hidden, true, 'the map replaces the code view');
assert.match(mapText('.map-state-text'), /Reading the whole artifact/, 'loading is stated');
pendingMap(new context.Response('null', {status: 500}));
await nextTurn(); await nextTurn();
assert.equal(mapHidden('.map-retry'), false, 'an unusable response offers Retry');
for (const [body, status, expected] of [[JSON.stringify({error: 'Artifact not found'}), 404, /Artifact not found/],
  [JSON.stringify(context.mapMalformed), 200, /invalid artifact map/], [JSON.stringify({version: 2}), 200, /invalid artifact map/],
  [JSON.stringify(context.mapEmpty), 200, /no bytes/]]) {
  await openMap(() => new context.Response(body, {status, headers: {'content-type': 'application/json'}}));
  assert.match(mapText('.map-state-text'), expected, `${status} ${body.slice(0, 40)}`);
  assert.equal(mapHidden('.map-body'), true, 'no stale map remains visible');
}
await openMap(() => { throw new TypeError('offline'); });
assert.match(mapText('.map-state-text'), /evidence store is unavailable/, 'a disconnected store is stated');
assert.equal(mapHidden('.map-retry'), false, 'disconnection offers Retry');
await openMap(() => new context.Response(JSON.stringify(context.mapReady), {status: 200, headers: {'content-type': 'application/json'}}));
assert.equal(mapHidden('.map-body'), false, `the map renders: ${mapText('.map-state-text')}`);
assert.match(mapText('.map-stats'), /Hilbert 2×2 · 1\.0 KiB per cell/, 'the header states grid and cell size');
assert.match(mapText('.map-facts'), /≥ 7\.0 bits\/byte/, 'the threshold is stated beside the map');
assert.equal(mapRoot.querySelectorAll('img, b').length, 0, 'captured-derived text stays inert');
assert.match(mapText('.map-notes'), /onerror/, 'notes are shown as text');
assert.doesNotMatch(mapRoot.textContent, /packed|encrypted/i, 'the map draws no such conclusion');
const mapViewKind = () => runInContext('mapFixture.viewKind.textContent', context);
assert.equal(mapViewKind(), 'Whole-artifact map · original bytes', 'the status bar names the map while it shows');
mapRoot.querySelector('.map-range').click();
assert.equal(runInContext('mapFixture.controller.isOpen()', context), false, 'opening a reachable byte leaves the map');
assert.equal(mapViewKind(), 'Original · truncated', 'closing the map restores the evidence state');
assert.deepEqual([...runInContext('mapFixture.revealed', context)], [0], 'a range row opens its first byte');
assert.equal(mapWrap.hidden, false, 'the code view returns');
await openMap(() => new context.Response(JSON.stringify(context.mapReady), {status: 200, headers: {'content-type': 'application/json'}}));
// A render for the new selection writes its own evidence state before the map retires.
runInContext(`mapFixture.setSource({...mapSourceValue, artifact_id: '902'}); mapFixture.viewKind.textContent = 'Derived'; mapFixture.controller.sync();`, context);
assert.equal(runInContext('mapFixture.controller.isOpen()', context), false, 'a new selection retires the map');
assert.equal(mapViewKind(), 'Derived', 'the new selection keeps the evidence state its render wrote');
assert.equal(mapRoot.hidden, true, 'the retired map is hidden');
assert.equal(mapRoot.querySelector('.map-facts').children.length, 0, 'the retired summary is released');

// Sources Graph: Inspect, Graph, Readable and Map sit together, and the three views exclude each other.
assert.match(html, /id="source-wasm"[^>]*>Inspect<\/button>\s*<button id="source-graph"[^>]*>Graph<\/button>\s*<button id="source-readable"[^>]*>Readable<\/button>\s*<button id="source-map"/, 'Inspect, Graph, Readable and Map are adjacent in that order');
for (const [path, assets] of [['scripts/build-research-app.sh', ['block_graph.js', 'block_graph_layout.js', 'block_graph.css']], ['apps/origin-trace-backend/src/app.rs', ['"block_graph.js"', '"block_graph_layout.js"', '"block_graph.css"']],
  ['apps/research-ui/macos/OriginTraceApp.swift', ['/block_graph.js', '/block_graph_layout.js', '/block_graph.css']]]) {
  const text = await readFile(join(root, path), 'utf8');
  for (const asset of assets) assert(text.includes(asset), `${path} ships ${asset}`);
}
runInContext(`var graphFixture = (() => {
  const make = (tag, parent = document.body) => { const node = document.createElement(tag); parent.append(node); return node; };
  const toolbar = make('div'), editor = make('div'), split = make('div', editor), host = make('div', split), codeWrap = make('div', split);
  const graphButton = make('button', toolbar), mapButton = make('button', toolbar), mapRoot = make('section', editor), viewKind = make('span');
  graphButton.classList.add('source-tool'); mapButton.classList.add('source-tool'); mapRoot.hidden = true;
  const source = {artifact_id: '903', sha256: 'b'.repeat(64), byte_size: 64, source_type: 'artifact', kind: 'wasm'};
  const graph = createSourceGraphPanel({host, editor, button: graphButton, closeOn: mapButton, revealOffset() {}});
  const map = createEntropyMap({button: mapButton, root: mapRoot, codeWrap, viewKind, toolbar, getSource: () => source,
    identityOf: value => value ? value.artifact_id + ':' + value.sha256 : null, reveal: () => ''});
  graph.sync(source);
  return {graph, map, graphButton, mapButton, host, codeWrap, editor};
})();`, context);
runInContext(`fetch = () => new Promise(() => {});`, context);
const graphFixture = name => runInContext(`graphFixture.${name}`, context);
graphFixture('graphButton').click();
assert.equal(runInContext('graphFixture.graph.isOpen()', context), true, 'Graph opens on a captured WASM artifact');
assert.equal(graphFixture('editor').getAttribute('data-graph'), 'true');
graphFixture('mapButton').click();
assert.equal(runInContext('graphFixture.map.isOpen()', context), true, 'Map opens');
assert.equal(runInContext('graphFixture.graph.isOpen()', context), false, 'opening Map closes Graph');
assert.equal(graphFixture('host').hidden, true, 'the closed graph is hidden and released');
assert.equal(graphFixture('codeWrap').hidden, true, 'Map replaces the linear view under the closed graph');
graphFixture('graphButton').click();
assert.equal(runInContext('graphFixture.graph.isOpen()', context), true, 'Graph opens again');
assert.equal(runInContext('graphFixture.map.isOpen()', context), false, 'opening Graph closes Map');
assert.equal(graphFixture('codeWrap').hidden, false, 'the linear view returns with the graph');
assert.deepEqual(forbidden, [], 'startup/navigation must not attempt CDP transport');
assert.deepEqual(asyncErrors, [], 'all asynchronous startup failures must be handled');
release();
console.log(`PASS native-only behavior: ${screens.length} screens rendered from shipped scripts without removed state reads or CDP controls; Traffic General plus native Headers, Payload, Preview, Response and Cookies, header coverage in the footer, no exchange/search/compare, one shared code view, mounted Traffic rows bounded by the view, guest bytecode hex (offline DOM model; no rendered layout claimed)`);
