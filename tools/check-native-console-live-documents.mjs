// Live capture documents fill the native console selector without a disposable
// browser. This fixture never navigates and never executes page JavaScript.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {runInNewContext} from 'node:vm';
import {countTextSource} from './count-text-source.mjs';

// Mounts the production panel in a minimal DOM. The fixture owns `fetch`.
async function mount(root, fetch) {
  class Node {
    constructor(tag = 'div') {
      this.tagName = tag; this.children = []; this.parentNode = null; this.dataset = {}; this.style = {};
      this.attributes = {}; this.listeners = {}; this._text = ''; this.className = ''; this.value = '';
      this.hidden = false; this.disabled = false; this.scrollTop = 0; this.clientHeight = 100;
      this.clientWidth = 600; this.scrollHeight = 100; this.selectionStart = 0; this.selectionEnd = 0;
    }
    get isConnected() { return this === document.body || !!this.parentNode?.isConnected; }
    get firstElementChild() { return this.children[0]; }
    get childNodes() { return this.children; }
    get nodeType() { return this.tagName === 'text' ? 3 : 1; }
    get data() { return this.textContent; }
    get textContent() { return this._text + this.children.map(child => child.textContent).join(''); }
    set textContent(text) { this.replaceChildren(); this._text = String(text); }
    get options() { return this.children; }
    get selectedOptions() { return this.children.filter(child => child.value === this.value); }
    append(...children) {
      for (let child of children) {
        if (typeof child === 'string') { const text = new Node('text'); text.textContent = child; child = text; }
        if (child.tagName === 'fragment') { this.append(...child.children); continue; }
        child.remove(); child.parentNode = this; this.children.push(child);
      }
    }
    prepend(...children) { const rest = [...this.children]; for (const child of rest) child.remove(); this.append(...children, ...rest); }
    replaceChildren(...children) {
      for (const child of this.children) child.parentNode = null;
      this.children = []; this._text = ''; this.append(...children);
      if (this.tagName === 'select' && !this.children.some(child => child.value === this.value)) this.value = this.children[0]?.value || '';
    }
    remove() { if (this.parentNode) { this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1); this.parentNode = null; } }
    setAttribute(name, value) { this.attributes[name] = String(value); }
    getAttribute(name) { return this.attributes[name] ?? null; }
    querySelectorAll(selector) { return this.children.flatMap(child => [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)]); }
    querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
    closest(selector) { return this.matches(selector) ? this : this.parentNode?.closest(selector) ?? null; }
    contains(node) { return node === this || this.children.some(child => child.contains(node)); }
    matches(selector) {
      return selector === '*' && this.tagName !== 'text' || selector[0] === '.' ? this.className.split(' ').includes(selector.slice(1)) : selector[0] === '#' ? this.id === selector.slice(1) : this.tagName === selector;
    }
    addEventListener(name, callback) { (this.listeners[name] ??= []).push(callback); }
    async emit(name, fields = {}) {
      for (const callback of this.listeners[name] ?? []) await callback({target: this, currentTarget: this, preventDefault() {}, stopPropagation() {}, ...fields});
    }
    click() { return this.disabled ? Promise.resolve() : this.emit('click'); }
    focus() { document.activeElement = this; }
    select() {}
    reportValidity() { return true; }
    setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
    getBoundingClientRect() { return {top: 0, bottom: 100, left: 0, right: 600, width: 600, height: 100}; }
  }
  const body = new Node('body');
  const document = {
    body, activeElement: null,
    querySelector: selector => body.querySelector(selector),
    createElement: tag => new Node(tag),
    createTextNode: text => { const node = new Node('text'); node.textContent = text; return node; },
    createDocumentFragment: () => new Node('fragment'),
    addEventListener() {},
    dispatchEvent() {},
  };
  const html = await readFile(join(root, 'apps/research-ui/index.html'), 'utf8');
  const ids = [...html.matchAll(/<(\w+)[^>]*\bid="(native-console-[\w-]+)"[^>]*>/g)];
  const panel = new Node('section'); panel.id = 'native-console-panel'; body.append(panel);
  for (const [, tag, id] of ids) {
    if (id === panel.id) continue;
    const node = new Node(tag); node.id = id; panel.append(node);
  }
  const get = id => document.querySelector(`#native-console-${id}`);
  const workspace = new Node(); workspace.id = 'workspace'; body.append(workspace);
  const summary = new Node('summary');
  const menu = new Node(); menu.className = 'native-console-connection-body';
  get('connection').append(summary, menu);
  menu.append(get('start'), get('stop'), get('refresh'));
  get('target').append(new Node('option'));
  get('level').value = 'all';
  get('scroll').append(get('output'));
  get('source').value = '';
  // The Console's parts load before it, as index.html loads them.
  const [transcriptPart, resultsPart, documentStartPart, source] = await Promise.all(['native_console_transcript.js', 'native_console_results.js',
    'native_console_document_start.js', 'native_console.js'].map(name => readFile(join(root, 'apps/research-ui', name), 'utf8')));
  const context = {
    document, TextEncoder, console, setTimeout, clearTimeout, setInterval() {},
    ResizeObserver: class { observe() {} }, MutationObserver: class { observe() {} }, CustomEvent: class {},
    navigator: {clipboard: {writeText: async () => {}}},
    createNativeConsoleCompletion: () => ({close() {}, keydown() { return false; }}),
    codeViewColor: (node, text) => { node.append(document.createTextNode(text)); return node; },
    sourcePrettyTokens: () => [], fetch,
  };
  runInNewContext(`${countTextSource}\n${transcriptPart}\n${resultsPart}\n${documentStartPart}\n` + source.replace(/\}\)\(\);\s*$/, 'globalThis.testConsole = {initialize, refreshLiveDocuments, runtime, poll, watchSession: typeof watchSession === "function" ? watchSession : undefined};})();'), context);
  const settle = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };
  const select = async id => { get('target').value = id; await get('target').emit('change'); };
  const consent = async () => { get('live-consent').checked = true; await get('live-consent').emit('change'); };
  return {get, panel, api: context.testConsole, settle, select, consent};
}

