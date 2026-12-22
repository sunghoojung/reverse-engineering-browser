// Wasm comments and carried annotations in the UI (protocol/wasm-annotations-v1.md).
// Runs the shipped evidence_names.js, wasm_comments.js, wasm_carry.js and the
// Inspect, Graph, Readable and comparison views in a LinkeDOM document; only
// HTTP and the graph layout are substituted. Not rendered QA.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {join} from 'node:path';
import {namesModels} from './check-evidence-names.mjs';

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const root = new URL('..', import.meta.url).pathname;
const read = path => readFile(join(root, path), 'utf8');
const SHA = 'a'.repeat(64);
const HOSTILE = '<img src=x onerror="globalThis.__injected=1">';

// The annotation store as the backend answers it, for one module.
function store() {
  const state = {functions: new Map(), revision: 0, posts: [], carries: [], reads: 0, refuse: null, lost: false, carryFailure: null};
  const entry = index => state.functions.get(index) ?? {comment: '', instructions: new Map()};
  state.write = (index, offset, text) => {
    const value = entry(index);
    if (offset === null) value.comment = text; else if (text) value.instructions.set(offset, text); else value.instructions.delete(offset);
    state.functions.set(index, value); state.revision++;
  };
  state.saved = (index, offset = null) => (offset === null ? entry(index).comment : entry(index).instructions.get(offset) ?? '');
  const carry = request => {
    state.carries.push(request);
    if (state.carryFailure === 'lost' && !request.dry_run) return new Response('{"cut":');
    if (state.carryFailure === 'malformed') return Response.json({error: 'The annotation file is malformed; nothing was saved.'}, {status: 409});
    if (state.carryFailure === 'same') return Response.json({error: 'Both artifacts hold the same bytes, so they already share every name and comment'}, {status: 400});
    return Response.json({schema: 'wasm-annotation-carry-v1', artifact_id: request.artifact_id, compare_artifact_id: request.compare_artifact_id,
      sha256: SHA, compare_sha256: 'b'.repeat(64), dry_run: request.dry_run, methods: ['identical'], comparison: 'complete', annotated_functions: 3,
      copied: {names: 2, comments: 1, instruction_comments: 0}, already_the_same: 1, skipped: {weak_match: 1, already_named: 2},
      skipped_functions: [{function: 7, compare_function: 9, method: 'structural', reasons: {weak_match: 1}}], skipped_functions_omitted: 0, revision: 2, notice: ''});
  };
  state.fetcher = async (url, options = {}) => {
    if (url.startsWith('/api/local-analyst')) return Response.json({error: 'Not found'}, {status: 404});
    assert(url.startsWith('/api/wasm/annotations'), url);
    if (options.method === 'POST') {
      const request = JSON.parse(options.body);
      if (request.action === 'carry_wasm_annotations') return carry(request);
      const {action, sha256, entries: [sent], ...rest} = request;
      assert.equal(action, 'set_wasm_annotations'); assert.deepEqual(rest, {});
      state.posts.push({sha256, ...sent});
      if (state.refuse) return Response.json({error: state.refuse}, {status: 400});
      const offset = sent.offset ?? null, saved = state.saved(sent.function, offset);
      const result = {schema: 'wasm-annotation-result-v1', sha256, saved: 0, unchanged: 0, conflicts: 0, refused: 0, not_saved: []};
      if (saved === sent.comment) result.unchanged = 1;
      else if (saved !== (sent.expected_comment ?? '')) {result.conflicts = 1; result.not_saved = [{function: sent.function, field: 'comment', status: 'conflict', analyst_comment: saved || null}];}
      else {result.saved = 1; state.write(sent.function, offset, sent.comment);}
      return state.lost ? new Response('{"cut":') : Response.json(result);
    }
    const query = new URL(url, 'http://local').searchParams, sha = query.get('sha256');
    const listed = [...state.functions].filter(([, value]) => value.comment || value.instructions.size).sort(([a], [b]) => a - b);
    if (!sha) return Response.json({schema: 'wasm-annotation-modules-v1', total: listed.length ? 1 : 0, notice: '',
      modules: listed.length ? [{sha256: SHA, tag: `t${state.revision}`, status: 'ready', revision: state.revision, counts: {}}] : []}, {headers: {etag: `"${state.revision}"`}});
    state.reads++;
    const after = query.has('after') ? Number(query.get('after')) : -1;
    const rows = query.get('filter') === 'commented' ? listed.filter(([index]) => index > after).slice(0, Number(query.get('limit'))).map(([index, value]) => ({
      function: index, ...(value.comment ? {analyst_comment: value.comment} : {}),
      instructions: [...value.instructions].map(([offset, text]) => ({offset, analyst_comment: text}))})) : [];
    const last = rows.at(-1)?.function;
    return Response.json({schema: 'wasm-annotations-v1', sha256: sha, status: 'ready', rows,
      next_after: query.get('filter') === 'commented' && listed.some(([index]) => index > (last ?? Infinity)) ? last : null});
  };
  return state;
}

