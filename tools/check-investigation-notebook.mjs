import assert from 'node:assert/strict';
import {readFile, mkdtemp, stat, rm} from 'node:fs/promises';
import {spawn} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {webcrypto} from 'node:crypto';
import {investigationFixture} from './check-investigation-navigation.mjs';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';
const copy = value => JSON.parse(JSON.stringify(value));

export async function notebookModels(root, overrides = {}) {
  const read = path => readFile(join(root, path), 'utf8');
  const app = await readResearchUiApp(root), state = await read('apps/research-ui/app_state.js');
  const empty = state.slice(state.indexOf('      const emptyLocalAnalystWorkspace'), state.indexOf('      const emptyDecoderEngine'));
  const validator = app.slice(app.indexOf('      const analystExactKeys'), app.indexOf('      function isLocalAnalystRunner'));
  const context = {console, TextEncoder, TextDecoder, Uint8Array, Response, AbortController, setTimeout, clearTimeout, structuredClone, crypto: webcrypto, ...overrides};
  return runInNewContext(evidenceModelsSource(root)+'\n'+empty+'\n'+validator+'\n'+
    (await read('apps/research-ui/evidence_package.js'))+'\n'+(await read('apps/research-ui/investigation_navigation.js'))+'\n'+
    (await read('apps/research-ui/investigation_notebook.js'))+'\n;({api:RebInvestigationNotebook,empty:emptyLocalAnalystWorkspace,validateLibrary:isLocalAnalystWorkspace})', context);
}
function fixtureLibrary(empty) {
  const library = copy(empty()); library.generation = 1; library.updated_at_ms = 1000;
  library.files = [{id: 1, folder_id: 1, name: 'Existing research script', kind: 'analyst-script', language: 'javascript', content: 'return "never run by a notebook";', created_at_ms: 1000, updated_at_ms: 1000},
    {id: 2, folder_id: 1, name: 'Existing private note', kind: 'scratchpad', language: 'text', content: 'Synthetic ordinary note stays unchanged.', created_at_ms: 1000, updated_at_ms: 1000}]
    .map(file => ({...file, content_bytes: Buffer.byteLength(file.content)})); return library;
}
function replaceLibrary(library, request) {
  assert.equal(request.action, 'replace_local_analyst_workspace');
  return {...copy(library), generation: library.generation + 1, updated_at_ms: library.updated_at_ms + 1, folders: copy(request.folders),
    files: copy(request.files).map(file => ({...file, content_bytes: Buffer.byteLength(file.content),
      created_at_ms: library.files.find(old => old.id === file.id)?.created_at_ms ?? library.updated_at_ms + 1, updated_at_ms: library.files.find(old => old.id === file.id && ['id','folder_id','name','kind','language','content'].every(key => old[key] === file[key]))?.updated_at_ms ?? library.updated_at_ms + 1}))};
}
const baselineEvent = () => copy(investigationFixture({artifacts: [], handle: async () => false, release() {}}).event);
export async function checkNotebookCore(root) {
  const {api, empty, validateLibrary} = await notebookModels(root);
  assert(api.validate(api.empty()));
  const artifact = {session_id: '11', artifact_id: '7', sha256: 'a'.repeat(64), byte_size: 90, kind: 'javascript'};
  const reference = api.artifactReference(artifact, {start: 1, end: 4});
  const doc = {...copy(api.empty()), next_pin_id: 2, pins: [{id: 1, name: 'Evidence', note: '<script>inert</script>', reference: copy(reference)}]};
  assert(api.validate(doc));
  for (const candidate of [{...doc, permissions: []}, {...doc, next_pin_id: 1}, {...doc, pins: [doc.pins[0], doc.pins[0]]},
    {...doc, pins: [{...doc.pins[0], note: '雪'.repeat(683)}]}, {...doc, pins: [{...doc.pins[0], name: '\ud800'}]},
    {...doc, pins: [{...doc.pins[0], reference: {...reference, url: 'https://fixture.invalid'}}]}]) assert.equal(api.validate(candidate), false);
  const bounded = {...copy(api.empty()), next_pin_id: 65, pins: Array.from({length: 64}, (_, index) => ({...copy(doc.pins[0]), id: index + 1, note: ''}))};
  assert(api.validate(bounded)); assert.equal(api.validate({...bounded, next_pin_id: 66, pins: [...bounded.pins, {...copy(doc.pins[0]), id: 65}]}), false);
  let remaining = 32768 - Buffer.byteLength(JSON.stringify(bounded));
  for (const pin of bounded.pins) {const bytes = Math.min(remaining, 2048); pin.note = 'x'.repeat(bytes); remaining -= bytes;}
  assert.equal(remaining, 0); assert.equal(Buffer.byteLength(JSON.stringify(bounded)), 32768); assert(api.validate(bounded));
  bounded.pins.at(-1).note += 'x'; assert.equal(api.validate(bounded), false);
  assert.throws(() => api.strictParse('{"pins":[],"p\\u0069ns":[]}'), /duplicate/);
  assert.throws(() => api.strictParse('['.repeat(18)+'0'+']'.repeat(18)), /structure/);
  assert.equal(api.strictParse('{"content":"retained\x7ftext"}').content, 'retained\x7ftext');
  assert.throws(() => api.strictParse('{"content":"bad\x01text"}'), /./);
  assert.throws(() => api.strictParse('{"content":"\ud800"}'), /UTF-8/);
  assert.equal(api.validate({...doc, pins: [{...doc.pins[0], name: 'bad\x7fname'}]}), false);
  assert.equal(api.validate({...doc, pins: [{...doc.pins[0], note: 'bad\x7fnote'}]}), false);
  assert.equal(api.readNotebook({kind: 'analyst-script', language: 'javascript', content: JSON.stringify(doc)}), null);
  assert.equal(api.readNotebook({kind: 'scratchpad', language: 'json', content: '{"broken":'}), null);
  let context = {events: [baselineEvent()], artifacts: [artifact]}; const getContext = () => context;
  assert.equal((await api.resolve(reference, getContext)).status, 'ready');
  context.artifacts = [{...artifact, sha256: 'b'.repeat(64)}]; assert.equal((await api.resolve(reference, getContext)).status, 'changed');
  context.artifacts = [artifact, {...artifact, session_id: '12'}]; assert.equal((await api.resolve(reference, getContext)).status, 'ambiguous');
  context.artifacts = Array.from({length: 501}, (_, index) => ({...artifact, artifact_id: String(index + 100)})); context.artifacts.push(artifact);
  assert.equal((await api.resolve(reference, getContext)).status, 'ready', 'Catalog entries after 500 remain addressable');
  context.artifacts.push({...artifact, session_id: '12'}); assert.equal((await api.resolve(reference, getContext)).status, 'ambiguous');
  context.artifacts = []; assert.equal((await api.resolve(reference, getContext)).status, 'missing');
  const event = context.events[0], eventRef = await api.eventReference(event, getContext);
  const ready = await api.resolve(eventRef, getContext); assert.equal(ready.status, 'ready');
  context.events = [{...event, payload: event.payload.replace(/^../, '41')}];
  assert.equal(api.stillMatches(eventRef, ready, getContext), false, 'Late microtask replacement fails receiving guard');
  assert.equal((await api.resolve(eventRef, getContext)).status, 'changed');
  await assert.rejects(api.eventReference(event, getContext), /changed/);
  context.events = [event, {...event}]; assert.equal((await api.resolve(eventRef, getContext)).status, 'ambiguous');
  assert.throws(() => api.eventCanonical({...event, unknown_extension: {payload: 'unbounded'}}), /identity/);
  context.events = []; assert.equal((await api.resolve(eventRef, getContext)).status, 'missing');
  let releaseHash;
  const delayed = await notebookModels(root, {crypto: {subtle: {digest: async (...args) => {await new Promise(resolve => {releaseHash = resolve;}); return webcrypto.subtle.digest(...args);}}}});
  context.events = [event]; const pinning = delayed.api.eventReference(event, getContext); context.events = [{...event, status_code: 201}]; releaseHash(); await assert.rejects(pinning, /changed/);
  let library = fixtureLibrary(empty), mode = 'ready', pending = [], calls = [];
  library.files[1].content += '\x7f'; library.files[1].content_bytes++;
  assert(validateLibrary(library), 'Existing Analyst scratchpads permit DEL content');
  assert(JSON.stringify(library).includes('\x7f'), 'The normal JSON encoder retains legal DEL text');
  const initialFiles = copy(library.files);
  const fetcher = async (url, options = {}) => {
    calls.push({url, method: options.method ?? 'GET'});
    const captured = copy(library);
    if (mode === 'hold') await new Promise(resolve => pending.push(resolve));
    if (options.method === 'POST') {
      if (mode === 'conflict') return Response.json({error: 'Fixture changed elsewhere'}, {status: 409});
      if (mode === 'error') return Response.json({error: 'Fixture disk is full.'}, {status: 500});
      if (mode === 'dropped') throw new Error('Fixture connection lost');
      if (mode === 'not-json') return new Response('<html>', {status: 502});
      const request = JSON.parse(options.body); assert.equal(request.expected_generation, library.generation);
      library = replaceLibrary(library, request);
      if (mode === 'wrong-receipt') return Response.json(captured);
      const response = copy(library); response.folders = response.folders.map(folder => ({parent_id: folder.parent_id, name: folder.name, id: folder.id}));
      return Response.json(response);
    }
    if (mode === 'malformed') return Response.json({bad: true});
    return Response.json(captured);
  };
  const store = api.createStore({fetcher, validateLibrary});
  assert(await store.load());
  const file = {id: 3, folder_id: 1, name: 'Fixture.reb-notebook.json', kind: 'scratchpad', language: 'json', content: JSON.stringify(doc)};
  assert(await store.save(file), 'Object member order never invalidates a Swift-compatible receipt');
  assert.deepEqual(library.files.slice(0, 2).map(({updated_at_ms, ...file}) => file), initialFiles.map(({updated_at_ms, ...file}) => file));
  assert(calls.every(call => ['/api/local-analyst', '/api/local-analyst/actions'].includes(call.url)));
  // The store answered that it did not save: that is what the notice says, and
  // the next save may go out.
  for (const [refusal, notice] of [['conflict', 'Not saved: Fixture changed elsewhere. Choose Reload library, then save again.'], ['error', 'Not saved: Fixture disk is full.']]) {
    mode = refusal; const before = copy(library); assert.equal(await store.save(file), null);
    assert.equal(store.model.notice, notice); assert.equal(store.model.uncertain, false); assert.equal(store.model.refused, true); assert.deepEqual(library, before);
    mode = 'ready'; file.name = `${refusal}.reb-notebook.json`; assert(await store.save(file), 'A refusal does not block the next save'); assert.equal(store.model.refused, false);
  }
  // No usable answer came, so the save may be stored.
  for (const failure of ['dropped', 'not-json', 'wrong-receipt']) {
    file.name = `${failure}.reb-notebook.json`; mode = failure; assert.equal(await store.save(file), null); assert.equal(store.model.uncertain, true); assert.equal(store.model.refused, false);
    assert.match(store.model.notice, /^Save could not be confirmed: .+\. Choose Reload library before saving again\.$/);
    const count = calls.length; assert.equal(await store.save(file), null); assert.equal(calls.length, count, 'Unknown POST outcomes cannot be retried automatically');
    mode = 'ready'; assert(await store.load());
  }
  mode = 'hold'; const loading = store.load(); store.cancel(); assert.equal(await loading, null); const generation = store.model.library.generation;
  for (const release of pending.splice(0)) release(); await new Promise(resolve => setTimeout(resolve, 0)); assert.equal(store.model.library.generation, generation);
  const saving = store.save(file); store.cancel(); assert.equal(await saving, null); assert(store.model.uncertain);
  for (const release of pending.splice(0)) release(); await new Promise(resolve => setTimeout(resolve, 0));
  mode = 'ready'; assert(await store.load());
  mode = 'malformed'; const last = store.model.library; assert.equal(await store.load(), null); assert.equal(store.model.library, last);
  mode = 'ready'; await store.load();
  const removed = await store.save(file, true); assert(removed); assert(!library.files.some(value => value.id === 3));
  // The library has no limit of its own, so the notebook sets none: 4,000 files
  // of 3 MiB together load, and a notebook saves among them.
  library = copy(empty()); library.generation = 1; library.updated_at_ms = 1000;
  library.files = Array.from({length: 4000}, (_, index) => ({id: index + 1, folder_id: 1, name: `Existing ${index}`,
    kind: 'scratchpad', language: 'text', content: 'x'.repeat(800), content_bytes: 800, created_at_ms: 1000, updated_at_ms: 1000}));
  assert(await store.load(), store.model.notice); assert(await store.save({...file, id: 4001}), store.model.notice); assert.equal(library.files.length, 4001);
  library = fixtureLibrary(empty); library.files.push({...file, content: '{"broken":', content_bytes: 10, created_at_ms: 1000, updated_at_ms: 1000});
  assert(await store.load()); const beforeCorrupt = calls.length;
  assert.equal(await store.save(file), null); assert.equal(calls.length, beforeCorrupt, 'Malformed scratchpad must not be overwritten');
  const slowBody = api.createStore({fetcher: async () => new Response(new ReadableStream({start() {}, cancel: () => new Promise(() => {})})), validateLibrary});
  const stalled = slowBody.load(); await new Promise(resolve => setTimeout(resolve, 0)); assert.equal(slowBody.model.busy, true);
  slowBody.cancel(); assert.equal(await stalled, null); assert.equal(slowBody.model.busy, false, 'Cancel does not wait for a stalled answer');
  for (const path of ['apps/origin-trace-backend/src/app.rs', 'apps/research-ui/macos/OriginTraceApp.swift', 'scripts/build-research-app.sh', 'apps/research-ui/index.html'])
    assert((await readFile(join(root, path), 'utf8')).includes('investigation_notebook.js'), path);
  await checkNotebookStoredRecords(root);
  await checkNotebookController(root);
  console.log('PASS notebook closed document, full scoped fingerprints, unknown extension refusal, async receiving guard, private library preservation, save receipts, refusals told apart from unanswered saves, a library above 1 MiB and cancellation (not rendered QA)');
}


