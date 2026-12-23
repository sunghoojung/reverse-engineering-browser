// Shared harness for tools/check-debugger-sidebar.mjs. It owns the command
// line (an optional copy of debugger_sidebar.js) and REB_DEBUGGER_CASE, reads
// the script, its parts and its stylesheet, and holds the stub event store,
// the linkedom document with its stub backend, the wait and event helpers,
// and check(), which runs one case and records its name.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';
import {dirname, join, resolve} from 'node:path';
import {createContext, runInContext} from 'node:vm';
import {setTimeout as sleep} from 'node:timers/promises';
import {countTextSource} from '../count-text-source.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
const scriptPath = process.argv[2] ? resolve(process.argv[2]) : join(root, 'apps/research-ui/debugger_sidebar.js');
// The sidebar's parts in the order index.html loads them after it, each read
// from beside the script and run as a script of its own, as the page runs them.
// A part missing beside a given copy is empty, since a copy from before the
// split holds the whole sidebar. The shipped sidebar must have every part.
const part = async name => {
  try {
    return await readFile(join(dirname(scriptPath), name), 'utf8');
  } catch (error) {
    if (!process.argv[2] || error.code !== 'ENOENT') throw error;
    return '';
  }
};
const html = await readFile(join(root, 'apps/research-ui/index.html'), 'utf8');
const parts = [...html.matchAll(/<script src="(debugger_sidebar_\w+\.js)"><\/script>/g)].map(match => match[1]);
assert(parts.length > 0, 'index.html loads the debugger sidebar parts');
const scripts = [{name: 'count_text.js', text: countTextSource}, {name: 'debugger_sidebar.js', text: await readFile(scriptPath, 'utf8')},
  ...await Promise.all(parts.map(async name => ({name, text: await part(name)})))];
const css = await readFile(join(dirname(scriptPath), 'debugger_sidebar.css'), 'utf8');
const {parseHTML} = createRequire(new URL('../ui-startup-deps/', import.meta.url))('linkedom');
// The poll interval in the script; waits below are measured against it.
const POLL = 2000;

// One observation record per 100 bytes of store, oldest first.
function record(index, extra = {}) {
  return {type: 'timer_observation', session_id: '1', process_id: 42, frame_id: '200', sequence_number: String(index + 1),
    parent_event_id: '0', request_id: '0', monotonic_time_ns: String(1e9 + index),
    stack: {state: 'no_script', total_depth: 0, recorded: 0, async_frames: 0, digest: null, innermost: null},
    detail: {phase: 'fired', kind: 'timeout', string_callback: false, timer_id: index, delay_ms: 0, callback: null}, ...extra};
}

function createStore(count = 0) {
  const store = {records: Array.from({length: count}, (_, index) => record(index)), end: null, scope: null, budget: false,
    frames: [{target_id: '22', label: 'top #22', origin: 'https://a.test', frame: 'top', out_of_process: false}],
    observed: [{session_id: '1', process_id: 42, frame_id: '200', last_sequence: '9', records: 9}], availability: 'unsupported', watch: {state: 'none', armed: null}};
  store.add = (count, extra) => { for (let at = 0; at < count; at += 1) store.records.push(record(store.records.length, extra)); };
  store.storeEnd = () => store.end ?? store.records.length * 100;
  // Paged like get_native_debugger: the newest `limit` matching records before `before`.
  store.answer = parameters => {
    const limit = Number(parameters.get('limit') ?? 128), end = parameters.has('before') ? Number(parameters.get('before')) : store.storeEnd();
    const type = parameters.get('type'), frame = parameters.get('frame_id');
    const matching = store.records.map((value, index) => ({value, offset: index * 100}))
      .filter(({value, offset}) => offset < end && (!type || value.type === type) && (!frame || value.frame_id === frame));
    const chosen = matching.slice(-limit), limited = matching.length > limit;
    const scanStart = limited ? chosen[0].offset : store.budget ? Math.max(0, end - 1000) : 0;
    return {contract_version: 1, availability: store.availability, reason: 'browser_debugger_unsupported', experiment_flag: '--reb-native-debugger',
      policy: 'proposed_pending_approval', detectable: true, lease_limit_ms: 60000, lease: null, paused: false, breakpoints: [],
      threads: {console: 'idle', frames: store.frames, workers: [], observed: store.observed,
        coverage: store.threadsCoverage ?? {scope: 'store', complete: true, scan_start: '0', scan_end: String(store.storeEnd()), store_end: String(store.storeEnd())}},
      watch: store.watch,
      observations: chosen.reverse().map(item => item.value), observations_malformed: 0,
      observations_query: {type, thread: frame ? {session_id: '1', process_id: 42, frame_id: frame} : null,
        scope: store.scope ?? (scanStart === 0 && end === store.storeEnd() ? 'store' : 'bounded_range'), direction: 'backward', limit,
        returned: chosen.length, store_end: String(store.storeEnd()), next_after: String(end), next_before: scanStart > 0 ? String(scanStart) : null,
        limited, budget_exhausted: store.budget},
      observation_budget_gaps: [], time_origins: store.origins ?? []};
  };
  return store;
}

