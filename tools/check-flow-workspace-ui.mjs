#!/usr/bin/env node
// The Flow workspace (flow_workspace.js and its panes) against the shipped
// scripts in an offline DOM model with fetch faked. The trail holds only what
// is recorded with a pick: the app's request stays in it only when it was
// started inside the picked call or its stack walks the picked card, and Back
// and a Lineage step bring it back. Every pane that counts one selection says
// the same after Read more, the renderer picker counts what each renderer
// has, a request with no renderer request is named by its browser one, and the
// flow graph's key takes focus with one section per heading. Layout, scrolling
// and real focus are the rendered Flow test's, in tools/origin-trace-rendered-ui/.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {runInContext} from 'node:vm';
import {clearTimeout as stop, setTimeout as after} from 'node:timers';

const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const {window, context, asyncErrors, release} = loadShippedUi();
const document = window.document;
const get = name => runInContext(name, context);
const settle = async (turns = 20) => { for (let turn = 0; turn < turns; turn += 1) await new Promise(resolve => after(resolve, 0)); };
const until = async (ready, what) => {
  for (let turn = 0; turn < 400; turn += 1) { if (ready()) return; await new Promise(resolve => after(resolve, 1)); }
  assert.fail(`never happened: ${what}`);
};

// The graph draws on animation frames and the workspace waits on timers,
// which the loader leaves out because the app's own polls would run on them.
// Short waits run at once; a notice's own expiry, seconds away, never does.
window.setTimeout = (run, wait = 0) => (wait < 1000 ? after(run, 0) : 0);
window.clearTimeout = timer => stop(timer);
window.requestAnimationFrame = run => after(() => run(performance.now()), 0);
window.cancelAnimationFrame = timer => stop(timer);
window.queueMicrotask = queueMicrotask;
window.MessageChannel = MessageChannel;
window.AbortSignal = AbortSignal;
window.HTMLElement.prototype.focus = function focus() { document.lastFocused = this; };
const drawing = new Proxy({}, {get: (_, key) => (key === 'measureText' ? text => ({width: 6.6 * String(text).length}) : () => {}), set: () => true});
window.HTMLCanvasElement.prototype.getContext = () => drawing;

// The CFG pane's view, without the drawing: laying blocks out is the block
// graph check's.
const blockView = get('createBlockGraphView');
window.createBlockGraphView = (host, options) => Object.assign(blockView(host, options), {setResult: () => {}, focus: () => host.querySelector('canvas').focus()});

const shipped = document.getElementById('screen-backtrace');
assert(shipped, 'index.html declares the Flow screen');
// The shipped screen has the app's own workspace; this one drives a copy.
const root = shipped.cloneNode(true);
root.id = 'screen-backtrace-check';
root.hidden = false;
for (const host of root.querySelectorAll('#flow-graph-host, #flow-timeline, #flow-cfg-host')) host.replaceChildren();
// The app's workspace put its own renderer picker in this slot's place.
const slot = document.createElement('span'); slot.id = 'flow-timeline-process';
root.querySelector('.flow-tl-process').replaceWith(slot);
document.body.append(root);
const $ = selector => root.querySelector(selector);

// The records. Renderer 11 holds call #5, which started request 700 and one
// the app does not list, 701, and two samples of one br_table: the first
// inside the call, the second in no tracked call. Renderer 22 has only a
// request, renderer 33 only a gap, renderer 44 one call_indirect sample.
const event = (process_id, sequence, type, rest = {}) => ({session_id: '1', process_id, sequence_number: String(sequence), category: 'vm', type, artifact_id: '9', ...rest});
const sample = (process, sequence, selector, invocation = null) => event(process, sequence, 'wasm_dispatch_observation', {wasm_observation: {status: 'decoded',
  function_index: 3, module_byte_offset: 0x64, selector, table_count: 8, sample_index: 0, js_invocation_state: invocation ? 2 : 1, js_invocation_id: invocation ?? 0}});