const dom = parseHTML(`<!doctype html><html><body><section id="screen-sources"><div id="source-name-host"></div><section class="sources-editor">
  <div id="source-graph-host" hidden></div><section id="source-readable-host" hidden></section><div id="source-code-wrap" tabindex="0"><div id="source-code"></div></div></section>
  <button id="graph-toggle">Graph</button><button id="readable-toggle">Readable</button></section></body></html>`);
const {document, window, Event} = dom;
window.HTMLElement.prototype.select ??= function select() {};
window.HTMLElement.prototype.scrollIntoView ??= function scrollIntoView() {};
document.hasFocus ??= () => true;
const backend = store();
const context = {document, window, Event, fetch: (url, options) => backend.fetcher(url, options), queueMicrotask, location: {protocol: 'http:'},
  getSelection: () => ({rangeCount: 0, anchorNode: null}), addEventListener: () => {}, requestAnimationFrame: fn => setTimeout(fn, 0),
  cancelAnimationFrame: clearTimeout, getComputedStyle: () => ({getPropertyValue: () => ''}), innerHeight: 800, dispatchEvent: () => true, devicePixelRatio: 1};
const scripts = ['wasm_comments.js', 'wasm_function_names.js', 'block_graph_model.js', 'block_graph_layout.js', 'block_graph.js', 'block_graph_view.js',
  'block_graph_panels.js', 'wasm_readable.js', 'wasm_carry.js'];
const models = await namesModels(root, context, (await Promise.all(scripts.map(name => read(`apps/research-ui/${name}`)))).join('\n'),
  ', comments: RebWasmComments, functionNames: RebWasmFunctionNames, graphPanel: createSourceGraphPanel, readable: createWasmReadablePanel, layout: blockGraphLayout');
const {api, validateLibrary, comments, functionNames, global} = models;
const controller = api.mount({fetcher: (url, options) => backend.fetcher(url, options), validateLibrary});

const settle = async () => {for (let i = 0; i < 25; i++) await new Promise(resolve => setTimeout(resolve, 0));};
// One tick of the page's poll.
const tick = async () => {await controller.poll(); await comments.sync(); await settle();};
const event = (target, type, extra = {}) => {
  const value = new Event(type, {bubbles: true, cancelable: true});
  for (const [key, entry] of Object.entries(extra)) Object.defineProperty(value, key, {value: entry});
  target.dispatchEvent(value);
  return value;
};
const dialog = () => document.querySelector('.wasm-comment-dialog');
const input = () => dialog().querySelector('textarea');
const status = () => dialog().querySelector('.wasm-dialog-status').textContent;
const press = label => event([...(dialog() ?? document.querySelector('.wasm-carry-dialog')).querySelectorAll('button')].find(node => node.textContent === label), 'click');
const submit = async () => {event(dialog().querySelector('form'), 'submit'); await settle();};
const type = text => {input().value = text; event(input(), 'input');};

backend.write(5, null, 'Packs the header.');
await controller.load(); await settle();