export async function checkNativeConsoleLiveDocuments(root) {
  let documents = [
    {id: '11', origin: 'https://alpha.test', label: 'Alpha', url: 'https://alpha.test/a', main_frame: true},
    {id: '22', origin: 'https://alpha.test', label: 'Beta', url: 'https://alpha.test/a', main_frame: true},
  ];
  const calls = [];
  let session = null, selected = null, liveAvailable = true, nextSession = 42, binding = '7';
  const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
  const listing = () => ({...state(), document_source: 'live_capture', live_available: liveAvailable, binding_id: binding, targets: documents, truncated: false, selected_target_id: session && documents.some(item => item.id === selected) ? selected : null});
  const fetch = async (path, options) => {
    const action = options?.body ? JSON.parse(options.body) : null;
    if (path === '/api/native-console') {
      return {ok: true, status: 200, json: async () => ({...listing(), message: liveAvailable ? 'These documents come from the live capture.' : 'Live capture binding unavailable. Restart the capture.'})};
    }
    // This capture never permitted document-start scripts, so live selection
    // and consent must stay unaffected by the experiment being unavailable.
    if (path.startsWith('/api/native-console/document-start')) {
      return {ok: true, status: 200, json: async () => ({contract_version: 4, available: true, state: session ? 'ready' : 'idle', session_id: session,
        document_start: {status: 'unavailable', permitted: false, scripts: [], message: 'This live capture does not permit document-start scripts'},
        limits: {record_bytes: 4294967295, page_bytes: 8388608, retained_bytes: 67108864}})};
    }
    calls.push(action);
    assert.notEqual(action.action, 'start', 'live selection must never silently launch a disposable browser');
    if (action.action === 'connect_live') {
      assert.equal(action.confirm_live, true); assert.equal(action.binding_id, binding);
      assert.equal(Object.hasOwn(action, 'url'), false);
      assert.equal(Object.hasOwn(action, 'session_id'), false);
      assert.ok(documents.some(item => item.id === action.target_id));
      selected = action.target_id; session = String(nextSession++);
      return {ok: true, status: 200, json: async () => listing()};
    }
    assert.equal(action.session_id, session);
    if (action.action === 'stop') {
      session = null;
      return {ok: true, status: 200, json: async () => state()};
    }
    if (action.action === 'targets') return {ok: true, status: 200, json: async () => listing()};
    assert.equal(action.target_id, selected, 'runtime must address the explicitly authorized native document');
    const command = action.command;
    let runtime = {status: 'ok', text: 'Complete'};
    if (command.operation === 'evaluate') {
      assert.equal(command.source, 'location.href');
      runtime = {status: 'ok', value: {type: 'string', text: `document ${selected}`}};
    }
    if (command.operation === 'poll') runtime = {status: 'ok', messages: [], dropped: 0};
    return {ok: true, status: 200, json: async () => ({...state(), request_id: '1', runtime})};
  };
  const {get, api, settle, select, consent} = await mount(root, fetch);
  const context = {testConsole: api};
  await context.testConsole.initialize();
  assert.equal(get('mode').value, 'disposable', 'live discovery cannot change the default execution mode');
  assert.equal(get('target').options.filter(option => option.value).length, 0);
  get('url').value = 'https://disposable.test/retained-url';
  get('mode').value = 'live_capture'; await get('mode').emit('change');
  const labels = [...get('target').options].map(option => option.textContent);
  assert.match(labels.join('\n'), /Alpha/); assert.match(labels.join('\n'), /Beta/);
  assert.match(get('notice').textContent, /cannot set breakpoints, step, or inspect paused frames/);
  assert.match(get('mode-description').textContent, /not read-only/);
  assert.equal(get('start').disabled, true);
  await select('22');
  assert.equal(get('start').disabled, true, 'selection alone is not mutation consent');
  await get('start').click(); await settle(); assert.equal(calls.length, 0);
  await consent(); assert.equal(get('start').disabled, false);
  await get('start').click(); await settle();
  assert.equal(calls[0].action, 'connect_live'); assert.equal(calls[0].target_id, '22');
  assert.equal(get('target').value, '22');
  assert.equal(get('target').disabled, true, 'changing an authorized live document requires disconnect');
  get('source').value = 'location.href'; await get('source').emit('input'); await get('form').emit('submit');
  const evaluation = calls.find(call => call.command?.operation === 'evaluate');
  assert.ok(evaluation); assert.equal(evaluation.target_id, '22');
  assert.match(get('output').textContent, /document 22/);
  await get('refresh').click(); await settle();
  assert.equal(get('target').value, '22', 'refresh preserves the exact surviving document');
  documents = [{...documents[1], id: '33'}]; // Same-URL reload, new native generation.
  await get('refresh').click(); await settle();
  assert.equal(get('target').value, '22'); assert.equal(get('target').selectedOptions[0].disabled, true);
  assert.match(get('target').selectedOptions[0].textContent, /unavailable/);
  assert.equal(get('live-consent').checked, false);
  const beforeStale = calls.length;
  get('source').value = 'location.href'; await get('form').emit('submit');
  assert.equal(calls.length, beforeStale, 'invalidated selection must not dispatch');
  assert.equal(get('run').disabled, true);
  await get('stop').click(); await settle();
  assert.equal(get('mode').value, 'live_capture');
  assert.equal(get('start').disabled, true);
  await select('33'); await consent(); await get('start').click(); await settle();
  assert.equal(calls.filter(call => call.action === 'connect_live').at(-1).target_id, '33');
  assert.equal(session, '43');
  const beforeOldHandle = calls.length;
  await context.testConsole.runtime({operation: 'inspect', handle: '7', offset: 0}, '22', false, '42', 0);
  assert.equal(calls.length, beforeOldHandle, 'old value actions cannot cross reconnect');
  await get('stop').click(); await settle(); await consent();
  binding = '8'; // New browser/backend binding reuses the same numeric document ID.
  const beforeRebind = calls.length;
  await context.testConsole.refreshLiveDocuments(true);
  assert.equal(get('target').selectedOptions[0].disabled, true);
  assert.equal(get('live-consent').checked, false); assert.equal(get('start').disabled, true);
  await get('start').click(); await settle(); assert.equal(calls.length, beforeRebind);
  await select('33'); await consent(); // Explicit selection and fresh consent can use the new binding.
  documents = [];
  await context.testConsole.refreshLiveDocuments(true);
  assert.equal(get('mode').value, 'live_capture', 'disappearance must not switch to disposable mode');
  assert.equal(get('target').value, '33'); assert.equal(get('target').selectedOptions[0].disabled, true);
  assert.equal(get('live-consent').checked, false); assert.equal(get('start').disabled, true);
  await get('start').click(); await settle();
  liveAvailable = false; await context.testConsole.refreshLiveDocuments(true);
  assert.match(get('notice').textContent, /binding unavailable/); assert.equal(get('mode').value, 'live_capture');
  assert.equal(calls.some(call => call.action === 'start'), false);
  console.log('PASS native live mode requires exact document consent, preserves selection, revokes stale authorization, and never launches a fallback');
  await checkNativeConsoleSessionLifecycle(root);
}