const request = (process, sequence, id, invocation = null) => event(process, sequence, 'js_invocation_request', {js_invocation: {status: 'decoded', request_id: id, invocation_id: invocation, inside: Boolean(invocation)}});
const firstPage = [
  event(11, 10, 'js_invocation_start', {js_invocation: {status: 'decoded', invocation_id: 5, site_slot: 0, argument_count: 1}}),
  sample(11, 11, 0, 5), request(11, 12, 700, 5), request(11, 13, 701, 5),
  event(11, 14, 'js_invocation_settle', {js_invocation: {status: 'decoded', invocation_id: 5, site_slot: 0, fulfilled: true, value_kind: 'object', value_length: 0, via: 'sync_return'}}),
  sample(11, 15, 2), request(22, 16, 900), event(33, 17, 'gap', {payload: '3'}),
  event(44, 18, 'wasm_indirect_observation', {wasm_observation: {status: 'decoded', function_index: 3, module_byte_offset: 0x80, sample_index: 0, js_invocation_state: 1, js_invocation_id: 0,
    table_index: 0, slot: 6, callee_function_index: 12, resolution: 'resolved'}})];
const laterPage = [sample(11, 21, 2), sample(11, 22, 4)];

const SHA = 'a'.repeat(64);
const script = (id, name, extra) => ({id, kind: 'javascript', context: 0, status: 'resolved', name, url: 'https://app.test/a.js', script_id: 7, artifact_id: '8', sha256: SHA,
  line: id + 1, column: 0, hits: 1, entries: 1, leaves: 0, ...extra});
const sink = (id, name) => ({id, kind: 'request', context: 0, status: 'resolved', name, hits: 1, entries: 0, leaves: 1});
const flowGraph = {schema: 'flow-graph-v2', session_id: '1', generation: '1', evidence: 'observed', complete: true, cursor: 0, next_cursor: null, node_count: 4, edge_count: 2,
  coverage: {caught_up: true, artifacts_caught_up: true, folded_bytes: '64', store_end: '64', malformed_records: 2},
  stacks: {records: {request_initiator_stack: 2}, not_walked: {}, distinct: 2, occurrences: 2, decoded: 2}, not_shown: [],
  contexts: [{id: 0, first_node: 0, process_id: 11, execution_context_id: '7', origin: 'https://app.test', origins: [], frame_ids: [], tab_ids: [], counts: {}}],
  nodes: [script(0, 'sendA'), script(1, 'sendOther'), sink(2, 'GET app.test'), sink(3, 'POST app.test')],
  edges: [{from: 0, to: 2, kind: 'request', count: 1, crosses: []}, {from: 1, to: 3, kind: 'request', count: 1, crosses: []}]};
const walk = (nodes, edges) => ({schema: 'flow-graph-paths-v1', generation: '1', total: nodes.length ? 1 : 0, nodes, edges, paths: [], next_cursor: null});
const pathsOf = query => {
  if (query.get('request_id')) return query.get('process_id') === '11' && query.get('request_id') === '700' ? walk([0, 2], [0]) : walk([], []);
  return [walk([0, 2], [0]), walk([1, 3], [1]), walk([0, 2], [0]), walk([1, 3], [1])][Number(query.get('node'))];
};
const eventReads = [];
window.fetch = async input => {
  const url = new URL(String(input), 'https://fixture.invalid');
  const json = body => new Response(JSON.stringify(body), {status: 200, headers: {'content-type': 'application/json'}});
  if (url.pathname === '/api/flow-graph') return json(flowGraph);
  if (url.pathname === '/api/flow-graph/paths') return json(pathsOf(url.searchParams));
  if (url.pathname === '/api/events') {
    const from = Number(url.searchParams.get('after'));
    eventReads.push(from);
    // One read takes four pages; the fifth holds the site's later samples.
    const page = from === 0 ? firstPage : from === 4 ? laterPage : [];
    return json({events: page, sequence_gaps: 0, queue_drops: 0, query: {limited: from < 4, next_after: String(from + 1)}});
  }
  return new Response('{}', {status: 503});
};

// The app: two listed requests, one of each renderer, and one the browser
// itself made. The workspace reads it only through these callbacks.
const requests = {
  a: {id: 'a', label: 'GET /a #700', status: 200, process: 11, renderer: {process: 11, request: '700'}},
  b: {id: 'b', label: 'POST /b #900', status: 200, process: 22, renderer: {process: 22, request: '900'}},
  b2: {id: 'b2', label: 'POST /b #902', status: 200, process: 22, renderer: {process: 22, request: '902'}},
  // Its request_initiated record was lost: only the browser names its renderer.
  far: {id: 'far', label: 'GET /far', status: 200, process: 77, renderer: null, browserRequest: '5'},
  sw: {id: 'sw', label: 'GET /sw.js', status: 200, process: null, renderer: null, browserRequest: '41'}
};
let shown = null, revision = 0;
// Each render reads the request again, as a new object of the same values.
const current = () => structuredClone(shown);
// The app renders as it selects, so the workspace is synced within the call.
const selectRequest = id => { if (shown?.id === id) return; shown = requests[id]; revision += 1; sync(); };
const workspace = get('createFlowWorkspace')({root, openFrame: () => {}, graphAvailable: () => true, getRequest: current, selectRequest,
  findRendererRequest: (process, id) => Object.values(requests).find(item => item.renderer?.process === process && item.renderer.request === String(id)) ?? null,
  selectTraceRow: () => true, focusTraceRow: () => false, openSource: () => {}});