// Inspect: comments beside their rows, as text, on the tick an agent writes them.
const line = () => {
  const row = document.createElement('span'); row.className = 'source-line';
  const excerpt = document.createElement('span'); excerpt.className = 'source-excerpt'; row.append(excerpt);
  document.querySelector('#source-code').append(row); return row;
};
const header = line(), instruction = line(), call = line();
functionNames.decorateInspectRow(header, {kind: 'function', function_index: 5, byte_offset: 40, text: 'func 5'}, SHA);
functionNames.decorateInspectRow(instruction, {kind: 'instruction', function_index: 5, byte_offset: 48, text: 'i32.const 7'}, SHA);
functionNames.decorateInspectRow(call, {kind: 'instruction', function_index: 5, byte_offset: 50, target_function_index: 2, text: 'call 2'}, SHA);
await settle(); await tick();
const said = row => row.querySelector('.wasm-row-comment').textContent;
assert.equal(said(header), '; Packs the header.');
assert.equal(said(instruction), '');
assert.equal(instruction.querySelector('.wasm-row-comment').tabIndex, -1, 'No tab stop per instruction');
backend.write(5, 48, HOSTILE); await tick();
assert.equal(said(instruction), `; ${HOSTILE}`);
assert.equal(document.querySelector('img'), null, 'A comment is never markup');
const readsBefore = backend.reads;
await tick();
assert.equal(backend.reads, readsBefore, 'An unchanged module is not read again');

// `;` on a call row comments the instruction, not the callee F2 would rename.
event(call, 'pointerdown');
event(call, 'keydown', {key: ';'});
await settle();
assert.match(dialog().querySelector('h2').textContent, /func 5/);
assert.equal(input().getAttribute('aria-label'), 'Comment on the instruction at 0x32');
type('the call'); await submit();
assert.equal(dialog(), null, 'A save closes the editor');
assert.deepEqual(backend.posts.at(-1), {sha256: SHA, function: 5, offset: 50, comment: 'the call', expected_comment: null});
assert.equal(said(call), '; the call');

// A conflict, a refusal and a lost answer are shown and keep what was typed.
assert(comments.open({sha256: SHA, function: 5})); await settle();
assert.equal(input().value, 'Packs the header.');
type('  Mine.\r\nSecond line.  ');
backend.write(5, null, 'An agent wrote this.');
await submit();
assert.match(status(), /Someone else changed/);
assert.equal(dialog().querySelector('.wasm-comment-saved').textContent, 'An agent wrote this.');
assert.equal(input().value, '  Mine.\r\nSecond line.  ');
assert.equal(backend.saved(5), 'An agent wrote this.');
backend.refuse = 'the comment at entry 0 looks like a credential';
await submit();
assert.match(status(), /Not saved\. .*looks like a credential/); assert.equal(input().value, '  Mine.\r\nSecond line.  ');
backend.refuse = null; backend.lost = true;
await submit();
assert.match(status(), /could not be confirmed/);
backend.lost = false;
await submit();
assert.equal(dialog(), null, 'The same text again is unchanged, never a conflict');
assert.equal(backend.saved(5), 'Mine.\nSecond line.');
assert.equal(said(header), '; Mine. Second line.');

// Closing keeps unsaved text; too long a comment is not sent.
assert(comments.open({sha256: SHA, function: 5})); await settle();
type('x'.repeat(4097));
const sent = backend.posts.length;
await submit();
assert.match(status(), /at most 4,096 bytes/); assert.equal(backend.posts.length, sent);
event(input(), 'keydown', {key: 'Escape'});
assert.equal(dialog(), null);
assert(comments.open({sha256: SHA, function: 5})); await settle();
assert.equal(input().value.length, 4097);
assert.match(status(), /unsaved text/);
press('Discard my text'); assert.equal(input().value, 'Mine.\nSecond line.');
type('');
await submit();
assert.equal(backend.posts.at(-1).comment, ''); assert.equal(said(header), '', 'An empty comment clears');
console.log('PASS Wasm comments editor and Inspect: refresh on the tick, `;`, conflict, refusal, lost receipt, kept drafts, byte bound, text only');

// Graph: the function's and each instruction's comments, refreshed in place.
const rows = '30 call 1\n32 end\n';
const graph = {count: 2, offsets: Float64Array.from([48, 50]), ends: Float64Array.from([50, 52]), firstRow: Uint32Array.from([0, 1]),
  rowCount: Uint32Array.from([1, 1]), instructionCount: Uint32Array.from([1, 1]), flags: Uint32Array.from([3, 6]),
  from: Int32Array.from([0]), to: Int32Array.from([1]), kind: Uint8Array.from([0]), labels: [null], rows, roots: [0],
  title: 'run', status: 'decoded', instructions: 2, omissions: [], evidence: 'declared', notice: '', comments: null};
