// Wasm function names (protocol/wasm-annotations-v1.md). Runs the shipped
// evidence_names.js and wasm_function_names.js, and the Inspect, Graph and
// Flow hooks, in a LinkeDOM document; only HTTP is substituted. This is not
// rendered QA: tools/origin-trace-rendered-ui test39 covers the packaged app.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {namesModels} from './check-evidence-names.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const root = new URL('..', import.meta.url).pathname;
const read = path => readFile(join(root, path), 'utf8');
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
const SHA = 'a'.repeat(64), OTHER = 'b'.repeat(64);

// The empty library comes from app_state.js, so this fixture follows the
// shipped Analyst shape.
let emptyLibrary = null;
function library() {
  const value = JSON.parse(JSON.stringify(emptyLibrary()));
  value.generation = 1; value.updated_at_ms = 1000;
  return value;
}
function server(initial) {
  // names: module SHA-256 -> Map(function index -> name), as the annotation
  // store answers them; `page` caps a page so more than one is read.
  const state = {library: initial, posts: [], gets: [], names: new Map(), revision: 0, reads: [], page: 2, comments: 0, unreadable: new Set()};
  const listed = () => `"wasm-${state.revision}-${state.comments}"`;
  state.write = (sha, index, name) => {
    const names = state.names.get(sha) ?? new Map();
    if (name) names.set(index, name); else names.delete(index);
    state.names.set(sha, new Map([...names].sort(([a], [b]) => a - b))); state.revision++;
  };
  const annotations = (url, options) => {
    if (options.method === 'POST') {
      const {action, sha256, entries: [entry], ...rest} = JSON.parse(options.body);
      assert.equal(action, 'set_wasm_annotations'); assert.deepEqual(rest, {});
      state.posts.push({sha256, ...entry});
      const saved = state.names.get(sha256)?.get(entry.function) ?? '';
      const result = {schema: 'wasm-annotation-result-v1', sha256, file: `${sha256}.json`, revision: state.revision, saved: 0, unchanged: 0, conflicts: 0, refused: 0, not_saved: [], not_saved_omitted: 0};
      if (state.refuse) return Response.json({error: state.refuse, code: 'invalid_request'}, {status: 400});
      if (saved === entry.name) result.unchanged = 1;
      else if (saved !== (entry.expected_name ?? '')) {
        result.conflicts = 1;
        result.not_saved = [{function: entry.function, field: 'name', status: 'conflict', analyst_name: saved || null}];
      } else {result.saved = 1; state.write(sha256, entry.function, entry.name);}
      return state.lost ? new Response('{"cut":') : Response.json(result);
    }
    const query = new URL(url, 'http://local').searchParams, sha = query.get('sha256');
    if (!sha) {
      const condition = options.headers?.['If-None-Match'] ?? null;
      state.reads.push(condition);
      if (condition === listed()) return new Response(null, {status: 304, headers: {etag: listed()}});
      return Response.json({schema: 'wasm-annotation-modules-v1', total: state.names.size, notice: '',
        modules: [...state.names].map(([sha256, names]) => state.unreadable.has(sha256)
          ? {sha256, tag: 'damaged', status: 'malformed', revision: null, counts: {named: 0, commented: 0, instruction_comments: 0}}
          : {sha256, tag: `${[...names]}-${state.comments}`, status: 'ready', revision: 1, counts: {named: names.size, commented: 0, instruction_comments: 0}})}, {headers: {etag: listed()}});
    }
    state.reads.push(`${sha[0]}:${query.get('after') ?? ''}`);
    const left = [...state.names.get(sha) ?? []].filter(([index]) => !query.has('after') || index > Number(query.get('after')));
    const rows = left.slice(0, state.page).map(([index, name]) => ({function: index, analyst_name: name}));
    return Response.json({schema: 'wasm-annotations-v1', sha256: sha, rows, next_after: left.length > rows.length ? rows.at(-1).function : null});
  };
  const tag = () => `"local-analyst-${state.library.generation}"`;
  state.fetcher = async (url, options = {}) => {
    if (url.startsWith('/api/wasm/annotations')) return annotations(url, options);
    if (options.method !== 'POST') {
      const condition = options.headers?.['If-None-Match'] ?? null;
      state.gets.push(condition);
      if (condition && condition === tag()) return new Response(null, {status: 304, headers: {etag: tag()}});
      return Response.json(state.library, {headers: {etag: tag()}});
    }
    const request = JSON.parse(options.body);
    state.posts.push(request);
    if (request.expected_generation !== state.library.generation) return Response.json({error: 'stale'}, {status: 409});
    state.library = {...state.library, generation: state.library.generation + 1,
      files: request.files.map(file => ({...file, content_bytes: Buffer.byteLength(file.content), created_at_ms: 1000, updated_at_ms: 1001}))};
    return Response.json(state.library);
  };
  return state;
}