const sync = () => workspace.sync({visible: true, session: '1', request: current(), revision, stacks: 2});
const choose = async id => { selectRequest(id); await settle(); };
const trail = () => [...$('#flow-trail').querySelectorAll('.flow-crumb')].map(node => node.textContent);
const back = async () => { $('#flow-back').click(); sync(); await settle(); };
// An item of another renderer is reached through the renderer picker, as the
// researcher reaches it.
const showRenderer = process => { const picker = $('.flow-tl-process'); if (picker.value === process) return; picker.value = process; picker.dispatchEvent(new window.Event('change', {bubbles: true})); };
const pick = async selector => {
  const process = /data-key="\w+:(\d+):/.exec(selector)?.[1];
  if (process) showRenderer(process);
  const node = $(selector); assert(node, `the timeline draws ${selector}`); node.click(); sync(); await settle();
};
const renderer = () => / renderer (\d+) record order/.exec($('#flow-timeline-meta').textContent)?.[1];
const inside = '[data-key="sample:11:11"]', outside = '[data-key="sample:11:15"]';

selectRequest('b');
await until(() => renderer(), 'the timeline is read');
assert.equal(renderer(), '22', 'the timeline opens on the renderer that made the request, not on the busiest');
await until(() => /layout/i.test($('.flow-graph-engine')?.textContent ?? ''), 'the graph is laid out');
assert.deepEqual(trail(), ['POST /b #900'], 'with nothing picked the trail is the app\u2019s request');

// A sample is no part of a request another renderer made.
await pick(outside);
assert.deepEqual(trail(), ['func 3', '+0x64 br_table', 'sample 2'], 'a sample in no tracked call has no request before it');
assert.equal($('#flow-tabs [data-pane="lineage"] .flow-tab-meta').textContent, '#900', 'Lineage still holds the app\u2019s request');
assert.equal(renderer(), '11', 'a renderer picked by hand stays while the request is the same');
await back();
assert.deepEqual(trail(), ['POST /b #900'], 'Back brings the request back');

// The request was started inside the call the sample was taken in.
await choose('b2');
assert.equal(renderer(), '22', 'another request brings its own renderer');
await choose('a');
assert.deepEqual(trail(), ['GET /a #700']);
assert.equal(renderer(), '11');
await pick(inside);
assert.deepEqual(trail(), ['GET /a #700', 'call #5', 'func 3', '+0x64 br_table', 'sample 1'], 'a call that started the request stands under it');
await pick('[data-key="call:11:5"]');
assert.deepEqual(trail(), ['GET /a #700', 'call #5']);
await pick(outside);
assert.deepEqual(trail(), ['func 3', '+0x64 br_table', 'sample 2'], 'the same request is no parent of a sample outside its call');
await choose('b');
await pick('[data-key="call:11:5"]');
assert.deepEqual(trail(), ['call #5'], 'a call that did not start the request stands alone');
// Back across a change of request: each entry shows the request it showed.
await back();
assert.deepEqual([trail(), shown.id], [['POST /b #900'], 'b']);
await back();
assert.deepEqual([trail(), shown.id], [['func 3', '+0x64 br_table', 'sample 2'], 'a'], 'an entry whose trail held no request still shows the one it showed');
assert.deepEqual([renderer(), $('.flow-tl-sample[aria-pressed="true"]')?.dataset.key], ['11', 'sample:11:15'], 'and its sample, in the renderer it was taken in');

// A chip is its own request; one the app does not list stands under none.
await choose('b');
await pick('[data-key="request:11:12"]');
assert.deepEqual([trail(), shown.id], [['GET /a #700', 'call #5'], 'a']);
await pick('[data-key="request:11:13"]');
assert.deepEqual(trail(), ['call #5'], 'request 701 is not listed, so the shown request does not stand in for it');
assert.match($('#flow-status').textContent, /not in the captured request list/);