const starts = models.layout.rowStarts(rows);
global.loadWasmFunctionGraph = async ({functionIndex}) => ({graph: {...graph, functionIndex}, starts,
  layout: models.layout.layoutGraph(graph, models.layout.nodeSizes(graph, starts, models.layout.METRICS), models.layout.METRICS)});
global.readWasmFunctionIndex = async () => ({index: [5], size: new Map([[5, 4]]), names: new Map(), status: 'decoded', omissions: []});
const graphHost = document.querySelector('#source-graph-host'), editor = document.querySelector('.sources-editor');
const panel = models.graphPanel({host: graphHost, editor, button: document.querySelector('#graph-toggle'), closeOn: null, revealOffset: () => {}});
const source = {kind: 'wasm', source_type: 'artifact', artifact_id: '9', sha256: SHA};
panel.sync(source); event(document.querySelector('#graph-toggle'), 'click'); await settle(); await tick();
const notes = () => [...graphHost.querySelectorAll('.wasm-graph-comment')].map(item =>
  `${item.querySelector('.wasm-graph-comment-at').textContent} ${item.querySelector('.wasm-graph-comment-text').textContent}`);
assert.deepEqual(notes(), [`0x30 ${HOSTILE}`, '0x32 the call']);
backend.write(5, null, 'from the graph'); await tick();
assert.deepEqual(notes()[0], 'function from the graph');
// The toolbar button opens on the selected instruction, else the function.
event(graphHost.querySelector('.block-graph-comment'), 'click'); await settle();
assert.equal(input().value, 'from the graph'); press('Cancel');
event(graphHost.querySelectorAll('.wasm-graph-comment-at')[2], 'click');
event(graphHost.querySelector('.block-graph-comment'), 'click'); await settle();
assert.equal(input().value, 'the call');
press('Function'); await settle();
assert.equal(input().value, 'from the graph'); press('Cancel');
console.log('PASS Wasm comments in the Graph: list, refresh, the selected instruction or the function');

// Readable: an open view follows an agent's comment without reading the lift again.
event(document.querySelector('#graph-toggle'), 'click');
let lifts = 0;
const annotations = backend.fetcher;
backend.fetcher = async (url, options) => {
  if (url.startsWith('/api/wasm/functions')) return Response.json({});
  if (!url.startsWith('/api/wasm/pseudocode')) return annotations(url, options);
  lifts++;
  const index = Number(new URL(url, 'http://local').searchParams.get('function')), comment = index === 5 ? 'stale from the lift' : backend.saved(index);
  return Response.json({schema: 'wasm-pseudocode-v1', artifact_id: '9', function_index: index, name: 'run', byte_size: 100, status: 'complete',
    instruction_count: 2, fallback_count: 0, spill_count: 0, omissions: [], line_count: 2, window: {line_offset: 0, next_line_offset: null},
    ...(comment ? {analyst_comments: {analyst_comment: comment, instructions: []}} : {}),
    lines: [[0, 0, 0, []], [1, 1, 2, [[48, 52]]]], text: 'func run\n  run()\n'});
};
global.readWasmFunctionIndex = async () => ({index: [5, 6], size: new Map([[5, 4], [6, 4]]), names: new Map(), status: 'decoded', omissions: []});
const readableHost = document.querySelector('#source-readable-host');
const readable = models.readable({host: readableHost, editor, button: document.querySelector('#readable-toggle'), initialFunction: () => 5});
readable.sync(source); event(document.querySelector('#readable-toggle'), 'click'); await settle(); await tick();
const note = () => readableHost.querySelector('.wasm-readable-note').textContent;
const remark = () => readableHost.querySelector('.wasm-readable-comment')?.textContent;
assert.equal(note(), 'from the graph', 'The store replaces the comment the lift was read with');
assert.equal(remark(), `; ${HOSTILE} ; the call`);
const row = readableHost.querySelectorAll('.wasm-readable-line')[1];
backend.write(5, null, 'changed by an agent'); backend.write(5, 48, ''); await tick();
assert.equal(note(), 'changed by an agent'); assert.equal(remark(), '; the call');
assert.equal(readableHost.querySelectorAll('.wasm-readable-line')[1], row, 'The lines are not redrawn');
assert.equal(lifts, 1);
// `;` on a line edits the comment it shows.
const list = readableHost.querySelector('.wasm-readable-lines');
event(list, 'keydown', {key: 'ArrowDown'});
event(list, 'keydown', {key: ';'}); await settle();
assert.equal(input().value, 'the call'); press('Cancel');
event(readableHost.querySelector('.wasm-readable-write'), 'click'); await settle();
assert.equal(input().value, 'changed by an agent'); press('Cancel');
// A function read now shows the comment that read carried, before the next
// poll; one read earlier and kept never brings an old comment back.
const step = async label => {event([...readableHost.querySelectorAll('button')].find(node => node.getAttribute('aria-label') === label), 'click'); await settle();};
backend.write(6, null, 'just written');
await step('Next function');
assert.equal(note(), 'just written');
backend.write(6, null, 'written later'); await tick();
assert.equal(note(), 'written later');
await step('Previous function'); assert.equal(note(), 'changed by an agent');
await step('Next function'); assert.equal(note(), 'written later');
assert.equal(lifts, 2);
backend.write(6, null, ''); await tick(); assert.equal(note(), '');
console.log('PASS Wasm comments in Readable: an open view follows an agent without another lift; a fresh read shows its own comment; `;` and Comment');