// Version 3 records, and records older than the newest window. All synthetic.
const version3 = (sequence, type, fields) => ({protocol_version: 3, session_id: '11', sequence_number: sequence, monotonic_time_ns: `${sequence}000`,
  process_id: 17, thread_id: 4, tab_id: 2, navigation_id: '0', frame_id: '17', artifact_id: '0', parent_event_id: '0', request_id: '0',
  browser_context_id_high: '0', browser_context_id_low: '0', encoded_data_length: '0', decoded_body_length: '0', status_code: 0, error_code: 0,
  resource_type: 0, flags: 0, initiator_request_id: 0, initiator_process_id: 0, payload_truncated: false, type, ...fields});
const payload = text => ({payload_size: Buffer.byteLength(text), payload_encoding: 'hex', payload: Buffer.from(text).toString('hex')});
export async function checkNotebookStoredRecords(root) {
  const {api} = await notebookModels(root);
  const request = version3('41', 'request_started', {category: 'network', request_id: '91', scheme_class: 1, loader_kind: 1, ...payload('GET fixture.invalid')});
  // The backend sends the decoded sample beside the stored record.
  const words = [3 | 128 << 16, 23, 595, 1023, 1, 5119], sample = Buffer.alloc(128);
  words.forEach((word, index) => sample.writeUInt32LE(word >>> 0, index * 4));
  const wasm = version3('42', 'wasm_dispatch_observation', {category: 'vm', artifact_id: '7', payload_size: 128, payload_encoding: 'hex', payload: sample.toString('hex')});
  const sent = {...wasm, wasm_observation: {status: 'decoded', function_index: 23, module_byte_offset: 595, selector: 1023, table_count: 1, sample_index: 5119}};
  assert(api.eventCanonical(request).includes('"scheme_class":1'), 'A version 3 request keeps its scheme and loader in its fingerprint');
  assert.equal(api.eventCanonical(sent), api.eventCanonical(wasm), 'What the backend derives from the payload is not part of the stored record');
  assert.throws(() => api.eventCanonical({...request, scheme_label: 'https'}), /identity/, 'A field nobody declared is still refused');

  // Neither record is in the newest window: both are read from the store.
  let stored = {41: [request], 42: [sent]}, reads = [], events = [];
  const readRecord = async (reference, signal) => {reads.push([reference.session, reference.process, reference.sequence, signal]); return stored[reference.sequence];};
  const context = () => ({events, artifacts: [], readRecord}), windowOnly = () => ({events, artifacts: []});
  for (const record of [request, sent]) {
    const reference = copy(await api.eventReference(record, context)), {signal} = new AbortController();
    const ready = await api.resolve(reference, context, signal);
    assert.equal(ready.status, 'ready', `${record.type} outside the window is verified in the store`);
    assert.deepEqual(reads.at(-1), ['11', '17', record.sequence_number, signal], 'The read names one record and can be stopped');
    assert(api.stillMatches(reference, ready, context));
    events = [{...record, status_code: 201}];
    assert.equal(api.stillMatches(reference, ready, context), false, 'A different record that arrived in the window meanwhile is not accepted');
    events = [];
    await assert.rejects(api.eventReference(record, windowOnly), /missing/, 'Without a store read the window still decides');
    const outside = await api.resolve(reference, windowOnly);
    assert.equal(outside.status, 'missing'); assert.match(outside.message, /outside the retained window/);
  }
  const reference = await api.eventReference(request, context), before = reads.length;
  events = [request];
  assert.equal((await api.resolve(reference, context)).status, 'ready'); assert.equal(reads.length, before, 'A record in the window is not read again');
  events = [];
  stored = {41: [{...request, status_code: 503}]}; assert.equal((await api.resolve(reference, context)).status, 'changed');
  stored = {41: [request, {...request}]}; assert.equal((await api.resolve(reference, context)).status, 'ambiguous');
  stored = {41: []}; const gone = await api.resolve(reference, context);
  assert.equal(gone.status, 'missing'); assert.match(gone.message, /not in the stored session/, 'Absence is claimed only after the store answered');
  const failed = await api.resolve(reference, () => ({events, artifacts: [], readRecord: async () => {throw new Error('fixture store is busy');}}));
  assert.equal(failed.status, 'unavailable', 'A failed read is not reported as absence'); assert.match(failed.message, /fixture store is busy/);

  // The whole window and catalog count, not their first or last 5,000 entries.
  events = [request, ...Array.from({length: 5000}, (_, index) => version3(String(index + 100), 'request_started', {category: 'network', ...payload('GET fixture.invalid')}))];
  assert.equal((await api.resolve(reference, windowOnly)).status, 'ready');
  const artifact = {session_id: '11', artifact_id: '7', sha256: 'a'.repeat(64), byte_size: 90, kind: 'javascript'};
  const catalog = [...Array.from({length: 5000}, (_, index) => ({...artifact, artifact_id: String(index + 100)})), artifact];
  assert.equal((await api.resolve(api.artifactReference(artifact), () => ({events: [], artifacts: catalog}))).status, 'ready');
  console.log('PASS notebook version 3 records: scheme and loader fingerprinted, derived fields left out, records outside the window verified in the store, missing/changed/ambiguous/unreadable told apart (production module, not rendered QA)');
}