// A graph card keeps the request only when the request's stack walks it.
const press = async key => { $('.flow-graph-canvas').dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}), {key, shiftKey: false, altKey: false, ctrlKey: false, metaKey: false})); sync(); await settle(); };
await choose('b');
assert.equal($('.flow-graph-selection').textContent, 'No recorded stack for this request');
// Polls that redraw Flow while the stack is read do not drop its answer.
selectRequest('a'); sync(); sync();
await until(() => /^Selected request GET app\.test/.test($('.flow-graph-selection').textContent), 'the request\u2019s own stack is lit');
await press('Escape');
await press('ArrowDown');
const cards = new Map();
for (const key of ['ArrowRight', 'ArrowLeft', 'ArrowLeft']) { cards.set(trail().at(-1), trail()); await press(key); }
cards.set(trail().at(-1), trail());
assert.deepEqual(cards.get('sendA'), ['GET /a #700', 'sendA'], 'the request\u2019s stack walks sendA');
assert.deepEqual(cards.get('sendOther'), ['sendOther'], 'and not sendOther');
await press('Escape');
assert.deepEqual(trail(), ['GET /a #700'], 'with the card let go the trail is the request again');

// A Lineage step is the app's request's own, so the trail starts at it again.
await pick(outside);
const step = {key: 'step-1', title: 'step', confidence: 'observed', step: {operation: 'response', category: 'network', event: {process_id: 1, sequence_number: '3'}}};
workspace.setLineage([step]);
workspace.lineageSelected(step);
await settle();
assert.equal(trail()[0], 'GET /a #700');
assert(!trail().includes('sample 2'), `the sample is no part of the step: ${trail()}`);
$('.flow-focus-button[data-focus="graph"]').click();
for (const pane of ['lineage', 'graph']) assert($(`#flow-related [data-pane="${pane}"]`), `Related lists the request's own ${pane}`);
$('#flow-split').click();

// Read more adds samples at the picked site; every pane counts them.
await pick(outside);
// The graph on its own shows the Related rail beside it.
$('.flow-focus-button[data-focus="graph"]').click();
const places = {timeline: '.flow-tl-detail-text', cfg: '#flow-cfg-samples', lineage: '#flow-lineage-selected', related: '#flow-related'};
const counts = () => Object.fromEntries(Object.entries(places).map(([name, selector]) => [name, /sample \d+ of \d+ read/.exec($(selector).textContent)?.[0]]));
const all = text => ({timeline: text, cfg: text, lineage: text, related: text});
assert.deepEqual(counts(), all('sample 2 of 2 read'));
for (const pane of ['lineage', 'graph']) assert(!$(`#flow-related [data-pane="${pane}"]`), `Related lists no ${pane} of a request the sample has no link to`);
assert.equal($('#flow-lineage-selected .flow-histogram').children.length, 2);
assert.equal($('.flow-tl-banner-action').textContent, 'Read more');
$('.flow-tl-banner-action').click();
await until(() => /of 4 read/.test($('.flow-tl-detail-text').textContent), 'Read more is drawn');
await settle();
assert.deepEqual(counts(), all('sample 2 of 4 read'), 'every pane counts the site alike after Read more');
assert.equal($('#flow-lineage-selected .flow-histogram').children.length, 3, 'and Lineage draws the new selector');
assert.deepEqual(eventReads, [0, 1, 2, 3, 4]);
$('#flow-split').click();

// A value never reaches its neighbour: a selector has up to ten digits.
{
  const marks = [...$('.flow-tl-row-outside').querySelectorAll('.flow-tl-sample')].map(node => ({x: Number.parseFloat(node.style.left), room: Number.parseFloat(node.querySelector('.flow-tl-value').style.maxWidth)}));
  assert(marks.length >= 3, JSON.stringify(marks));
  for (let i = 1; i < marks.length; i += 1) assert(marks[i - 1].room / 2 + marks[i].room / 2 < marks[i].x - marks[i - 1].x, 'labels have room of their own');
}

// The renderer picker says what each renderer has, never "0 calls".
assert.deepEqual([...$('.flow-tl-process').querySelectorAll('option')].map(node => node.textContent),
  ['renderer 11 \u00b7 1 call, 4 samples, 2 requests', 'renderer 22 \u00b7 1 request', 'renderer 44 \u00b7 1 sample', 'renderer 33 \u00b7 no calls or samples \u00b7 gaps']);