// One backend holds one Console session. A queued Stop, an abandoned Await
// and a session ended by another window must each stay visible to this one.
async function checkNativeConsoleSessionLifecycle(root) {
  const documents = [
    {id: '11', origin: 'https://alpha.test', label: 'Alpha', url: 'https://alpha.test/a', main_frame: true},
    {id: '22', origin: 'https://alpha.test', label: 'Beta', url: 'https://alpha.test/b', main_frame: true},
  ];
  const calls = [], held = {};
  let session = null, live = true, bindingState = 'ready', busy = false, nextSession = 70;
  const hold = name => new Promise(resolve => { held[name] = resolve; });
  const release = name => { const resolve = held[name]; delete held[name]; resolve(); };
  const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
  const listing = () => ({...state(), document_source: 'live_capture', live_available: bindingState === 'ready' || bindingState === 'connected',
    binding_state: bindingState, binding_id: '7', targets: bindingState === 'connecting' ? [] : documents, truncated: false, selected_target_id: session ? '22' : null});
  const reply = value => ({ok: true, status: 200, json: async () => value});
  const fetch = async (path, options) => {
    if (path === '/api/native-console') {
      if (busy) return reply({...listing(), busy: true, dialog: {kind: 'alert'}, message: 'The page has a dialog open (alert): answer it, and the Console answers again.'});
      return reply(live ? {...listing(), message: bindingState === 'connecting' ? 'Waiting for the capture browser to connect its Console binding.' : 'These documents come from the live capture.'}
        : {...state(), message: 'Native console uses a separate disposable browser profile'});
    }
    if (path.startsWith('/api/native-console/document-start')) {
      return reply({contract_version: 4, available: true, state: session ? 'ready' : 'idle', session_id: session,
        document_start: {status: 'unavailable', permitted: false, scripts: [], message: 'Unavailable'}});
    }
    const action = JSON.parse(options.body);
    calls.push(action);
    const operation = action.command?.operation;
    const name = action.action === 'runtime' ? operation : action.action;
    if (held[`want:${name}`]) { delete held[`want:${name}`]; await hold(name); }
    if (action.action === 'connect_live' || action.action === 'start') { session = String(nextSession++); return reply(live ? listing() : {...state(), targets: documents, truncated: false}); }
    assert.equal(action.session_id, session, 'an action addresses the backend session');
    if (action.action === 'stop') { session = null; return reply(state()); }
    if (action.action === 'targets') return reply(live ? listing() : {...state(), targets: documents, truncated: false});
    let runtime = {status: 'ok', value: {type: 'number', text: '1'}};
    if (operation === 'poll') runtime = {status: 'ok', messages: [], dropped: 0};
    if (operation === 'evaluate' && action.command.source === 'fixture.promise') runtime = {status: 'ok', value: {type: 'promise', text: 'Promise {<pending>}', handle: '9'}};
    if (operation === 'await') runtime = {status: 'ok', value: {type: 'number', text: '2'}};
    return reply({...state(), request_id: '1', runtime});
  };
  const want = name => { held[`want:${name}`] = true; };
  const {get, panel, api, settle, select, consent} = await mount(root, fetch);
  const connect = async () => {
    get('mode').value = 'live_capture'; await get('mode').emit('change');
    await api.refreshLiveDocuments(true); await select('22'); await consent();
    await get('start').click(); await settle();
    assert.equal(get('badge').textContent, 'Connected');
  };
  await api.initialize();

  // The binding is still waiting for the capture browser: a wait, not an error.
  bindingState = 'connecting';
  get('mode').value = 'live_capture'; await get('mode').emit('change');
  await api.refreshLiveDocuments(true);
  assert.match(get('notice').textContent, /Waiting for the capture browser/);
  assert.equal(get('notice').dataset.kind, 'status');
  bindingState = 'ready';

  // A dialog of the page holds the listing up: its documents stay, with why.
  busy = true;
  await api.refreshLiveDocuments(true);
  assert.match(get('notice').textContent, /dialog open \(alert\)/);
  assert.equal(get('notice').dataset.kind, 'status', 'a page that is held up is no lost connection');
  assert.equal(get('target').children.length, 3, 'the last documents stay listed');
  busy = false;
  await api.refreshLiveDocuments(true);
  assert.doesNotMatch(get('notice').textContent, /dialog open/);
  get('mode').value = 'disposable'; await get('mode').emit('change');

  // Refresh and then Stop, both queued behind a quiet poll. Refresh changes the
  // selection generation; the Stop clicked for this session is still sent.
  await connect();
  const identity = session;
  want('poll'); const poll = api.poll(); await settle();
  assert.ok(held.poll, 'the quiet poll is in flight');
  assert.equal(get('stop').disabled, false, 'a background poll does not block Stop');
  // Each click waits behind the held poll, so neither is awaited here.
  const refreshed = get('refresh').click();
  const stopped = get('stop').click(); await settle();
  assert.notEqual(get('badge').textContent, 'Connected', 'a queued Stop never reads as Connected');
  assert.equal(get('target').disabled, true);
  release('poll'); await Promise.all([poll, refreshed, stopped]); await settle();
  assert.ok(calls.some(call => call.action === 'stop' && call.session_id === identity), 'the queued Stop was sent');
  assert.equal(session, null);
  assert.equal(panel.dataset.session, 'idle');
  assert.equal(get('badge').textContent, 'Connect');

  // Another window's Stop ends the backend's session. This panel reads that
  // from state, without sending a command, and needs fresh consent to reconnect.
  await select('22'); await consent(); await get('start').click(); await settle();
  assert.equal(get('badge').textContent, 'Connected');
  session = null;
  const before = calls.length;
  assert.equal(typeof api.watchSession, 'function', 'a connected panel watches the backend session');
  await api.watchSession(true); await settle();
  assert.equal(calls.length, before, 'reading state sends no command');
  assert.equal(panel.dataset.session, 'idle');
  assert.notEqual(get('badge').textContent, 'Connected');
  assert.match(get('output').textContent, /ended outside this window/);
  assert.equal(get('live-consent').checked, false);
  assert.equal(get('start').disabled, true, 'reconnecting needs explicit consent again');

  // A disposable Disconnect leaves the declared disposable mode.
  live = false;
  get('mode').value = 'disposable'; await get('mode').emit('change');
  get('url').value = 'https://disposable.test/'; await get('start').click(); await settle();
  await select('22');
  await get('stop').click(); await settle();
  assert.equal(panel.dataset.documentSource, 'disposable');
  assert.equal(get('mode').value, 'disposable');

  // An Await abandoned by a selection change can be requested again.
  await get('start').click(); await settle(); await select('22');
  get('source').value = 'fixture.promise'; await get('source').emit('input'); await get('form').emit('submit'); await settle();
  const buttons = node => [node, ...node.children.flatMap(buttons)].filter(child => child.tagName === 'button');
  const awaitButton = () => buttons(get('output')).filter(button => button.textContent === 'Await').at(-1);
  const container = awaitButton().closest('.native-console-value');
  want('await'); awaitButton().click(); await settle();
  assert.equal(container.dataset.awaiting, 'true');
  await select('22'); release('await'); await settle();
  assert.equal(container.dataset.awaiting, 'false', 'an abandoned wait releases Await');
  await awaitButton().click(); await settle();
  assert.match(container.textContent, /earlier document selection/, 'Await answers instead of silently doing nothing');
  console.log('PASS native console never drops a queued Stop, watches for a session ended elsewhere, keeps a declared mode, and releases an abandoned Await');
  await checkNativeConsoleUnavailable(root);
  await checkNativeConsoleBusyPage(root);
  await checkNativeConsoleAwait(root);
  await checkNativeConsoleRefusals(root);
}