async function checkDocument() {
  const models = await namesModels(root);
  const {api, validateLibrary} = models;
  emptyLibrary = models.emptyLibrary;
  const identity = api.wasmFunctionIdentity(SHA, 5);
  assert.deepEqual({...identity}, {type: 'wasm-function', sha256: SHA, function: 5});
  assert.equal(api.wasmFunctionKey(SHA, 5), `wasm-function:${SHA}:5`, 'The key the backend uses');
  for (const [sha, index] of [[SHA.toUpperCase(), 1], [SHA, -1], [SHA, 1.5], [SHA, 4294967296], ['abc', 1]]) assert.equal(api.wasmFunctionIdentity(sha, index), null);
  const v1 = api.empty();
  assert.equal(v1.contract_version, 1);
  assert(api.validate(v1), 'Version 1 still validates');
  // Version 2 is what an earlier build saved: it still reads, other names keep
  // it, and this document takes no new Wasm name.
  const named = {...v1, contract_version: 2, wasm_modules: [{sha256: SHA, functions: [{function: 5, name: 'encode_payload'}]}]};
  assert(api.validate(named));
  assert.throws(() => api.apply(v1, identity, 'x'), /exact identity/);
  assert.equal(api.index(named).get(api.keyOf(identity)), 'encode_payload');
  const request = {type: 'captured-request', origin: 'live', session: '1', process: '2', sequence: '3', request: '4'};
  const both = api.serialize(api.apply(named, request, 'mint'));
  assert(api.validate(both));
  assert.deepEqual(both.wasm_modules, named.wasm_modules, 'Saving another name keeps the Wasm names an earlier build saved');
  assert.equal(api.serialize(api.apply(v1, request, 'mint')).contract_version, 1);
  for (const bad of [
    {...v1, wasm_modules: []},
    {...named, wasm_modules: [{sha256: SHA, functions: []}]},
    {...named, wasm_modules: [{sha256: SHA, functions: [{function: 1, name: 'x'}, {function: 1, name: 'y'}]}]},
    {...named, wasm_modules: [{sha256: SHA, functions: [{function: 1, name: 'x'}]}, {sha256: SHA, functions: [{function: 2, name: 'y'}]}]},
    {...named, wasm_modules: [{sha256: SHA, functions: [{function: 1, name: 'x', note: 'n'}]}]},
    {...named, wasm_modules: [{sha256: SHA, functions: [{function: 1, name: 'a‮b'}]}]},
    {...named, contract_version: 3},
  ]) assert.equal(api.validate(bad), false, JSON.stringify(bad).slice(0, 120));
  const full = {...named, wasm_modules: [{sha256: SHA, functions: Array.from({length: 501}, (_, i) => ({function: i, name: 'n'}))}]};
  assert.equal(api.validate(full), false, 'Wasm names share the 500-name bound');
  full.wasm_modules[0].functions.pop();
  assert(api.validate(full));
  // The Rust validator and this one must agree; the backend's own unit tests
  // pin the same cases (wasm_names/tests.rs).
  const file = content => ({id: 1, folder_id: 1, name: 'Evidence names.reb-names.json', kind: 'scratchpad', language: 'json', content});
  assert.equal(api.locate({files: [file(JSON.stringify(named))]}).status, 'ready');
  assert.equal(api.locate({files: [file('{"document_kind":"reb-evidence-names","contract_version":9}')]}).status, 'malformed');
  // Shared with wasm_names/tests.rs `numbers_are_integers_written_as_integers`:
  // a fraction or exponent is refused even where it equals an integer.
  const text = JSON.stringify(named);
  for (const [from, to] of [['"function":5', '"function":5.0'], ['"contract_version":2', '"contract_version":2.0'], ['"function":5', '"function":5e0']]) {
    assert.equal(api.readDocument(file(text.replace(from, to))), null, to);
    assert.equal(api.locate({files: [file(text.replace(from, to))]}).status, 'malformed', to);
  }
  assert(api.readDocument(file(text.replace('"name":"encode_payload"', '"name":"1.5e3 is text"'))), 'Digits inside strings are text');
  assert(validateLibrary(library()));
  console.log('PASS Wasm names document: sha256 + full-index key, version 2 only while a Wasm name exists, closed groups, shared 500-name bound, malformed refused');
}