assert.equal($('#flow-timeline-meta').textContent, '1 call, 4 samples, 2 requests \u00b7 renderer 11 record order');
// The head follows the picker at once, with nothing picked in the renderer.
$('.flow-tl-process').value = '22';
$('.flow-tl-process').dispatchEvent(new window.Event('change', {bubbles: true}));
assert.equal($('#flow-timeline-meta').textContent, '1 request \u00b7 renderer 22 record order');
assert.equal($('#flow-tabs [data-pane="timeline"] .flow-tab-meta').textContent, '1 request');
// A call_indirect sample leads to the function it entered, and Back to it.
$('.flow-tl-process').value = '44';
$('.flow-tl-process').dispatchEvent(new window.Event('change', {bubbles: true}));
await pick('[data-key="sample:44:18"]');
assert.equal($('.flow-cfg-samples b + span').textContent, 'outside a tracked call \u00b7 table 0 slot 6, callee func 12 \u00b7 seq 18');
assert.equal($('[data-key="sample:44:18"] .flow-tl-value').textContent, '6', 'the mark names the table slot');
assert.match($('.flow-tl-detail-text').textContent, /table 0 slot 6, callee func 12/);
await pick('.flow-cfg-callee');
assert.deepEqual(trail(), ['func 12']);
assert.equal($('#flow-cfg-meta').textContent, 'func 12');
await back();
assert.deepEqual(trail(), ['func 3', '+0x80 call_indirect', 'sample 1']);
$('.flow-tl-process').value = '11';
$('.flow-tl-process').dispatchEvent(new window.Event('change', {bubbles: true}));
assert.equal($('#flow-timeline-meta').textContent, '1 call, 4 samples, 2 requests \u00b7 renderer 11 record order');

// One pane at a time: a request chosen while a pane is shown lights its tab,
// and one chosen before Flow is entered opens Lineage.
const styleOf = window.getComputedStyle;
window.getComputedStyle = () => ({getPropertyValue: name => (name === '--flow-layout' ? 'compact' : ''), display: 'block'});
const single = () => [root.querySelector('#flow-tabs [aria-selected="true"]').dataset.pane, [...root.querySelectorAll('.flow-pane')].filter(pane => pane.dataset.shown === 'true').map(pane => pane.dataset.pane).join()];
const enter = () => { workspace.sync({visible: false}); sync(); };
shown = null; revision += 1; enter();
assert.deepEqual(single(), ['graph', 'graph']);
await choose('a');
assert.deepEqual(single(), ['graph', 'graph'], 'the tab names the pane on screen');
enter();
assert.deepEqual(single(), ['lineage', 'lineage'], 'a request selected on entry shows Lineage first');
// At laptop width an open timeline gives way when the CFG would have no
// height for its blocks, and stays when both have room.
window.getComputedStyle = () => ({getPropertyValue: name => (name === '--flow-layout' ? 'laptop' : ''), display: 'block'});
const panes = root.querySelector('.flow-body');
for (const [height, open] of [[480, 'false'], [900, 'true']]) {
  Object.defineProperty(panes, 'clientHeight', {value: height, configurable: true});
  enter();
  if (panes.dataset.timelineOpen !== 'true') $('#flow-timeline-open').click();
  assert.equal(panes.dataset.timelineOpen, 'true');
  await pick(inside);
  await pick('.flow-tl-detail .secondary-button');
  assert.deepEqual([panes.dataset.sideTab, panes.dataset.timelineOpen], ['cfg', open], `${height} px`);
}
delete panes.clientHeight;
window.getComputedStyle = styleOf;
enter();

// A request the browser made for itself is named by its browser request.
await choose('sw');
assert.equal($('#flow-request-meta').textContent, 'browser request 41 \u00b7 200');
// The graph says no renderer recorded its stack, and drops the last one's.
await choose('a');
await until(() => /^Selected request/.test($('.flow-graph-selection').textContent), 'the stack of a recorded request is lit');
await choose('sw');
assert.equal($('.flow-graph-selection').textContent, 'No recorded stack for this request');
assert($('.flow-graph-request-again').hidden, 'there is no stack to light again');