// A fresh document with the sidebar's mount points and the app globals it
// uses. `hold` keeps matching requests until released or aborted, `failing`
// fails them, and `store.delay` slows each debugger read.
function mount({protocol = 'http:', store = createStore(), hold = null, failing = null, globals = {}} = {}) {
  const {window, document} = parseHTML(`<!doctype html><html><body>
    <section id="screen-sources"><button id="source-debugger-toggle" type="button">Debugger</button>
      <aside id="source-sidebar" hidden></aside><aside id="debugger-sidebar" hidden></aside><div id="source-tree"></div></section>
    <section id="screen-traffic" hidden></section></body></html>`);
  const requests = [], reveals = [], errors = [], timeouts = [];
  // Each deadline the script asks for; a request records the last one asked.
  const signals = {timeout: ms => { timeouts.push(ms); return AbortSignal.timeout(ms); }, any: list => AbortSignal.any(list)};
  window.Element.prototype.scrollIntoView = function scrollIntoView() { reveals.push(this.className); };
  // Each request is answered at once unless `hold` keeps it until released or aborted.
  async function fetch(input, init = {}) {
    const url = String(input), parameters = new URL(url, 'http://local').searchParams;
    const entry = {url, signal: init.signal ?? null, timeout: timeouts.at(-1) ?? null};
    requests.push(entry);
    // Held or not is decided as the request is made: a case may stop holding
    // as soon as it sees the request listed, before the answer's turn comes.
    const held = hold?.(url);
    // Answered on a later turn, as a network answers, so a read loop cannot starve timers.
    await new Promise(next => setImmediate(next));
    if (held) {
      await new Promise((release, reject) => {
        entry.release = release;
        init.signal?.addEventListener('abort', () => reject(init.signal.reason ?? new DOMException('aborted', 'AbortError')), {once: true});
      });
    }
    if (failing?.(url)) throw new TypeError('Load failed');
    if (store.delay && url.startsWith('/api/native-debugger')) await sleep(store.delay);
    const json = body => ({ok: true, status: 200, json: async () => structuredClone(body)});
    if (url.startsWith('/api/native-debugger')) return json(store.answer(parameters));
    if (url.startsWith('/api/request-stack')) return json({status: 'recorded', request: {sequence_number: parameters.get('observation_sequence')}, state: 'no_script', frames: [], observation: {site: null}});
    if (url.startsWith('/api/requests')) return json(context.__requests?.(parameters) ?? {format: 'reb-request-index-v2', requests: [], located: {}});
    return {ok: false, status: 404, json: async () => ({error: 'not served'})};
  }
  const location = {protocol};
  const context = {window, document, location, fetch, console: {...console, error: (...args) => errors.push(args.map(String).join(' '))}, setTimeout, clearTimeout, AbortController, AbortSignal: signals, DOMException,
    URL, URLSearchParams, TextEncoder, structuredClone, MutationObserver: window.MutationObserver, Event: window.Event,
    getComputedStyle: () => ({position: 'static'}), ...globals};
  createContext(context);
  for (const {name, text} of scripts) runInContext(text, context, {filename: name});
  const sidebar = document.querySelector('#debugger-sidebar'), toggle = document.querySelector('#source-debugger-toggle');
  const reads = () => requests.filter(entry => entry.url.startsWith('/api/native-debugger'));
  return {window, document, sidebar, toggle, requests, reads, reveals, errors, store, context, location,
    open: () => { if (sidebar.hidden) toggle.click(); }, close: () => { if (!sidebar.hidden) toggle.click(); },
    rows: selector => [...sidebar.querySelectorAll(`${selector} .debugger-list-row`)],
    text: selector => sidebar.querySelector(selector)?.textContent ?? ''};
}

async function until(predicate, message, timeout = 4 * POLL) {
  const deadline = Date.now() + timeout;
  while (!predicate()) {
    if (Date.now() > deadline) assert.fail(`timed out: ${message}`);
    await sleep(10);
  }
}
const settle = () => sleep(30);
// The poll waits four times as long as the last read took, rounded to whole
// seconds in the status title. A loaded runner can end a stub read well after
// its delay, so a check asks for at least an interval, never for one exactly.
const pollSeconds = ui => Number(/every (\d+) seconds/.exec(ui.sidebar.querySelector('.debugger-sidebar-status').title)?.[1] ?? 0);
// A held request can be released once the stub has reached its hold.
const release = async entry => { await until(() => entry?.release, 'a held request'); entry.release(); };
const event = (ui, type, init = {}) => Object.assign(new ui.window.Event(type, {bubbles: true, cancelable: true}), init);
const click = (ui, node, detail = 1) => node.dispatchEvent(event(ui, 'click', {detail}));
const key = (ui, node, name) => node.dispatchEvent(event(ui, 'keydown', {key: name}));
// The kind menu, chosen as a change of the select's value.
const chooseKind = (ui, kind) => {
  const select = ui.sidebar.querySelector('.debugger-kind-select');
  [...select.options].find(option => option.value === kind).selected = true;
  select.dispatchEvent(event(ui, 'change'));
};
const results = [];
const only = process.env.REB_DEBUGGER_CASE ?? null;
async function check(name, run) {
  if (only !== null && !name.includes(only)) return;
  await run();
  results.push(name);
}

export {root, css, POLL, record, createStore, mount, until, settle, pollSeconds, release, event, click, key, chooseKind, results, check};