async function checkSurfaces() {
  const dom = parseHTML('<!doctype html><html><body><section id="screen-sources"><div id="source-name-host"></div><div class="source-tree-row" data-artifact-id="9" tabindex="0">module.wasm</div><div id="editor"><div id="source-graph-host" hidden></div><div id="source-code-wrap" tabindex="0"><div id="source-code"></div></div></div><button id="graph-toggle">Graph</button></section></body></html>');
  const {document, window, Event} = dom;
  // LinkeDOM lacks these; the editor and graph call them.
  window.HTMLElement.prototype.select ??= function select() {};
  window.HTMLElement.prototype.scrollIntoView ??= function scrollIntoView() {};
  document.hasFocus ??= () => true;
  // The caret selection a click would leave; LinkeDOM has none of its own.
  let caret = null;
  const context = {document, window, Event, getSelection: () => caret ? {rangeCount: 1, anchorNode: caret} : {rangeCount: 0, anchorNode: null},
    location: {protocol: 'http:'}, addEventListener: () => {}, requestAnimationFrame: fn => setTimeout(fn, 0),
    cancelAnimationFrame: clearTimeout, getComputedStyle: () => ({getPropertyValue: () => ''}), innerHeight: 800, dispatchEvent: () => true};
  const extra = `${await read('apps/research-ui/wasm_function_names.js')}\n${await read('apps/research-ui/block_graph.js')}\n${await read('apps/research-ui/block_graph_view.js')}\n${await read('apps/research-ui/block_graph_panels.js')}`;
  const {api, validateLibrary, global, wasm, panel: createPanel} = await namesModels(root, context, extra, ', wasm: RebWasmFunctionNames, panel: createSourceGraphPanel');
  const store = server(library());
  let renders = 0;
  const heard = [];
  const controller = api.mount({fetcher: store.fetcher, validateLibrary, onChange: () => {renders++; wasm.changed();},
    onReachable: ({lost, back}) => heard.push([[...lost], [...back]])});
  assert(await controller.load(), controller.model.message);

  // Inspect: a header row gets a slot and a rename button inside its excerpt;
  // a call row gets its callee's slot; body rows get nothing.
  const line = text => {
    const row = document.createElement('span'); row.className = 'source-line';
    const gutter = document.createElement('button'); gutter.className = 'source-gutter';
    const excerpt = document.createElement('span'); excerpt.className = 'source-excerpt';
    const value = document.createElement('span'); value.className = 'source-text'; value.textContent = text; excerpt.append(value);
    row.append(gutter, excerpt); document.querySelector('#source-code').append(row); return row;
  };
  const header = line('function    func 5 (type 1)'), call = line('func 2      call { function_index: 5 }'), body = line('func 5      i32.const 7');
  wasm.decorateInspectRow(header, {kind: 'function', function_index: 5, text: 'func 5 (type 1)'}, SHA);
  wasm.decorateInspectRow(call, {kind: 'instruction', function_index: 2, target_function_index: 5, text: 'call'}, SHA);
  wasm.decorateInspectRow(body, {kind: 'instruction', function_index: 5, text: 'i32.const 7'}, SHA);
  assert.equal(header.dataset.wasmFunction, '5'); assert.equal(call.dataset.wasmFunction, '5');
  assert.equal(body.dataset.wasmFunction, '5', 'A body row stands for its containing function');
  assert.equal(body.dataset.wasmBody, 'true'); assert.equal(body.querySelector('.wasm-function-name'), null, 'A body row shows no name of its own');
  assert.equal(header.children.length, 2, 'The grid keeps its gutter and excerpt');
  assert.equal(header.querySelector('.source-text').textContent, 'function    func 5 (type 1)', 'Captured text is unchanged');
  const rename = header.querySelector('.wasm-function-rename');
  assert.equal(rename.getAttribute('aria-label'), 'Rename func 5');

  // Rename through the shared editor, with a hostile name.
  rename.click();
  const input = () => document.querySelector('#source-name-host input'), form = () => document.querySelector('#source-name-host form');
  assert(input(), 'The editor opens in the Sources slot');
  const hostile = '<img src=x onerror="globalThis.__rebInjected=1">';
  input().value = hostile;
  form().dispatchEvent(new Event('submit', {cancelable: true}));
  for (let i = 0; i < 20 && store.posts.length === 0; i++) await settle();
  for (let i = 0; i < 10; i++) await settle();
  assert.equal(store.posts.length, 1, 'One save');
  assert.deepEqual(store.posts[0], {sha256: SHA, function: 5, name: hostile, expected_name: null}, 'One entry, with the name it was read with');
  assert.equal(store.library.generation, 1, 'The Analyst library is not written');
  assert.equal(wasm.nameOf(SHA, 5), hostile);
  assert.equal(wasm.nameOf(OTHER, 5), null, 'Other bytes are another module');
  assert(renders > 0);
  assert.equal(header.querySelector('.wasm-function-name').textContent, hostile, 'The open listing refreshes in place');
  assert.equal(call.querySelector('.wasm-function-target').textContent, hostile, 'The call row names its callee');
  assert.equal(document.querySelectorAll('img').length, 0, 'A name is never parsed as HTML');
  assert.equal(global.__rebInjected, undefined);

  // The module's names file becomes unreadable: the names last read stay on
  // screen, and the app hears of it once, and once more when the file reads again.
  store.unreadable.add(SHA); store.revision++;
  const beforeDamage = renders;
  await controller.poll();
  assert.equal(wasm.nameOf(SHA, 5), hostile, 'A names file that cannot be read keeps the names last read');
  assert.equal(header.querySelector('.wasm-function-name').textContent, hostile);
  assert.equal(renders, beforeDamage, 'No name changed');
  assert.deepEqual(heard, [[[SHA], []]], 'The app is told which module');
  store.revision++; await controller.poll();
  assert.equal(heard.length, 1, 'It is told once');
  store.unreadable.delete(SHA); store.write(SHA, 5, 'repaired'); await controller.poll();
  assert.equal(wasm.nameOf(SHA, 5), 'repaired', 'A repaired file is read again');
  assert.deepEqual(heard[1], [[], [SHA]]);
  store.unreadable.add(SHA); store.revision++; await controller.poll();
  assert.deepEqual(heard[2], [[SHA], []], 'A second failure is told again');
  store.unreadable.delete(SHA); store.write(SHA, 5, hostile); await controller.poll();
  assert.equal(wasm.nameOf(SHA, 5), hostile);

  // F2 inside a marked element renames that function; text fields keep F2.
  // LinkeDOM has no KeyboardEvent; a plain event carries the key.
  const press = target => {const event = new Event('keydown', {bubbles: true, cancelable: true}); Object.defineProperty(event, 'key', {value: 'F2'}); target.dispatchEvent(event); return event.defaultPrevented;};
  const label = () => input()?.getAttribute('aria-label') ?? null;
  // Rows are spans and never take focus: a real click leaves it on the code
  // view. The row the pointer pressed names the function under the cursor.
  controller.close(false);
  const wrap = document.querySelector('#source-code-wrap');
  call.querySelector('.source-text').dispatchEvent(new Event('pointerdown', {bubbles: true}));
  assert(press(wrap), 'F2 on the code view after a click on a call row renames its callee');
  assert.equal(label(), 'Researcher name for func 5'); assert.equal(input().value, hostile);
  controller.close(false);
  // A body row (an instruction or locals) renames the function containing it.
  body.querySelector('.source-text').dispatchEvent(new Event('pointerdown', {bubbles: true}));
  assert(press(wrap), 'F2 on a body row renames its containing function');
  assert.equal(label(), 'Researcher name for func 5');
  controller.close(false);
  // A tree row always renames the file.
  header.querySelector('.source-text').dispatchEvent(new Event('pointerdown', {bubbles: true}));
  assert.equal(press(document.querySelector('.source-tree-row')), false, 'A tree row keeps the file rename');
  assert(press(wrap), 'The pointed header row renames its function');
  controller.close(false);
  const field = document.createElement('input'); header.append(field);
  assert.equal(press(field), false, 'Text fields keep the key');
  field.remove();

  // Graph: the title shows the name beside the captured title, the list row
  // shows both, and the panel marks itself for F2.
  global.loadWasmFunctionGraph = async () => { throw Object.assign(new Error('offline'), {name: 'AbortError'}); };
  global.readWasmFunctionIndex = async () => ({index: [4, 5], size: new Map([[4, 10], [5, 20]]), names: new Map([[5, '$helper']]), status: 'decoded', omissions: []});
  const host = document.querySelector('#source-graph-host'), button = document.querySelector('#graph-toggle'), editor = document.querySelector('#editor');
  const panel = createPanel({host, editor, button, closeOn: null, revealOffset: () => {}});
  panel.sync({kind: 'wasm', source_type: 'artifact', artifact_id: '9', sha256: SHA});
  button.click();
  for (let i = 0; i < 10; i++) await settle();
  assert.equal(host.dataset.wasmFunction, '5', 'The largest function opens and is marked');
  const analyst = host.querySelector('.block-graph-analyst-name');
  assert.equal(analyst.textContent, hostile); assert.equal(analyst.hidden, false);
  assert.equal(host.querySelector('.block-graph-title').textContent, '$helper (func 5)', 'The captured title stays');
  const renameGraph = host.querySelector('.block-graph-rename');
  assert(renameGraph && !renameGraph.disabled);
  host.querySelector('.block-graph-fn-wrap button[aria-haspopup]').click();
  const rows = [...host.querySelectorAll('.block-graph-fn-row')];
  assert.equal(rows.length, 2);
  assert.equal(rows[1].querySelector('.block-graph-fn-name').textContent, '$helper (func 5)');
  assert.equal(rows[1].querySelector('.block-graph-fn-analyst').textContent, hostile);
  assert.equal(rows[0].querySelector('.block-graph-fn-analyst'), null);
  const filter = host.querySelector('.block-graph-fn-menu input');
  filter.value = 'onerror'; filter.dispatchEvent(new Event('input'));
  assert.equal(host.querySelectorAll('.block-graph-fn-row').length, 1, 'The filter matches researcher names');
  host.querySelector('.block-graph-fn-menu input').dispatchEvent(Object.defineProperty(new Event('keydown', {bubbles: true, cancelable: true}), 'key', {value: 'Escape'}));
  // WebKit can leave focus on the body or the code view after a click on the
  // graph: the open Graph still names the function it draws.
  controller.close(false);
  assert(press(document.body), 'F2 with focus on the body renames the open graph function');
  assert.equal(label(), 'Researcher name for $helper (func 5)');
  controller.close(false);
  // The rows stay. With the Graph open, the most recent pointer interaction
  // decides between a listing row and the Graph; the caret never does.
  const other = line('function    func 4 (type 0)');
  wasm.decorateInspectRow(other, {kind: 'function', function_index: 4, text: 'func 4 (type 0)'}, SHA);
  const pointer = node => node.dispatchEvent(new Event('pointerdown', {bubbles: true}));
  pointer(other.querySelector('.source-text'));
  assert(press(wrap));
  assert.equal(label(), 'Researcher name for func 4', 'A row pressed after the Graph names that row');
  controller.close(false);
  // WebKit: a canvas click leaves the text selection on the row it was on.
  // The caret stays on func 4, the Graph is pressed, then F2 on the body or
  // the code view must name the Graph's function.
  caret = other.querySelector('.source-text').firstChild;
  pointer(host.querySelector('.block-graph-canvas') ?? host);
  for (const focus of [document.body, wrap]) {
    assert(press(focus), 'F2 after a press on the Graph');
    assert.equal(label(), 'Researcher name for $helper (func 5)', 'A caret left on a row does not outrank a later Graph press');
    controller.close(false);
  }
  // The Graph moving to another function is a Graph interaction too: a row
  // pressed before Previous function loses to the function now drawn.
  pointer(header.querySelector('.source-text'));
  host.querySelector('button[aria-label="Previous function"]').click();
  for (let i = 0; i < 5; i++) await settle();
  assert.equal(host.dataset.wasmFunction, '4');
  assert(press(wrap));
  assert.equal(label(), 'Researcher name for func 4', 'The function the Graph moved to wins over an earlier row press');
  controller.close(false);
  // A row press beside a hidden linear listing cannot outrank the Graph.
  document.querySelector('#editor').setAttribute('data-graph-linear-hidden', '');
  pointer(header.querySelector('.source-text'));
  assert(press(wrap));
  assert.equal(label(), 'Researcher name for func 4', 'A hidden listing does not outrank the Graph');
  controller.close(false);
  document.querySelector('#editor').removeAttribute('data-graph-linear-hidden');
  caret = null;
  // An entry left focused after it was hidden (a closed popover row) is not
  // the function under the cursor: F2 on it names the Graph's function.
  const shelf = document.createElement('div'); shelf.hidden = true;
  const stale = document.createElement('button'); stale.className = 'block-graph-fn-row';
  wasm.mark(stale, SHA, 1, 'func 1'); shelf.append(stale); document.querySelector('#screen-sources').append(shelf);
  pointer(host);
  assert(press(stale), 'F2 on a hidden entry falls through');
  assert.equal(label(), 'Researcher name for func 4', 'A hidden func 1 entry does not name func 1');
  controller.close(false); shelf.remove();
  // A Graph reveal can leave focus on a listing row (in CI, the call into
  // func 1 that starts func 2's first block). After a Graph press, F2 on that
  // row names the Graph's function.
  pointer(host.querySelector('.block-graph-canvas') ?? host);
  assert(press(call), 'F2 on a revealed row beside the Graph');
  assert.equal(label(), 'Researcher name for func 4', 'A focused listing row does not outrank a later Graph press');
  controller.close(false);
  console.log('PASS Wasm names surfaces: Inspect headers and call targets, in-place refresh, F2 routing, hostile names as text, Graph title and function list with filter (LinkeDOM; not rendered QA)');
}