// Explicit real-store check. The caller supplies the built backend; the normal
// browser fixture never presents its synthetic store as disk persistence proof.
export async function checkNotebookPersistence(root, binary) {
  const directory = await mkdtemp(join(tmpdir(), 'reb-notebook-store-'));
  const endpoint = join(directory, 'endpoint'), path = join(directory, 'library.json');
  let child, url, errors = '';
  const start = async () => {
    child = spawn(binary, ['--port', '0', '--store', join(directory, 'events'), '--trace-store', join(directory, 'trace'),
      '--signal-store', join(directory, 'signals'), '--artifacts', join(directory, 'artifacts'),
      '--api-collection', join(directory, 'collection'), '--local-analyst', path, '--endpoint-file', endpoint], {cwd: root, stdio: ['ignore', 'ignore', 'pipe']});
    child.stderr.on('data', value => {errors = (errors + String(value)).slice(-4096);});
    let spawnError; child.once('error', error => {spawnError = error;});
    for (let index = 0; index < 200; index++) {
      if (spawnError) throw spawnError;
      if (child.exitCode !== null) throw new Error(`Backend exited: ${errors}`);
      try {url = (await readFile(endpoint, 'utf8')).trim(); if ((await fetch(url + '/api/local-analyst')).ok) return;} catch {}
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error('Notebook backend startup deadline exceeded.');
  };
  const stop = async () => {
    if (!child?.pid || child.exitCode !== null || child.signalCode !== null) return;
    const exited = new Promise(resolve => child.once('exit', resolve));
    child.kill('SIGTERM'); const timer = setTimeout(() => child.kill('SIGKILL'), 1000);
    await exited; clearTimeout(timer);
  };
  try {
    const {api, validateLibrary} = await notebookModels(root); await start();
    const connect = () => api.createStore({fetcher: (route, options) => fetch(url + route, options), validateLibrary});
    const store = connect(); assert(await store.load());
    const doc = copy(api.empty()); doc.next_pin_id = 2;
    doc.pins = [{id: 1, name: 'Authored persistent note', note: 'Synthetic only', reference: {type: 'captured-artifact', session: '11', artifact: '7', sha256: 'a'.repeat(64), bytes: 10, range: null}}];
    const file = {id: 1, folder_id: 1, name: 'Authored.reb-notebook.json', kind: 'scratchpad', language: 'json', content: JSON.stringify(doc)};
    assert(await store.save(file)); const persisted = JSON.parse(await readFile(path, 'utf8'));
    assert.equal(persisted.files[0].content, file.content); assert.equal((await stat(path)).mode & 0o777, 0o600);
    await stop(); await rm(endpoint, {force: true}); await start();
    const reopened = connect(); assert(await reopened.load()); assert.deepEqual(JSON.parse(reopened.model.library.files[0].content), doc);
    const stale = await fetch(url + '/api/local-analyst/actions', {method: 'POST', headers: {'Content-Type': 'application/json'},
      body: JSON.stringify({action: 'replace_local_analyst_workspace', expected_generation: 0, folders: persisted.folders, files: []})});
    assert.equal(stale.status, 409); assert.equal(JSON.parse(await readFile(path, 'utf8')).files[0].content, file.content);
    console.log('PASS actual Rust notebook HTTP save, user-only persistence, process restart/reload and stale generation refusal');
  } finally {await stop(); await rm(directory, {recursive: true, force: true});}
}
if (process.argv[2] === '--persistence') {
  assert(process.argv[3], 'Pass the built origin-trace-backend executable.');
  await checkNotebookPersistence(process.argv[4] || new URL('..', import.meta.url).pathname, process.argv[3]);
}

// Exercise the actual mounted editor handler as well as its pure helpers. This
// does not claim geometry, native input, focus visibility or browser acceptance.
export async function checkNotebookController(root) {
  const document = {activeElement: null};
  class Node {
    constructor(tag) {this.tagName = tag.toUpperCase(); this.tabIndex = ['BUTTON','INPUT','SELECT','TEXTAREA'].includes(this.tagName) ? 0 : -1; this.children = []; this.dataset = {}; this.listeners = new Map(); this.attributes = {}; this.value = ''; this.hidden = false; this.disabled = false; this.open = false; this.scrollTop = 0; this.className = ''; this.classList = {add: name => {this.className += ` ${name}`;}};}
    append(...nodes) {for (const node of nodes) {node.parentElement = this; this.children.push(node);}}
    replaceChildren(...nodes) {this.children = []; this.append(...nodes);}
    setAttribute(key, value) {this.attributes[key] = value;}
    addEventListener(type, fn) {this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);}
    async fire(type, details = {}) {const event = {type, target: this, defaultPrevented: false, preventDefault() {this.defaultPrevented = true;}, stopPropagation() {}, ...details}; for (const fn of this.listeners.get(type) ?? []) await fn(event); return event;}
    getClientRects() {for (let node = this; node; node = node.parentElement) if (node.hidden) return []; return [{}];}
    contains(node) {return node === this || this.children.some(child => child.contains(node));}
    querySelector(selector) {return this.querySelectorAll(selector)[0] ?? null;}
    querySelectorAll(selector) {const match = node => selector === 'button, input, select, textarea, [tabindex]' ? ['BUTTON','INPUT','SELECT','TEXTAREA'].includes(node.tagName) || Object.hasOwn(node.attributes, 'tabindex') : selector.startsWith('#') ? node.id === selector.slice(1) : selector.startsWith('.') ? node.className.split(/\s+/).includes(selector.slice(1)) : selector.startsWith('[data-pin-id=') ? node.dataset.pinId === selector.match(/"([^"]+)"/)[1] : false; const found = []; const visit = node => {for (const child of node.children) {if (match(child)) found.push(child); visit(child);}}; visit(this); return found;}
    focus() {if (!this.disabled && !this.hidden) document.activeElement = this;}
    select() {}
    showModal() {this.open = true; this.querySelector('#notebook-close')?.focus();}
    close() {this.open = false;}
  }
  document.body = new Node('body'); document.createElement = tag => new Node(tag);
  const button = new Node('button'); document.body.append(button); button.focus();
  const {api, empty, validateLibrary} = await notebookModels(root, {document, window: {addEventListener() {}}, location: {protocol: 'http:'}});
  let library = fixtureLibrary(empty), saves = 'ready', failContext = false, posts = 0, opened = 0, hold = false, release;
  const original = copy(library.files), artifact = {session_id: '11', artifact_id: '7', sha256: 'a'.repeat(64), byte_size: 90, kind: 'javascript'};
  let selection = {kind: 'artifact', artifact, range: {start: 1, end: 4}}, readRecord = async () => [], openReference = () => {opened++; return true;};
  const fetcher = async (_url, options = {}) => {if (hold) await new Promise(resolve => {release = resolve;}); if (options.method === 'POST') {posts++; if (saves === 'refused') return Response.json({error: 'Fixture changed elsewhere'}, {status: 409});
    library = replaceLibrary(library, JSON.parse(options.body)); if (saves === 'dropped') throw new Error('Fixture connection lost');} return Response.json(library);};
  const ui = api.mount({button, protocol: 'http:', validateLibrary, fetcher,
    getContext: () => {if (failContext) throw new Error('Authored unavailable retained window'); return {artifacts: [artifact], events: [baselineEvent()], readRecord: (reference, signal) => readRecord(reference, signal)};},
    getSelection: () => selection, openReference: (...values) => openReference(...values)});
  const node = id => document.body.querySelector(`#notebook-${id}`);
  // An observation older than the newest window: read to pin it, read again to
  // save and open it, and stopped by whatever the reader does next.
  async function checkStoredPin() {
    const older = {...baselineEvent(), sequence_number: '8'}, reads = [], until = async (done, reason) => {
      for (let turn = 0; turn < 200 && !done(); turn++) await new Promise(resolve => setTimeout(resolve, 1));
      assert(done(), reason);
    };
    selection = {kind: 'event', event: older}; readRecord = async reference => {reads.push(reference.sequence); return [older];};
    await node('add').fire('click'); await node('editor').fire('submit');
    assert.deepEqual(reads, ['8', '8'], 'The stored record is checked when it is pinned and again before the save');
    assert.deepEqual(JSON.parse(library.files[2].content).pins.map(pin => pin.reference.sequence), [undefined, '8']);
    let answer, still, signal;
    readRecord = (_reference, owner) => {signal = owner; return new Promise(resolve => {answer = resolve;});};
    const stopped = node('open').fire('click'); await until(() => answer, 'Opening reads the stored record');
    await node('cancel').fire('click'); assert.equal(signal.aborted, true, 'Stop ends the read');
    answer([older]); await stopped; assert.equal(ui.dialog.open, true, 'A stopped check opens nothing');
    readRecord = async () => [older];
    let finish; openReference = (reference, token, current) => {still = current; assert.equal(reference.sequence, '8'); assert.equal(token, api.eventCanonical(older)); return new Promise(resolve => {finish = resolve;});};
    const refused = node('open').fire('click'); await until(() => finish, 'A verified record goes to its view');
    assert.equal(still(), true); finish(false); await refused;
    assert.equal(ui.dialog.open, true, 'A view that could not open the record leaves the notebook up'); assert(node('cancel').hidden);
    finish = null; const accepted = node('open').fire('click'); await until(() => finish, 'Open can be tried again');
    finish(true); await accepted; assert.equal(ui.dialog.open, false);
    await ui.show(); await document.body.querySelector('[data-pin-id="3"]').fire('click');
    await node('delete-pin').fire('click'); await node('delete-pin').fire('click'); assert.equal(JSON.parse(library.files[2].content).pins.length, 1);
    selection = {kind: 'artifact', artifact, range: {start: 1, end: 4}};
  }
  // A save that did not go through keeps the draft, and the reload it asks for
  // keeps it too, unless the saved notebook itself changed.
  async function checkKeptDraft() {
    const text = () => [node('pin-name').value, node('pin-note').value], pins = () => JSON.parse(library.files[2].content).pins;
    const edit = async note => {node('pin-note').value = note; await node('pin-note').fire('input');};
    await document.body.querySelector('[data-pin-id="1"]').fire('click'); await edit('Refused note');
    saves = 'refused'; await node('editor').fire('submit'); saves = 'ready';
    assert.equal(node('notice').textContent, 'Not saved: Fixture changed elsewhere. Choose Reload library, then save again. Your draft is kept.');
    assert.deepEqual(text(), ['Mounted source', 'Refused note']); assert.equal(node('save').disabled, false); assert.equal(ui.hasUnsavedWork(), true);
    library = {...library, generation: library.generation + 1}; await node('refresh').fire('click');
    assert.match(node('notice').textContent, /your draft is kept/); assert.deepEqual(text(), ['Mounted source', 'Refused note']);
    await node('editor').fire('submit'); assert.equal(pins()[0].note, 'Refused note', 'The kept draft can be saved after the reload');
    // The save was stored, only its answer was lost.
    await edit('Stored note'); saves = 'dropped'; await node('editor').fire('submit'); saves = 'ready';
    assert.match(node('notice').textContent, /^Save could not be confirmed: Fixture connection lost\..*Your draft is kept\.$/); assert.equal(node('save').disabled, true);
    await edit('Stored note, then more'); await node('refresh').fire('click');
    assert.match(node('notice').textContent, /had been stored\. Your later edits are kept/); assert.deepEqual(text(), ['Mounted source', 'Stored note, then more']);
    await node('editor').fire('submit'); assert.equal(pins()[0].note, 'Stored note, then more');
    await edit('Stored again'); saves = 'dropped'; await node('editor').fire('submit'); saves = 'ready'; await node('refresh').fire('click');
    assert.match(node('notice').textContent, /had been stored\. The pin and note/); assert.equal(ui.hasUnsavedWork(), false); assert.deepEqual(text(), ['Mounted source', 'Stored again']);
    // The same notebook was changed elsewhere: the draft stays, but cannot replace it.
    await edit('Late draft'); const other = JSON.parse(library.files[2].content); other.pins[0].note = 'Written elsewhere';
    library = {...copy(library), generation: library.generation + 1}; library.files[2].content = JSON.stringify(other); library.files[2].content_bytes = Buffer.byteLength(library.files[2].content);
    await node('refresh').fire('click'); assert.match(node('notice').textContent, /cannot be saved over it/); assert.deepEqual(text(), ['Mounted source', 'Late draft']); assert.equal(node('save').disabled, true);
    await node('discard').fire('click'); await node('refresh').fire('click'); await document.body.querySelector('[data-pin-id="1"]').fire('click'); assert.deepEqual(text(), ['Mounted source', 'Written elsewhere']);
  }
  await ui.show(); node('new-name').value = 'Mounted case'; await document.body.querySelector('.notebook-create').fire('submit');
  assert.equal(library.files.length, 3); await node('add').fire('click');
  node('pin-name').value = 'Mounted source'; await node('pin-name').fire('input'); node('pin-note').value = 'Authored note'; await node('pin-note').fire('input');
  assert.equal(ui.hasUnsavedWork(), true, 'A pin draft is unsaved work');
  await node('editor').fire('submit'); assert.equal(ui.hasUnsavedWork(), false, 'A saved pin leaves no unsaved work');
  assert.equal(JSON.parse(library.files[2].content).pins.length, 1, 'Mounted Save must call its retained-context function, not pass its result as a function');
  assert(node('cancel').hidden, 'Successful verification releases its busy state');
  await checkKeptDraft();
  await node('open').fire('click'); assert.equal(opened, 1); assert.equal(ui.dialog.open, false);
  await ui.show(); await node('add').fire('click');
  failContext = true; const before = posts; await node('editor').fire('submit');
  assert.equal(posts, before, 'Failed new-pin verification makes no persistence request');
  assert(node('cancel').hidden, 'Rejected verification releases busy state and preserves the editor'); assert.equal(node('save').disabled, false);
  failContext = false; await node('editor').fire('submit'); assert.equal(JSON.parse(library.files[2].content).pins.length, 2);
  await node('delete-pin').fire('click'); await node('delete-pin').fire('click'); assert.equal(JSON.parse(library.files[2].content).pins.length, 1);
  await checkStoredPin();
  hold = true; const refresh = node('refresh').fire('click'); await Promise.resolve();
  assert.equal(ui.hasUnsavedWork(), false, 'Loading the library is not unsaved work');
  assert.equal(document.activeElement, node('cancel'));
  assert((await ui.dialog.fire('keydown', {key: 'Tab'})).defaultPrevented); assert.equal(document.activeElement, node('close'));
  assert((await ui.dialog.fire('keydown', {key: 'Tab', shiftKey: true})).defaultPrevented); assert.equal(document.activeElement, node('cancel'));
  node('close').focus(); assert.equal((await ui.dialog.fire('keydown', {key: 'Tab'})).defaultPrevented, false, 'Interior native tab order is not replaced');
  hold = false; release(); await refresh; assert.equal(document.activeElement, node('close'), 'Completion preserves the newer keyboard focus choice');
  await node('delete-book').fire('click'); hold = true; const deleting = node('delete-book').fire('click'); await Promise.resolve();
  assert.equal(ui.hasUnsavedWork(), true, 'A library write in flight is unsaved work'); hold = false; release(); await deleting;
  assert.equal(ui.hasUnsavedWork(), false); assert.deepEqual(library.files, original);
  console.log('PASS mounted Notebook create/pin/Save/open/delete handlers, failed verification recovery and unrelated-file preservation (DOM/controller fixture; not rendered QA)');
}