// The key: a section per heading, and a scroller the keyboard can reach.
const legend = $('.flow-graph-legend');
assert.deepEqual([...legend.querySelectorAll('.flow-graph-key-section > h4')].map(node => node.textContent), ['Edges', 'Rows', 'Cards', 'Realms', 'Keys']);
assert.equal(legend.querySelectorAll('h4').length, 5, 'every heading is in its own section');
$('.flow-graph-key-toggle').click();
assert.equal($('.flow-graph-key-toggle').getAttribute('aria-expanded'), 'true');
assert(document.lastFocused === legend, 'opening the key puts the keyboard on it');
assert.equal(legend.getAttribute('tabindex'), '0');
legend.dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}), {key: 'Escape'}));
assert.equal($('.flow-graph-key-toggle').getAttribute('aria-expanded'), 'false');
assert(document.lastFocused === $('.flow-graph-key-toggle'), 'and Escape returns it to the button');

// A request of a renderer the timeline holds nothing of says so, and the
// renderer on screen stays.
await choose('far');
assert.equal(renderer(), '11');
assert.match($('.flow-tl-banner-text').textContent, /no call or sample of renderer 77, which made the chosen request; renderer 11 is shown\./);
await choose('a');
assert.doesNotMatch($('.flow-tl-banner-text').textContent, /renderer 77/);

// What the graph is missing is said in full, in a row no width hides.
assert.equal($('.flow-graph-limits').textContent, '2 malformed records were not folded.');
assert(!$('.flow-graph-status').contains($('.flow-graph-limits')), 'the note does not share the status bar\u2019s row');
assert.equal($('.flow-graph-evidence').title, '2 malformed records were not folded.', 'and the heading does not call the graph whole');
const hiding = readFileSync(new URL('../apps/research-ui/flow_graph.css', import.meta.url), 'utf8').match(/[^{}]*flow-graph-limits[^{]*\{[^}]*(display: none|visibility: hidden|text-overflow)[^}]*\}/g) ?? [];
assert.deepEqual(hiding.map(rule => rule.trim()), ['.flow-graph-limits:empty { display: none; }'], 'only an empty note takes no room');

// The CFG opened for a pick is no choice to keep: the next session starts
// without it, even when a divider saved the sizes meanwhile. The one the
// researcher asked for stays.
const cfgShown = () => $('.flow-body').dataset.cfg;
const session = next => { shown = null; revision += 1; workspace.sync({visible: true, session: next, request: null, revision, stacks: 2}); };
const resize = () => $('.flow-divider[data-size="lineage"]').dispatchEvent(Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}), {key: 'ArrowLeft'}));
assert.equal(cfgShown(), 'on', 'the picks above opened the CFG');
resize();
session('8'); await settle();
assert.equal(cfgShown(), 'off', 'a new session has no function to show');
session('1'); await settle();
assert.equal(cfgShown(), 'off', 'nor has the same session once its trail is gone');
$('#flow-toggle-cfg').click();
assert.equal(cfgShown(), 'on');
session('9'); await settle();
assert.equal(cfgShown(), 'on', 'a CFG the researcher asked for stays');
$('#flow-toggle-cfg').click();

// Following a sample whose blocks are still being read leaves the keyboard on
// the CFG pane, which gives it to the canvas once they are drawn, unless the
// researcher moved on.
Object.defineProperty(document, 'activeElement', {configurable: true, get: () => document.lastFocused});
for (const [key, moved] of [['sample:11:11', false], ['sample:44:18', true]]) {
  let drawn = null;
  window.loadWasmFunctionGraph = () => new Promise(resolve => { drawn = resolve; });
  workspace.sync({visible: true, session: moved ? '3' : '2', request: null, revision, stacks: 2});
  await until(() => $('.flow-tl-process').options.length > 1, 'the timeline is read');
  $('.flow-tl-process').value = key.split(':')[1];
  $('.flow-tl-process').dispatchEvent(new window.Event('change', {bubbles: true}));
  $(`[data-key="${key}"]`).click();
  $('.flow-tl-detail .secondary-button').click();
  await until(() => drawn, 'the blocks are asked for');
  assert(document.lastFocused === $('#flow-pane-cfg'), 'the pane holds the keyboard');
  if (moved) $('#trace-request').focus();
  drawn({graph: {count: 0}, starts: []});
  await settle();
  assert(document.lastFocused === (moved ? $('#trace-request') : $('#flow-cfg-host canvas')), moved ? 'the picker keeps it' : 'the canvas takes it');
}

workspace.sync({visible: false});
assert.deepEqual(asyncErrors, []);
release();
console.log('PASS Flow workspace: the trail holds only what is recorded with the pick, Back and Lineage bring the request back, and Timeline, CFG and Lineage count alike after Read more (offline DOM model; not rendered QA)');