// The Flow panel itself, with one Wasm node: Rename in Details, focus after
// a save, and the mark cleared when the session changes.
async function checkFlow() {
  const dom = parseHTML('<!doctype html><html><body><div id="flow"></div></body></html>');
  const {document, window, Event} = dom;
  window.HTMLElement.prototype.select ??= function select() {};
  window.HTMLElement.prototype.scrollIntoView ??= function scrollIntoView() {};
  document.hasFocus ??= () => true;
  let focused = null;
  window.HTMLElement.prototype.focus = function focus() { focused = this; };
  const node = {id: 0, kind: 'wasm', context: 0, status: 'resolved', function_index: 5, sha256: SHA, artifact_id: '9', url: 'https://wasm.test/m.wasm', script_id: 3, hits: 2, stacks: 1, entries: 1, leaves: 1};
  // One page of a complete generation, and the stacks through the node.
  const graph = {schema: 'flow-graph-v2', session_id: '1', generation: '1', evidence: 'observed', complete: true, cursor: 0, next_cursor: null, node_count: 1, edge_count: 0,
    coverage: {caught_up: true, artifacts_caught_up: true, folded_bytes: '64', store_end: '64', malformed_records: 0}, stacks: {records: {request_initiator_stack: 1}, not_walked: {}, distinct: 1, occurrences: 2, decoded: 1},
    not_shown: [], contexts: [{id: 0, first_node: 0, process_id: 1, execution_context_id: '7', origin: 'https://wasm.test', origins: [], frame_ids: [], tab_ids: [], counts: {}}],
    nodes: [node], edges: []};
  const paths = {schema: 'flow-graph-paths-v1', session_id: '1', generation: '1', total: 1, occurrences: 2, cursor: 0, next_cursor: null, nodes: [0], edges: [], paths: []};
  const store = server(library());
  const fetcher = async (url, options) => String(url).startsWith('/api/flow-graph/paths') ? Response.json(paths) : String(url).startsWith('/api/flow-graph') ? Response.json(graph) : store.fetcher(url, options);
  // No Worker here, so the Graph pane's pipeline runs on this thread.
  const context = {document, window, Event, location: {protocol: 'http:'}, addEventListener: () => {}, fetch: fetcher,
    requestAnimationFrame: fn => setTimeout(() => fn(performance.now()), 0), cancelAnimationFrame: clearTimeout, performance, queueMicrotask, MessageChannel,
    getComputedStyle: () => ({getPropertyValue: () => ''}), innerHeight: 800, innerWidth: 1180, devicePixelRatio: 1, dispatchEvent: () => true, URLSearchParams, AbortSignal};
  const scripts = ['wasm_function_names.js', 'graph_layout_client.js', 'block_graph.js', 'request_stack.js', 'flow_graph_model.js', 'flow_graph_layout_order.js', 'flow_graph_layout_place.js', 'flow_graph_layout_route.js', 'flow_graph_layout.js', 'flow_graph_worker.js', 'flow_graph.js', 'flow_graph_viewport.js', 'flow_graph_draw.js', 'flow_graph_select.js', 'flow_graph_details.js', 'flow_graph_input.js'];
  const extra = (await Promise.all(scripts.map(name => read(`apps/research-ui/${name}`)))).join('\n');
  const {api, validateLibrary, wasm, panel: createFlow, flowGraphKey} = await namesModels(root, context, extra, ', wasm: RebWasmFunctionNames, panel: createFlowGraphPanel, flowGraphKey: flowGraphNodeKey');
  const controller = api.mount({fetcher: store.fetcher, validateLibrary, onChange: () => wasm.changed()});
  assert(await controller.load(), controller.model.message);
  const host = document.querySelector('#flow');
  const flow = createFlow({host, open: () => {}, available: () => true});
  flow.show({session: '1'});
  for (let i = 0; i < 40 && !host.querySelector('.flow-graph-canvas'); i++) await settle();
  for (let i = 0; i < 40; i++) await settle();
  flow.select(flowGraphKey(node), {reveal: false});
  for (let i = 0; i < 10; i++) await settle();
  const details = host.querySelector('.flow-graph-details-toggle');
  if (details?.getAttribute('aria-pressed') !== 'true') details?.click();
  for (let i = 0; i < 10; i++) await settle();
  assert.equal(host.dataset.wasmFunction, '5', `The selected Wasm card marks the panel: ${JSON.stringify({state: host.querySelector('.flow-graph-state')?.textContent, selected: flow.selection?.(), canvas: !!host.querySelector('.flow-graph-canvas'), details: host.querySelector('.flow-graph-details-toggle')?.getAttribute('aria-pressed')})}`);
  const rename = host.querySelector('[data-wasm-rename]');
  assert(rename, 'Details offers Rename for a Wasm card');
  rename.focus(); rename.click();
  const input = host.querySelector('.flow-graph-name-host input');
  assert(input, 'The editor opens in the Flow slot');
  input.value = 'mix_state';
  host.querySelector('.flow-graph-name-host form').dispatchEvent(new Event('submit', {cancelable: true}));
  for (let i = 0; i < 40 && wasm.nameOf(SHA, 5) !== 'mix_state'; i++) await settle();
  for (let i = 0; i < 10; i++) await settle();
  assert.equal(wasm.nameOf(SHA, 5), 'mix_state');
  assert(!rename.isConnected, 'Details was redrawn after the save');
  assert(focused && focused.isConnected && focused !== document.body, `Focus returns to a control, not the body: ${focused?.tagName}`);
  assert(focused.matches('[data-wasm-rename], .flow-graph-canvas'), `Focus returns to the redrawn Rename or the canvas: ${focused?.outerHTML?.slice(0, 80)}`);
  assert.equal(host.querySelector('[data-wasm-rename]').textContent, 'Rename');
  // Another session: the previous function is not selected, so F2 must not
  // rename it.
  flow.show({session: '2'});
  assert.equal(host.dataset.wasmFunction, undefined, 'A session change clears the mark');
  console.log('PASS Wasm names in Flow: Details Rename, focus back on the redrawn control after a save, mark cleared on session change (LinkeDOM; not rendered QA)');
}