// A page whose script keeps its thread. A command waits for it, and so does
// what the panel reads for itself, which never stands in the way of the rest.
async function checkNativeConsoleBusyPage(root) {
  const calls = [], ran = [];
  let session = null, busy = false, waiting = null, settled = false;
  const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
  const listing = () => ({...state(), targets: [{id: '22', origin: 'https://alpha.test', label: 'Beta', url: 'https://alpha.test/b', main_frame: true}], truncated: false});
  const reply = value => ({ok: true, status: 200, json: async () => value});
  const never = {status: 'stopped', type: 'undefined', text: 'Stopped before it began; nothing ran', code: 'cancelled', details: {}};
  const free = () => { busy = false; waiting?.(true); };
  const fetch = async (path, options) => {
    if (path === '/api/native-console') return reply({...state(), message: 'Ready'});
    if (path.startsWith('/api/native-console/document-start')) return reply({contract_version: 4, available: true, state: state().state, session_id: session, document_start: {status: 'unavailable', permitted: false, scripts: [], message: 'Unavailable'}});
    const action = JSON.parse(options.body); calls.push(action.command?.source ?? action.command?.operation ?? action.action);
    if (action.action === 'start') { session = '90'; return reply(listing()); }
    if (action.action === 'interrupt') { const held = waiting; held?.(false); return reply({...state(), command: held ? 'stopping' : 'none'}); }
    if (waiting) return {ok: false, status: 409, json: async () => ({error: 'Another native console action is running'})};
    if (action.action === 'stop') { session = null; return reply(state()); }
    if (busy) {
      const began = await new Promise(resolve => { waiting = resolve; });
      waiting = null;
      if (!began) return reply({...state(), ...never});
    }
    if (action.command.operation === 'poll') return reply({...state(), request_id: '1', runtime: {status: 'ok', messages: [], dropped: 0}});
    if (action.command.operation === 'await') return reply({...state(), request_id: '3', runtime: settled ? {status: 'ok', value: {type: 'string', text: 'the awaited value'}} : {status: 'pending'}});
    if (action.command.source === 'later') return reply({...state(), request_id: '4', runtime: {status: 'ok', value: {type: 'promise', text: 'Promise', handle: '1'}}});
    ran.push(action.command.source);
    return reply({...state(), request_id: '2', runtime: {status: 'ok', value: {type: 'string', text: `ran ${action.command.source}`}}});
  };
  const {get, api, select, settle} = await mount(root, fetch);
  const pause = async milliseconds => { await new Promise(resolve => setTimeout(resolve, milliseconds)); await settle(); };
  const soon = (promise, what) => {
    let timer;
    return Promise.race([promise, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${what} waited for the page`)), 3000); })]).finally(() => clearTimeout(timer));
  };
  const type = async source => { get('source').value = source; await get('source').emit('input'); return {row: get('form').emit('submit')}; };
  const last = () => get('output').querySelectorAll('.native-console-command').at(-1).textContent;
  await api.initialize();
  get('url').value = 'https://alpha.test/'; await get('start').click(); await settle(); await select('22');

  // A page that is free: the panel's read answers, and nothing is stopped.
  const quick = api.poll(); await (await type('first')).row; await quick;
  assert.deepEqual(ran, ['first']);
  assert.equal(calls.includes('interrupt'), false, 'a read the page answers is left alone');

  // The panel's read waits, then a command does: the command is the one that
  // waits, it runs once, and its answer is its own.
  busy = true;
  const read = api.poll(); await settle();
  const second = await type('second'); await pause(400);
  assert.deepEqual(calls.slice(-2), ['interrupt', 'second'], 'the read gives way to the command');
  await read;
  assert.deepEqual(ran, ['first']);
  assert.equal(get('interrupt').hidden, false, 'Stop is offered while the command waits');
  free(); await second.row;
  assert.deepEqual(ran, ['first', 'second']);
  assert.match(get('output').textContent, /ran second/);

  // A promise that is awaited outlives the commands after it: its read gives
  // way like the others and is made again.
  await (await type('later')).row;
  const buttons = node => [node, ...node.children.flatMap(buttons)].filter(child => child.tagName === 'button');
  void buttons(get('output')).filter(button => button.textContent === 'Await').at(-1).click();
  busy = true; await pause(300);
  assert.ok(waiting, 'the wait for the promise is held up by the page');
  const beside = await type('beside'); await pause(400);
  assert.deepEqual(calls.slice(-2), ['interrupt', 'beside']);
  free(); await beside.row; settled = true; await pause(400);
  assert.doesNotMatch(get('output').textContent, /Stopped before it began/, 'a read that gave way is no answer');
  assert.match(get('output').textContent, /the awaited value/);
  ran.pop();

  // One Stop ends a command that waits, and the panel says so although the page
  // stays busy.
  busy = true;
  const third = await type('third'); await settle();
  await get('interrupt').click(); await pause(50);
  assert.match(last(), /#5 · Stopped/);
  await soon(third.row, 'the answer to a stopped command');
  assert.match(get('output').textContent, /Stopped before it began; nothing ran/);
  assert.equal(get('run').textContent, 'Run', 'the next command can be sent');

  // A read that waits longer than a second offers Stop too, and says for what.
  // A command typed behind it is never sent once Stop was asked for.
  assert.equal(calls.at(-1), 'poll', 'the read after the command waits for the page');
  await pause(1100);
  assert.match(get('composer-status').textContent, /The page is busy/);
  const fourth = await type('fourth'); await settle();
  await get('interrupt').click(); await soon(fourth.row, 'a command that was never sent');
  assert.match(last(), /#6 · Stopped/);
  assert.match(get('output').textContent, /Stopped before it was sent; nothing ran/);

  // Disconnect ends the session although the page stays busy.
  await pause(300);
  void api.poll(); void api.runtime({operation: 'complete', path: [], prefix: 'a'}, '22', true);
  await settle(); assert.ok(waiting, 'a read waits for the page, and one more behind it');
  void get('stop').click(); await pause(400);
  assert.equal(session, null, 'Disconnect does not wait for the page');
  assert.equal(get('badge').textContent, 'Connect');
  assert.deepEqual(ran, ['first', 'second'], 'nothing that was stopped ever ran');
  assert.equal(calls.includes('fourth'), false);
  console.log('PASS native console: a command waits for a busy page and runs once, one Stop or Disconnect ends the wait, and background reads give way');
}

// `await x` is a command that has not finished. Its row takes the result by
// itself, whenever that comes and wherever the row is by then, and nobody asks
// for it any more once the row, the document or the session has gone. A promise
// that a command returned stays one until Await is pressed.
async function checkNativeConsoleAwait(root) {
  const asked = [], held = {};
  let session = null, serial = 90, handles = 0, busy = false, waiting = null;
  const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true});
  const targets = ['22', '23'].map(id => ({id, origin: 'https://alpha.test', label: `Page ${id}`, url: `https://alpha.test/${id}`, main_frame: true}));
  const reply = value => ({ok: true, status: 200, json: async () => value});
  const text = value => ({type: 'string', text: value});
  // What each source awaits: the answer to the read that follows it, or null
  // for a promise that is pending until the test settles it.
  const sources = {
    'await now': {status: 'ok', value: text('at once')}, 'await no': {status: 'rejected', value: text('Error: no')},
    'await late': null, 'await lost': null, 'await busy': null, 'await scrolled': null, 'await gone': null, 'await left': null, 'await stopped': null,
    'await ended': null, 'const r = await late': null, 'fetch("/x")': null,
  };
  const fetch = async (path, options) => {
    if (path === '/api/native-console') return reply({...state(), message: 'Ready'});
    if (path.startsWith('/api/native-console/document-start')) return reply({contract_version: 4, available: true, state: state().state, session_id: session, document_start: {status: 'unavailable', permitted: false, scripts: [], message: 'Unavailable'}});
    const {action, command, session_id: named} = JSON.parse(options.body);
    if (action !== 'start' && named !== session) return {ok: false, status: 409, json: async () => ({error: 'Native console session ended; start another session'})};
    if (action === 'start') { session = String(++serial); return reply({...state(), targets, truncated: false}); }
    if (action === 'interrupt') { const read = waiting; read?.(false); return reply({...state(), command: read ? 'stopping' : 'none'}); }
    if (waiting) return {ok: false, status: 409, json: async () => ({error: 'Another native console action is running'})};
    if (action === 'stop') { session = null; return reply(state()); }
    if (command.operation === 'await') asked.push(held[command.handle].source);
    if (busy) {
      const began = await new Promise(resolve => { waiting = resolve; });
      waiting = null;
      if (!began) return reply({...state(), status: 'stopped', type: 'undefined', text: 'Stopped before it began; nothing ran', code: 'cancelled', details: {}});
    }
    const answer = runtime => reply({...state(), request_id: '1', runtime});
    if (command.operation === 'poll') return answer({status: 'ok', messages: [], dropped: 0});
    if (command.operation === 'await') return answer(held[command.handle].answer ?? {status: 'pending'});
    if (!(command.source in sources)) return answer({status: 'ok', value: text(`ran ${command.source}`)});
    const handle = String(++handles); held[handle] = {source: command.source, answer: sources[command.source]};
    return answer({status: 'ok', value: {type: 'promise', text: 'Promise {<pending>}', handle, ...(command.source.startsWith('const') ? {top_level_await: true} : {})}});
  };
  const {get, api, panel, select, settle} = await mount(root, fetch);
  const pause = async milliseconds => { await new Promise(resolve => setTimeout(resolve, milliseconds)); await settle(); };
  const run = async source => { get('source').value = source; await get('source').emit('input'); await get('form').emit('submit'); await settle(); };
  const answers = (source, answer) => { for (const promise of Object.values(held)) if (promise.source === source) promise.answer = answer; };
  const rows = () => get('output').querySelectorAll('.native-console-result');
  const command = () => rows().filter(row => row.className.includes('command')).at(-1);
  const result = () => rows().filter(row => !row.className.includes('command')).at(-1);
  const shown = () => result().querySelector('.native-console-value').textContent;
  const buttons = node => [node, ...node.children.flatMap(buttons)].filter(child => child.tagName === 'button');
  const press = (row, label) => buttons(row).find(button => button.textContent === label).click();
  await api.initialize();
  get('url').value = 'https://alpha.test/'; await get('start').click(); await settle(); await select('22');

  await run('await now');
  assert.equal(shown(), '"at once"', 'a value that is there takes the place of the promise');
  assert.match(command().textContent, /#1 · Complete/); assert.equal(result().dataset.type, 'string');

  await run('await late');
  assert.match(shown(), /^Promise/); assert.match(command().textContent, /#2 · Waiting/);
  await pause(300); assert.match(shown(), /^Promise/); assert.ok(asked.filter(source => source === 'await late').length >= 2);
  answers('await late', {status: 'ok', value: text('it came')}); await pause(300);
  assert.equal(shown(), '"it came"'); assert.match(command().textContent, /#2 · Complete/);
  const last = asked.length; await pause(300); assert.equal(asked.length, last, 'a settled promise is asked for no more');

  await run('await no');
  assert.equal(shown(), '"Error: no"'); assert.match(command().textContent, /#3 · rejected/);
  for (const row of [command(), result()]) assert.equal(row.dataset.level, 'error');
  assert.equal(result().dataset.status, 'rejected'); assert.match(result().getAttribute('aria-label'), /rejected/);
  assert.match(result().querySelector('.native-console-result-type').textContent, /^rejected · session/);

  // The browser says that a command still waits, whatever it begins with.
  await run('const r = await late'); assert.match(command().textContent, /#4 · Waiting/);
  answers('const r = await late', {status: 'ok', value: {type: 'undefined', text: 'undefined'}}); await pause(300);
  assert.equal(shown(), 'undefined');
  // A promise that a command returned waits for Await.
  await run('fetch("/x")'); await pause(300);
  assert.match(command().textContent, /#5 · Complete/); assert.equal(asked.includes('fetch("/x")'), false);
  answers('fetch("/x")', {status: 'ok', value: text('fetched')}); void press(result(), 'Await'); await settle();
  assert.match(shown(), /fetched/); assert.match(shown(), /^Promise {<fulfilled>}/);

  // A command that is typed while the page holds the read up goes first.
  await run('await busy'); const waits = result(); busy = true; await pause(300);
  assert.ok(waiting, 'the read waits for the page');
  get('source').value = 'beside'; await get('source').emit('input'); const beside = get('form').emit('submit'); await pause(400);
  busy = false; waiting(true); await beside; await settle();
  assert.equal(shown(), '"ran beside"');
  answers('await busy', {status: 'ok', value: text('after all')}); await pause(300);
  assert.equal(waits.querySelector('.native-console-value').textContent, '"after all"', 'a read that gave way is made again');

  // A row that is not drawn, scrolled away or in a closed panel, still waits.
  await run('await scrolled'); const away = result();
  for (let index = 0; index < 20; ++index) await run('more');
  assert.equal(away.isConnected, false, 'the row is not drawn'); panel.hidden = true;
  answers('await scrolled', {status: 'ok', value: text('out of sight')}); await pause(300); panel.hidden = false;
  assert.equal(away.querySelector('.native-console-value').textContent, '"out of sight"');

  // Stop ends the read that a busy page holds up, and Await waits on.
  await run('await stopped'); const ended = result(), line = command(); busy = true; await pause(1300);
  assert.equal(get('interrupt').hidden, false); await get('interrupt').click(); busy = false; await pause(300);
  assert.match(line.textContent, /Stopped waiting/); assert.match(ended.textContent, /^Promise.*Stopped waiting\. Await asks again\./);
  assert.doesNotMatch(ended.textContent, /nothing ran/, 'the command did run');
  answers('await stopped', {status: 'ok', value: text('asked again')}); void press(ended, 'Await'); await settle();
  assert.equal(ended.querySelector('.native-console-value').textContent, '"asked again"'); assert.match(line.textContent, /Complete/);

  // The row goes, the document, the session: nobody asks any more.
  const over = async (source, leave) => {
    await run(source); const row = command(); await pause(250); await leave(); await pause(250);
    const count = asked.length; await pause(500);
    assert.equal(asked.length, count, `${source}: nobody asks any more`); assert.ok(count);
    return row.textContent;
  };
  await over('await gone', () => get('clear').click());
  assert.match(await over('await left', () => select('23')), /Stopped waiting/);
  assert.match(await over('await ended', () => get('stop').click()), /Stopped waiting/);
  // The back end lost it: the panel learns of that from its next read.
  await get('start').click(); await settle(); await select('22');
  assert.match(await over('await lost', async () => { session = null; }), /Stopped waiting/);
  console.log('PASS native console: a typed await settles by itself, late, rejected, behind a command or out of sight, and ends with its row, document or session');
}

// A refusal is the back end's answer. While it still holds the session the
// panel stays connected and repeats the refusal's words; a session it no longer
// holds has ended; only a request without an answer is a lost connection.
async function checkNativeConsoleRefusals(root) {
  const another = 'Another native console action is running';
  const held = 'The page did not take this up, so nothing was done: try again once it goes on. The Console is still connected; send stop again then.';
  const actions = [];
  let session = null, refuse = null, reachable = true, serial = 60;
  const state = () => ({contract_version: 2, state: session ? 'ready' : 'idle', session_id: session, available: true, message: 'Ready'});
  const reply = value => ({ok: true, status: 200, json: async () => value});
  const fetch = async (path, options) => {
    if (!reachable) throw new TypeError('Load failed');
    if (path === '/api/native-console') return reply(state());
    if (path.startsWith('/api/native-console/document-start')) return reply({contract_version: 4, available: true, state: state().state, session_id: session, document_start: {status: 'unavailable', permitted: false, scripts: [], message: 'Unavailable'}});
    const action = JSON.parse(options.body); actions.push(action.action);
    const refusal = refuse?.(action);
    if (refusal) return {ok: false, status: refusal[0], json: async () => ({error: refusal[1]})};
    if (action.action === 'start') { session = String(++serial); return reply({...state(), targets: [{id: '22', origin: 'https://alpha.test', label: 'Beta', url: 'https://alpha.test/b', main_frame: true}], truncated: false}); }
    if (action.action === 'stop') { session = null; return reply(state()); }
    return reply({...state(), request_id: '1', runtime: action.command.operation === 'poll' ? {status: 'ok', messages: [], dropped: 0} : {status: 'ok', value: {type: 'number', text: '42'}}});
  };
  const {get, api, panel, select, settle} = await mount(root, fetch);
  const badge = () => get('badge').textContent, notice = () => get('notice').textContent;
  const run = async source => { get('source').value = source; await get('source').emit('input'); await get('form').emit('submit'); await settle(); };
  const answer = () => get('output').querySelectorAll('.native-console-result').at(-1);
  const connected = what => {
    assert.equal(badge(), 'Connected', what); assert.equal(panel.dataset.session, 'ready', what);
    assert.equal(get('target').value, '22', `${what}: the document stays selected`);
    assert.equal(get('source').disabled, false, what); assert.doesNotMatch(get('composer-status').textContent, /lost/, what);
  };
  await api.initialize();

  // Nothing is connected yet, so a refused start loses nothing.
  refuse = () => [400, 'Console URL must use HTTP or HTTPS without embedded credentials'];
  get('url').value = 'ftp://alpha.test/'; await get('start').click(); await settle();
  assert.equal(badge(), 'Connect'); assert.equal(notice(), 'Console URL must use HTTP or HTTPS without embedded credentials.');
  refuse = null;
  get('url').value = 'https://alpha.test/'; await get('start').click(); await settle(); await select('22'); await settle();
  connected('connected');

  // Another window or an agent runs a command.
  refuse = () => [409, another];
  await run('mine'); connected('a command refused beside another');
  assert.equal(answer().dataset.status, 'refused'); assert.equal(answer().querySelector('.native-console-value').textContent, `${another}.`);
  assert.doesNotMatch(get('output').textContent, /Outcome unavailable/);
  get('source').value = 'next draft'; await get('source').emit('input');
  const said = notice(); await api.poll(); await settle(); connected('a refused background read');
  assert.equal(notice(), said, 'the panel\'s own refused read says nothing');
  await get('refresh').click(); await settle(); connected('a refused refresh');
  assert.equal(notice(), `${another}.`); assert.equal(get('source').value, 'next draft');
  await get('clear').click(); await settle(); connected('a refused clear');
  assert.equal(notice(), `${another}.`);

  // A Disconnect that the page holds up keeps the connection, and says so.
  refuse = action => action.action === 'stop' ? [408, held] : null;
  await get('stop').click(); await settle(); connected('a refused Disconnect');
  assert.equal(notice(), held); assert.equal(get('stop').disabled, false);
  refuse = null;
  await run('after'); assert.equal(answer().querySelector('.native-console-value').textContent, '42');
  await get('stop').click(); await settle();
  assert.equal(session, null); assert.equal(badge(), 'Connect');

  // The session went with the refusal: it ended, and a new one can start.
  await get('start').click(); await settle(); await select('22'); await settle();
  refuse = () => { session = null; return [409, 'Native console session ended; start another session']; };
  await run('late'); refuse = null;
  assert.equal(badge(), 'Connect'); assert.match(notice(), /^Console session ended\. Native console session ended; start another session\.$/);
  assert.match(get('output').textContent, /This Console session ended\. Nothing was retried\./);
  assert.match(get('output').textContent, /Outcome unavailable/, 'whether the command ran is not known');
  assert.equal(get('start').disabled, false);

  // No answer at all is a lost connection, and no command is sent twice.
  await get('start').click(); await settle(); await select('22'); await settle();
  const before = actions.length; reachable = false;
  await run('unanswered'); assert.equal(badge(), 'Connection lost');
  assert.match(notice(), /Load failed\. Commands are never retried automatically\./); assert.equal(get('source').disabled, true);
  reachable = true; await settle(); assert.equal(actions.length, before);
  // Nor is one whose refusal cannot be placed, since the state is not readable.
  await get('stop').click(); await settle(); await get('start').click(); await settle(); await select('22'); await settle();
  refuse = () => { reachable = false; return [503, 'Native console did not answer']; };
  await run('unplaced'); assert.equal(badge(), 'Connection lost');
  console.log('PASS native console says Connection lost only when nothing answers: a refusal keeps the connection, the document and the draft, or says that the session ended');
}

// A Console that cannot run says once what is missing, where the page is empty.
async function checkNativeConsoleUnavailable(root) {
  const message = 'The Console needs Brave Browser Development, and this window has none.';
  let answer = {contract_version: 2, state: 'idle', session_id: null, available: false, message};
  const {get, api} = await mount(root, async path => path === '/api/native-console' ? {ok: true, status: 200, json: async () => answer} : {ok: false, status: 503, json: async () => ({})});
  await api.initialize();
  assert.equal(get('empty-title').textContent, 'Native Console unavailable');
  assert.equal(get('empty-text').textContent, message);
  assert.equal(get('notice').hidden, true, 'the notice does not repeat the reason');
  assert.equal(get('composer-status').textContent, 'Not available in this window');
  answer = {...answer, available: true, message: 'Native console uses a separate disposable browser profile'};
  await get('check').click();
  assert.equal(get('empty-title').textContent, 'Connect a disposable browser');
  console.log('PASS native console says once which part is missing');
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  await checkNativeConsoleLiveDocuments(new URL('..', import.meta.url).pathname);
}