// Carry: the dry run is shown first and nothing is written before Copy.
const carryDialog = () => document.querySelector('.wasm-carry-dialog');
const open = () => global.openWasmCarry({from: {artifact_id: '430', sha256: SHA, name: HOSTILE}, to: {artifact_id: '431', sha256: 'b'.repeat(64), name: 'new.wasm'}});
assert(open()); await settle();
assert.deepEqual(backend.carries, [{action: 'carry_wasm_annotations', artifact_id: '430', compare_artifact_id: '431', dry_run: true}]);
const report = () => carryDialog().querySelector('.wasm-carry-report').textContent;
assert.match(report(), /Would copy 2 names, 1 function comment, 0 instruction comments\./);
assert.match(report(), /2 left behind: already named there/);
assert.match(report(), /func 7 → func 9: matched only by call graph or structure/);
assert.equal(carryDialog().querySelector('img'), null);
press('Swap direction'); await settle();
assert.equal(backend.carries.at(-1).artifact_id, '431');
assert.equal(backend.carries.every(request => request.dry_run), true);
press('Copy 3 to #430'); await settle();
assert.deepEqual(backend.carries.at(-1), {action: 'carry_wasm_annotations', artifact_id: '431', compare_artifact_id: '430', dry_run: false});
assert.match(report(), /Copied 2 names/);
press('Close'); assert.equal(carryDialog(), null);
const before = backend.carries.length;
assert(open()); await settle(); press('Cancel');
assert.equal(backend.carries.length, before + 1, 'Cancel writes nothing');
backend.carryFailure = 'lost';
assert(open()); await settle(); press('Copy 3 to #431'); await settle();
assert.match(carryDialog().querySelector('.wasm-dialog-status').textContent, /could not be confirmed.*Preview again/);
press('Close');
backend.carryFailure = 'malformed';
assert(open()); await settle();
assert.match(carryDialog().querySelector('.wasm-dialog-status').textContent, /preview failed.*malformed.*Nothing was written/);
assert.equal([...carryDialog().querySelectorAll('button')].find(node => node.textContent === 'Copy').disabled, true);
press('Cancel');
backend.carryFailure = 'same';
assert(open()); await settle();
assert.match(carryDialog().querySelector('.wasm-dialog-status').textContent, /share every name and comment\. Nothing was written\.$/, 'The reason ends as a sentence');
press('Cancel');
console.log('PASS Wasm carry: dry run first, nothing written before Copy, swap, lost and refused answers shown');

for (const path of ['scripts/build-research-app.sh', 'apps/research-ui/macos/OriginTraceApp.swift', 'apps/origin-trace-backend/src/app.rs', 'apps/research-ui/index.html'])
  for (const asset of ['wasm_comments.js', 'wasm_comments.css', 'wasm_carry.js']) assert((await read(path)).includes(asset), `${path}: ${asset}`);
for (const name of ['wasm_comments.js', 'wasm_carry.js']) assert(!/innerHTML|insertAdjacentHTML|outerHTML/.test(await read(`apps/research-ui/${name}`)), name);
assert.equal(global.__injected, undefined);
console.log('PASS Wasm comments wiring: packaged and served assets, text-only insertion');
process.exit(0);