// Names an agent saves reach an open UI on the 2 s tick: unchanged stores cost
// one conditional read each, answered 304.
async function checkPoll() {
  const {document, window} = parseHTML('<!doctype html><html><body></body></html>');
  const {api, validateLibrary, emptyLibrary: empty} = await namesModels(root, {document, window, location: {protocol: 'http:'}, addEventListener: () => {}});
  emptyLibrary = empty;
  const store = server(library());
  let renders = 0;
  const controller = api.mount({fetcher: store.fetcher, validateLibrary, onChange: () => renders++});
  assert(await controller.load(), controller.model.message);
  store.gets.length = 0; renders = 0;
  assert.equal(await controller.poll(), false, 'Nothing changed');
  assert.deepEqual(store.gets, ['"local-analyst-1"'], 'One conditional read per tick');
  assert.equal(renders, 0);
  assert.deepEqual(store.reads.splice(0), [null, '"wasm-0-0"'], 'And one for the annotation store');
  // Agents name functions of two modules, more than one page of the first.
  for (const [sha, index, name] of [[SHA, 3, 'agent_named'], [SHA, 4, 'b'], [SHA, 9, 'c'], [OTHER, 1, 'd']]) store.write(sha, index, name);
  const nameOf = (sha, index) => controller.nameOf(api.wasmFunctionIdentity(sha, index));
  assert.equal(await controller.poll(), true, 'New names are adopted on the next tick');
  assert.deepEqual([nameOf(SHA, 3), nameOf(SHA, 9), nameOf(OTHER, 1), nameOf(OTHER, 2)], ['agent_named', 'c', 'd', null]);
  assert.equal(renders, 1, 'The views re-render once');
  assert.deepEqual(store.reads.splice(0), ['"wasm-0-0"', 'a:', 'a:4', 'b:'], 'Each changed module is read in pages');
  assert(controller.has('wasm-function'));
  // Only the module that changed is read again; a comment re-renders nothing.
  store.write(OTHER, 2, 'e');
  assert.equal(await controller.poll(), true);
  assert.deepEqual(store.reads.splice(0), ['"wasm-4-0"', 'b:']);
  store.comments++; renders = 0;
  assert.equal(await controller.poll(), false);
  assert.equal(renders, 0);
  store.gets.length = 0; store.reads.length = 0;
  assert.equal(await controller.poll(), false);
  assert.deepEqual([store.gets, store.reads.splice(0)], [['"local-analyst-1"'], ['"wasm-5-1"']]);

  // A rename that lost to an agent shows the agent's name and keeps both
  // choices; the retry replaces exactly what was shown.
  const direct = api.createStore({fetcher: store.fetcher, validateLibrary});
  assert(await direct.load());
  const three = api.wasmFunctionIdentity(SHA, 3);
  store.write(SHA, 3, 'agent_again');
  const lost = await direct.rename(three, 'mine', 'agent_named');
  assert(lost.conflict && lost.current === 'agent_again' && !lost.ok, lost.message);
  assert.equal(direct.nameOf(three), 'agent_again');
  assert((await direct.rename(three, 'mine', lost.current)).ok);
  assert.equal(direct.nameOf(three), 'mine'); assert.equal(direct.nameOf(api.wasmFunctionIdentity(SHA, 4)), 'b');
  assert((await direct.rename(three, 'mine', 'mine')).unchanged);
  // The store's own refusal is shown; an answer that was lost is not a claim.
  store.refuse = 'This text looks like a captured credential or value.';
  assert.match((await direct.rename(three, 'eyJ', 'mine')).message, /^Not saved\. This text looks like/);
  store.refuse = null; store.lost = true;
  assert.match((await direct.rename(three, 'after', 'mine')).message, /could not be confirmed/);
  store.lost = false;
  assert((await direct.rename(three, 'after', 'mine')).unchanged, 'Checking again finds it saved');
  // A name saved while a read is under way is not undone by that read.
  store.write(SHA, 4, 'moved');
  const reading = direct.poll();
  assert((await direct.rename(three, 'last', 'after')).ok);
  await reading;
  assert.equal(direct.nameOf(three), 'last');
  await direct.poll();
  assert.deepEqual([direct.nameOf(three), direct.nameOf(api.wasmFunctionIdentity(SHA, 4))], ['last', 'moved']);

  // A backend without the store: names its Analyst document holds still show.
  const old = {...copyOf(api.empty()), contract_version: 2, wasm_modules: [{sha256: SHA, functions: [{function: 3, name: 'from_before'}]}]};
  const content = JSON.stringify(old), before = server(library());
  before.library.files = [{id: 1, folder_id: 1, name: 'Evidence names.reb-names.json', kind: 'scratchpad',
    language: 'json', content, content_bytes: Buffer.byteLength(content), created_at_ms: 1000, updated_at_ms: 1000}];
  const fallback = api.createStore({validateLibrary, fetcher: async (url, options) => url.startsWith('/api/wasm/')
    ? Response.json({error: 'Not found'}, {status: 404}) : before.fetcher(url, options)});
  assert(await fallback.load(), fallback.model.message);
  assert.equal(fallback.nameOf(three), 'from_before');
  console.log('PASS Wasm names store: 304 while unchanged, changed modules read in pages, an agent-set name on the next tick, per-entry conflict, refusal and lost receipt, a save during a read, and a backend without the store');
}
const copyOf = value => JSON.parse(JSON.stringify(value));

// The Graph keeps keyboard focus through its own reveal and popover: the
// three ways focus left it in WebKit before F2.
async function checkGraphFocus() {
  const dom = parseHTML('<!doctype html><html><body><section id="screen-sources"><div id="source-name-host"></div><div id="editor"><div id="source-graph-host" hidden></div><div id="source-code-wrap" tabindex="0"><div id="source-code"><span class="source-line" data-local-line="0"><span class="source-text">call</span></span></div></div></div><button id="graph-toggle">Graph</button></section></body></html>');
  const {document, window, Event} = dom;
  window.HTMLElement.prototype.select ??= function select() {};
  window.HTMLElement.prototype.scrollIntoView ??= function scrollIntoView() {};
  document.hasFocus ??= () => true;
  let focused = null;
  window.HTMLElement.prototype.focus = function focus() { focused = this; };
  const context = {document, window, Event, location: {protocol: 'http:'}, addEventListener: () => {}, requestAnimationFrame: fn => setTimeout(fn, 0),
    cancelAnimationFrame: clearTimeout, getComputedStyle: () => ({getPropertyValue: () => ''}), innerHeight: 800, dispatchEvent: () => true, devicePixelRatio: 1};
  const extra = ['wasm_function_names.js', 'block_graph_model.js', 'block_graph_layout.js', 'block_graph.js', 'block_graph_view.js', 'block_graph_panels.js'];
  const {api, validateLibrary, global, panel: createPanel, layout} = await namesModels(root, context,
    (await Promise.all(extra.map(name => read(`apps/research-ui/${name}`)))).join('\n'), ', panel: createSourceGraphPanel, layout: blockGraphLayout');
  const store = server(library());
  const controller = api.mount({fetcher: store.fetcher, validateLibrary});
  assert(await controller.load());
  // Two laid-out blocks, so Enter can select and reveal a real block.
  const rows = '0 call 1\n2 end\n';
  const graph = {count: 2, offsets: Float64Array.from([48, 50]), ends: Float64Array.from([50, 52]), firstRow: Uint32Array.from([0, 1]),
    rowCount: Uint32Array.from([1, 1]), instructionCount: Uint32Array.from([1, 1]), flags: Uint32Array.from([3, 6]),
    from: Int32Array.from([0]), to: Int32Array.from([1]), kind: Uint8Array.from([0]), labels: [null], rows, roots: [0],
    title: 'run', status: 'decoded', instructions: 2, omissions: [], evidence: 'declared', notice: ''};
  const starts = layout.rowStarts(rows), sizes = layout.nodeSizes(graph, starts, layout.METRICS);
  global.loadWasmFunctionGraph = async ({functionIndex}) => ({graph: {...graph, functionIndex}, starts, layout: layout.layoutGraph(graph, sizes, layout.METRICS)});
  global.readWasmFunctionIndex = async () => ({index: [1, 2], size: new Map([[1, 2], [2, 4]]), names: new Map([[2, 'run']]), status: 'decoded', omissions: []});
  const host = document.querySelector('#source-graph-host'), button = document.querySelector('#graph-toggle');
  const row = document.querySelector('#source-code .source-line');
  // As in Sources: the reveal moves the listing to the offset and focuses it.
  const panel = createPanel({host, editor: document.querySelector('#editor'), button, closeOn: null, revealOffset: () => row.focus()});
  panel.sync({kind: 'wasm', source_type: 'artifact', artifact_id: '9', sha256: SHA});
  button.click();
  for (let i = 0; i < 20 && !(host.querySelector('.block-graph-stats')?.textContent ?? '').includes('block'); i++) await settle();
  const canvas = host.querySelector('.block-graph-canvas');
  const key = (target, name) => target.dispatchEvent(Object.defineProperty(new Event('keydown', {bubbles: true, cancelable: true}), 'key', {value: name}));
  // A canvas press focuses the canvas.
  focused = null;
  canvas.dispatchEvent(new Event('pointerdown', {bubbles: true, cancelable: true}));
  // Identity is compared as a boolean: printing LinkeDOM nodes in a failure
  // message never finishes.
  const where = () => focused?.className || focused?.tagName || 'nothing';
  assert(focused === canvas, `A press on the canvas focuses it, not ${where()}`);
  // Enter on a block reveals its offset, which focuses the listing row; the
  // Graph takes focus back, as for a click on a block.
  // LinkeDOM keeps no activeElement; the reveal reads it to see where focus is.
  Object.defineProperty(document, 'activeElement', {configurable: true, get: () => focused});
  key(canvas, 'ArrowDown'); key(canvas, 'Enter');
  assert(host.querySelector('.block-graph-selection')?.textContent.startsWith('loc_'), 'Enter selected and revealed a block');
  assert(focused === canvas, `A reveal started from the Graph leaves focus on the Graph, not ${where()}`);
  // Closing the Functions popover returns focus to its trigger.
  const opener = host.querySelector('.block-graph-fn-wrap button[aria-haspopup]');
  opener.click();
  const filter = host.querySelector('.block-graph-fn-menu input');
  assert(filter, 'The popover opened');
  filter.focus();
  document.body.dispatchEvent(new Event('pointerdown', {bubbles: true}));
  assert.equal(host.querySelector('.block-graph-fn-menu'), null, 'A press outside closes it');
  assert(focused === opener, `Focus inside the closed popover returns to its trigger, not ${where()}`);
  console.log('PASS Wasm names Graph focus: a canvas press focuses the canvas, a reveal from the Graph keeps focus on it, a closing popover returns focus to its trigger (LinkeDOM; not rendered QA)');
}

async function checkWiring() {
  const html = await read('apps/research-ui/index.html'), app = await readResearchUiApp(root);
  const order = ['evidence_names.js', 'wasm_function_names.js', 'app.js'].map(name => html.indexOf(`src="${name}"`));
  assert(order.every((at, i) => at > 0 && (i === 0 || at > order[i - 1])), 'Script order: names store, Wasm names, app');
  for (const path of ['scripts/build-research-app.sh', 'apps/research-ui/macos/OriginTraceApp.swift', 'apps/origin-trace-backend/src/app.rs'])
    assert((await read(path)).includes('wasm_function_names.js'), path);
  assert(app.includes("if (typeof RebWasmFunctionNames !== 'undefined') RebWasmFunctionNames.changed();"));
  assert(app.includes("if (view.wasm && typeof RebWasmFunctionNames !== 'undefined') RebWasmFunctionNames.decorateInspectRow(row, view.wasm.row(index),"));
  assert(app.includes('setInterval(() => { refresh(); followComments(evidenceNames.poll?.()); }, 2000);'), 'The 2 s tick polls the names library');
  const module = await read('apps/research-ui/wasm_function_names.js');
  assert(!/innerHTML|insertAdjacentHTML|outerHTML/.test(module), 'Names are inserted as text only');
  for (const path of ['apps/research-ui/flow_graph.js', 'apps/research-ui/xrefs_view.js', 'apps/research-ui/request_stack.js']) {
    const source = await read(path);
    assert(source.includes('RebWasmFunctionNames'), path);
  }
  // The flow graph helper names only Wasm nodes with a module digest.
  const flow = await read('apps/research-ui/flow_graph_model.js');
  const helper = flow.slice(flow.indexOf('function flowGraphAnalystName'), flow.indexOf('function flowGraphNodeName'));
  const names = {};
  const ctx = {globalThis: {RebWasmFunctionNames: {nameOf: (sha, index) => names[`${sha}:${index}`] ?? null}}};
  const named = runInNewContext(`${helper}; flowGraphAnalystName`, ctx);
  names[`${SHA}:3`] = 'mix';
  assert.equal(named({kind: 'wasm', sha256: SHA, function_index: 3}), 'mix');
  assert.equal(named({kind: 'wasm', function_index: 3}), null, 'No digest, no name');
  assert.equal(named({kind: 'javascript', sha256: SHA, function_index: 3}), null);
  console.log('PASS Wasm names wiring: packaged and served asset lists, script order, guarded app.js hooks, Flow, xrefs and Initiator consumers');
}

await checkDocument();
await checkSurfaces();
await checkFlow();
await checkPoll();
await checkGraphFocus();
await checkWiring();
