// The States workspace of the VM screen (apps/research-ui/vm_states*.js) in a DOM
// model over a small guest VM that this file runs and serves the way the backend
// does (docs/product/vm-states-v1.md): nothing runs before the click that says what
// it does, the job is followed and can be stopped, every state in which there is
// nothing to show says why, the values, the program and the steps agree with the
// machine, a value the researcher names goes with every read, long runs scroll in
// parts, and captured text reaches the page as text. Not rendered QA; the canvases
// have no pixels here.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {createContext, runInContext} from 'node:vm';

const require = createRequire(import.meta.url);
const {parseHTML} = require('./ui-startup-deps/node_modules/linkedom');
const FILES = ['count_text.js', 'vm_states_model.js', 'vm_states_draw.js', 'vm_states_values.js', 'vm_states_program.js', 'vm_states_time.js', 'vm_states_steps.js', 'vm_states.js'];
const sources = await Promise.all(FILES.map(name => readFile(new URL(`../apps/research-ui/${name}`, import.meta.url), 'utf8')));

// --- the guest: x = 0; do x = x + 3 while x < limit; note = markup
const MARKUP = '"<img src=x onerror=alert(1)>"';
const CODE = {0: ['set', 'x = 0'], 2: ['add', 'x = x + 3'], 4: ['less', 'c = x < 30'], 6: ['jump', 'go to 2 if c'], 8: ['note', `note gets ${MARKUP}`], 10: ['end', null]};
const PLACES = Object.keys(CODE).map(Number);
const NAMES = {'1': 'pc', '2': 'regs', '2[0]': 'x', '2[1]': 'c', '2[2]': 'note'};
const run = (() => {
  const steps = [], held = {'2[0]': '7', '2[1]': 'false', '2[2]': 'nothing'};
  let at = 0;
  for (;;) {
    const row = {step: steps.length, code: 0, at, op: CODE[at][0], does: CODE[at][1], understood: at !== 8, checks: at === 8 ? 0 : 1200, wrote: [], wrote_more: 0, interpreter_changes: 1, reads: [], went_to: null, jumped: null, depth: 0, stream_word: steps.length, stream_bits: 0};
    const before = {...held, '1': String(at)}, x = Number(held['2[0]']);
    const write = (cell, value) => { if (held[cell] !== value) row.wrote.push({cell, name: NAMES[cell], value}); held[cell] = value; };
    const read = cell => row.reads.push({cell, name: NAMES[cell], value: held[cell]});
    if (at === 0) write('2[0]', '0');
    if (at === 2) { read('2[0]'); write('2[0]', String(x + 3)); }
    if (at === 4) { read('2[0]'); write('2[1]', String(x < 30)); }
    if (at === 6) { read('2[1]'); row.jumped = held['2[1]'] === 'true'; row.went_to = row.jumped ? 2 : null; }
    if (at === 8) write('2[2]', MARKUP);
    steps.push({...row, before});
    if (at === 10) return steps;
    at = row.went_to ?? at + 2;
  }
})();
const LAST = run.length - 1, rowOf = ({before, ...row}) => row;
const setBy = (cell, step) => { for (let at = step - 1; at >= 0; at--) if (cell === '1' ? run[at].before['1'] !== run[at + 1].before['1'] : run[at].wrote.some(one => one.cell === cell)) return at; return null; };
const nextChange = (cell, step) => { for (let at = step; at < LAST; at++) if (cell === '1' ? run[at].before['1'] !== run[at + 1].before['1'] : run[at].wrote.some(one => one.cell === cell)) return at; return null; };
const cellAt = (cell, step, against) => ({id: cell, name: NAMES[cell], value: run[step].before[cell], changed: (setBy(cell, step) ?? -1) >= Math.min(step, against), was: run[against].before[cell] === run[step].before[cell] ? null : run[against].before[cell], set_by: setBy(cell, step), next_change: nextChange(cell, step)});
const REPLAY = {number: 2, recorded_stream: 1, derived: true, verdict: 'matched', agreed_to_word: 500};
const DISPATCHER = {form: 'branch', executions: run.length, handlers: 6, kind: 'js', function: null, id: 6, module_sha256: null, offset: 41, source_position: 1200, source_range: null};
const SITE = {site: 0, language: 'javascript', found: true, offset: 41, steps: run.length, followed: run.length, left_out: 0, most_steps: null, problem: null, dispatcher: DISPATCHER, verdict: 'vm', sure: 'strong', note: '', sha256: 'ab'};

const server = {recording: 'ready', tools: {ready: true, missing: null, browser_global: true, worker_global: false, other_build: null}, job: null, replays: [], replay: REPLAY, asked: [], posted: [], fails: null, machine: {}};
const job = more => ({id: 1, stream: 1, running: true, doing: 'Looking at the recording', done: null, states_bytes: 0, seconds: .2, outcome: null, error: null, replay: null, site: null, looked_at: [], not_looked_at: 0, threads: [], ...more});
const pages = {
  '': () => ({schema: 'vm-states-v1', tools: server.tools, recording: server.recording, job: server.job, replays: server.replays}),
  '/machine': q => ({language: 'javascript', steps: run.length, dispatcher: {sha256: 'ab', paused_at: 7}, whole: true, left_out: 0, verdict: 'vm', sure: 'strong', note: null, looked_at: {from: 0, steps: run.length}, sealed: false,
    position: q.get('position') ?? '1', operation_offset: Number(q.get('operation_offset') ?? 0), other_offset: null, passed_over: null, codes: [],
    roles: [{id: '1', name: 'pc', role: q.get('position') === '3' ? 'counter' : 'position', sure: 'likely', why: 'It walks.', holds: 'value'}, {id: '0', name: 'code', role: 'program', sure: 'strong', why: 'It is walked through.', holds: 'list', length: 11},
      {id: '2', name: 'regs', role: 'registers', sure: 'strong', why: 'The instruction names the slot.', holds: 'list', length: 3}, {id: '3', name: 'tick', role: q.get('position') === '3' ? 'position' : 'counter', sure: 'unsure', why: 'It counts.', holds: 'value'}],
    constants: [{id: '4', name: 'table', length: 9}],
    operations: {total: 6, known: 5, places: 6, steps_unread: 0, rows: PLACES.map(at => ({op: CODE[at][0], does: CODE[at][1], runs: run.filter(row => row.at === at).length, places: 1, first_step: run.find(row => row.at === at).step}))}, ...server.machine}),
  '/program': () => ({code: 0, codes: 1, total: PLACES.length, next_at: null, rows: PLACES.map((at, nth) => ({at, op: CODE[at][0], does: CODE[at][1], runs: run.filter(row => row.at === at).length, first_step: run.find(row => row.at === at).step, next: at === 6 ? [2, 8] : PLACES[nth + 1] === undefined ? [] : [PLACES[nth + 1]], more_next: false}))}),
  '/steps': q => {
    const from = Number(q.get('step') ?? 0), limit = Number(q.get('limit') ?? 100), writes = q.get('writes'), at = q.get('at');
    const fits = run.filter(row => row.step >= from && (!writes || row.wrote.some(({cell}) => cell === writes || cell.startsWith(`${writes}[`))) && (at === null || row.at === Number(at)));
    return {total_steps: run.length, rows: fits.slice(0, limit).map(rowOf), next_step: fits.length > limit ? fits[limit].step : null};
  },
  '/at': q => {
    const step = Number(q.get('step')), against = q.has('compare_with') ? Number(q.get('compare_with')) : Math.max(0, step - 1);
    const here = run.slice(0, step).reverse().find(row => row.at === run[step].at)?.step ?? null;
    return {step, steps: run.length, compared_with: against, instruction: rowOf(run[step]), before: step ? rowOf(run[step - 1]) : null, last_here: here, call: null,
      rows: [{...cellAt('1', step, against), role: 'position'}, {id: '2', name: 'regs', role: 'registers', length: 3, items_left: 0, top: null, items: ['2[0]', '2[1]', '2[2]'].map(cell => cellAt(cell, step, against))}, {id: '0', name: 'program', role: 'program', from: 16, bytes: '4142ff'}]};
  },
  '/value': q => { const cell = q.get('cell'), step = Number(q.get('step')); return cell === '2' ? {cell, step, kind: 'list', name: 'regs', total: 3, from: 0, next: null, items: ['2[0]', '2[1]', '2[2]'].map((one, at) => ({at, cell: one, name: NAMES[one], value: run[step].before[one]}))} : {cell, step, kind: 'value', name: NAMES[cell], value: run[step].before[cell]}; },
  '/trace': q => {
    const cell = q.get('cell'), step = Number(q.get('step')), set = setBy(cell, step), of = {cell, step, name: NAMES[cell], value: run[step].before[cell]};
    if (q.get('direction') === 'forward') return {of, direction: 'forward', rows: run.filter(row => row.step >= step && row.reads.some(one => one.cell === cell)).slice(0, 2).map(rowOf), written_over_by: nextChange(cell, step), next_step: null, steps_unread: 0, first_unread: null};
    return {of, direction: 'back', unfinished: 0, rows: [set === null ? {node: 0, depth: 0, step: null, at: null, cell, name: NAMES[cell], value: of.value, does: null, from: [], end: 'start'} : {node: 0, depth: 0, step: set, at: run[set].at, cell, name: NAMES[cell], value: of.value, does: run[set].does, from: [], end: 'constant'}]};
  },
  '/pictures': q => ({from: 0, to: LAST, columns: run.length, rows: q.get('cells').split(',').map(id => ({id, kind: 'line', low: run.map(row => row.at), high: run.map(row => row.at)}))}),
};
async function fetchStub(url, options = {}) {
  const at = new URL(url, 'http://127.0.0.1'), path = at.pathname.replace('/api/recording/states', '');
  await new Promise(resolve => setImmediate(resolve));
  if (options.signal?.aborted) throw Object.assign(new Error('aborted'), {name: 'AbortError'});
  const answer = (body, status = 200) => ({ok: status === 200, status, json: async () => structuredClone(body)});
  if (options.method === 'POST') {
    assert.equal(path, '/actions');
    const body = JSON.parse(options.body); server.posted.push(body);
    if (server.fails) return answer({error: server.fails}, 409);
    if (body.action === 'start') { server.job = job(); return answer({ok: true, job: server.job}); }
    server.job = job({running: false, outcome: 'stopped'}); return answer({ok: true, stopping: true, job: server.job});
  }
  server.asked.push({path, query: Object.fromEntries(at.searchParams)});
  if (server.fails) return answer({error: server.fails}, 500);
  const body = pages[path](at.searchParams);
  return answer(path ? {schema: 'vm-states-v1', replay: server.replay, site: 0, ...body} : body);
}

/** A page with the workspace mounted, over what `server` serves now. */
function screen(changes = {}) {
  Object.assign(server, {recording: 'ready', tools: {ready: true, missing: null, browser_global: true, worker_global: true, other_build: null}, job: null, replays: [], replay: REPLAY, asked: [], posted: [], fails: null, machine: {}}, changes);
  const {window, document} = parseHTML('<!doctype html><section id="vm-states-workspace"></section>');
  const layout = window.HTMLElement.prototype, scrolled = new WeakMap();
  Object.defineProperty(layout, 'clientHeight', {configurable: true, get() { return 440; }});
  Object.defineProperty(layout, 'clientWidth', {configurable: true, get() { return 800; }});
  Object.defineProperty(layout, 'scrollTop', {configurable: true, get() { return scrolled.get(this) ?? 0; }, set(value) { scrolled.set(this, Number(value)); }});
  layout.focus = function () {}; layout.scrollIntoView = () => {};
  window.HTMLCanvasElement.prototype.getContext = () => null;
  Object.defineProperty(window.HTMLSelectElement.prototype, 'value', {configurable: true, get() { return this.dataset.value ?? this.querySelector('option')?.getAttribute('value') ?? ''; }, set(value) { this.dataset.value = value; }});
  const copied = [];
  const context = createContext({window, document, console, URLSearchParams, AbortController, AbortSignal, setTimeout: (work, wait) => setTimeout(work, Math.min(wait, 2)), clearTimeout, fetch: fetchStub,
    requestAnimationFrame: work => setImmediate(work), getComputedStyle: () => ({getPropertyValue: () => ''}), navigator: {clipboard: {writeText: async text => { copied.push(text); }}}});
  sources.forEach((source, at) => runInContext(source, context, {filename: FILES[at]}));
  const root = document.querySelector('#vm-states-workspace');
  const view = runInContext('RebVmStates', context).mount(root);
  const all = selector => [...root.querySelectorAll(selector)].filter(node => { for (let up = node; up && up !== root; up = up.parentElement) if (up.hidden) return false; return true; });
  const words = selector => all(selector).map(node => node.textContent);
  const click = (name, selector = 'button') => { const node = all(selector).find(one => one.textContent === name || one.getAttribute('aria-label') === name); assert.ok(node, `no ${name} among ${words(selector).join(' / ')}`); assert.ok(!node.disabled, `${name} is disabled`); node.dispatchEvent(new window.Event('click', {bubbles: true})); };
  const key = (selector, name, more = {}) => { const event = new window.Event('keydown', {bubbles: true, cancelable: true}); Object.assign(event, {key: name, shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, ...more}); all(selector)[0].dispatchEvent(event); };
  return {window, document, root, view, all, words, click, key, copied, part: name => runInContext(name, context)};
}
async function until(what, test) { for (let turn = 0; turn < 400; turn++) { if (test()) return; await new Promise(resolve => setTimeout(resolve, 1)); } assert.fail(`never came: ${what}`); }
const settle = async () => { for (let turn = 0; turn < 40; turn++) await new Promise(resolve => setImmediate(resolve)); };
const button = (page, name) => page.all('button').find(one => one.textContent === name);

// 1. Nothing is read before the workspace is looked at, and nothing runs before the click.
{
  const page = screen();
  await settle(); assert.equal(server.asked.length, 0, 'a hidden workspace reads nothing');
  page.view.setVisible(true);
  await until('the button', () => button(page, 'Find the VMs')?.disabled === false);
  assert.match(page.words('.vs-blank p').join(' '), /runs the recorded code of the page again.*Only for a page you own or may test/);
  assert.deepEqual(server.posted, [], 'looking starts nothing');
  page.click('Find the VMs');
  await until('the job', () => page.words('.vs-blank h2')[0] === 'Looking at the recording');
  assert.deepEqual(server.posted, [{action: 'start', confirm_offline_execution: true}]);
  assert.equal(button(page, 'Find the VMs'), undefined, 'one job at a time');
  server.job = job({doing: 'Keeping every step', done: .5, states_bytes: 3 << 20, seconds: 4.2});
  await until('its progress', () => page.words('.vs-blank h2')[0] === 'Keeping every step');
  assert.equal(page.all('progress')[0].value, .5);
  assert.equal(page.words('.vs-blank .vs-quiet')[0], '4.2 s · 3.0 MB of states');
  server.replays = [{replay: REPLAY, states_bytes: 9, sites: [SITE]}]; server.job = job({running: false, outcome: 'followed', replay: 2, site: 0});
  await until('the VM', () => page.words('.vs-item-name').length === 4);
  assert.equal(page.words('.vs-facts')[0], `${run.length} steps, 5 of 6 instructions worked out`);
  assert.equal(page.words('.vs-trust')[0], 'Matches the recording');
  assert.equal(page.words('.vs-picker option')[0], 'JavaScript · character 1,200');
}
// 2. A job can be stopped, and says so.
{
  const page = screen({job: job()});
  page.view.setVisible(true);
  await until('Stop', () => button(page, 'Stop')); page.click('Stop');
  await until('the end', () => page.words('.vs-problem')[0] === 'It was stopped.');
  assert.deepEqual(server.posted, [{action: 'stop'}]);
  assert.ok(button(page, 'Find the VMs'));
}
// 3. Whatever keeps the states away is named.
for (const [changes, title, more] of [
  [{recording: 'none'}, 'This session has no recording', /Light recording/],
  [{recording: 'unfinished'}, 'End the session first', /still being recorded/],
  [{tools: {ready: false, missing: 'The replay program is not installed: there is no /x'}}, 'See what the VMs of this page held at every step', /not installed: there is no \/x/],
  [{job: job({running: false, outcome: 'failed', error: 'The disk is full'})}, 'See what the VMs of this page held at every step', /The disk is full/],
  [{job: job({running: false, outcome: 'no_dispatcher'})}, 'No guest VM was found', /chooses between many handlers/],
  [{fails: 'The store is gone'}, 'The states could not be read', /^$/],
]) {
  const page = screen(changes);
  page.view.setVisible(true);
  await until(title, () => page.words('.vs-blank h2')[0] === title);
  await settle();
  assert.match(page.words('.vs-blank p').slice(more.source === '^$' ? 1e9 : 0).join(' '), more, title);
  if (changes.tools) assert.ok(button(page, 'Find the VMs').disabled);
  if (changes.fails) assert.equal(page.words('.vs-notice')[0], 'The store is gone');
}
// 4. A page without a VM lists what was looked at, and any of it can be followed.
{
  const other = {...DISPATCHER, kind: 'wasm', function: 12, offset: 99};
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [{...SITE, verdict: 'none', sure: null, note: 'A tokenizer'}]}],
    job: job({running: false, outcome: 'no_machine', replay: 2, not_looked_at: 3, looked_at: [{site: 0, dispatcher: DISPATCHER, verdict: 'none', sure: null, steps: 9, note: 'A tokenizer'}, {site: null, dispatcher: other, verdict: 'none', sure: null, steps: 4, note: 'No number walks'}]})});
  page.view.setVisible(true);
  await until('the list', () => page.words('.vs-looked li').length === 3);
  assert.match(page.words('.vs-looked li')[0], /character 1,200.*A tokenizer/);
  assert.match(page.words('.vs-looked li')[2], /3 less likely places were not looked at/);
  page.click('Follow it anyway');
  await until('its job', () => server.posted.length === 1);
  assert.deepEqual(server.posted[0], {action: 'start', confirm_offline_execution: true, stream: 1, dispatcher: {kind: 'wasm', id: 6, offset: 99, function: 12}});
}
const ready = () => ({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE]}]});
// 5. The values: what each is for, a step that changes it, and another choice of the position.
{
  const page = screen(ready());
  page.view.setVisible(true);
  await until('a step', () => page.words('.vs-example .vs-line').length === 3);
  assert.deepEqual(page.words('.vs-group'), ['Where it is', 'What the program works with', 'The interpreter’s own']);
  assert.deepEqual(page.words('.vs-item-role'), ['Position', 'Program', 'Registers', 'Counter']);
  assert.equal(page.all('.vs-item[aria-selected="true"]')[0].dataset.id, '2', 'the registers come first');
  assert.match(page.words('.vs-example')[0], /add.*x = x \+ 3.*x\d+→\d+/s);
  page.click('Show 1 value that never changed'); assert.equal(page.words('.vs-item-name').at(-1), 'table');
  page.key('.vs-list', 'End'); page.key('.vs-list', 'ArrowUp');
  await until('the counter', () => page.words('.vs-detail h2')[0] === 'tick');
  page.click('This is the position');
  await until('the new reading', () => /You said that tick is the position/.test(page.words('.vs-strip')[0] ?? ''));
  await settle();
  const asked = server.asked.length;
  page.click('Steps'); await until('the steps', () => page.words('.vs-step .vs-does').length > 5); await settle();
  const after = server.asked.slice(asked);
  assert.ok(after.length > 1 && after.every(one => one.query.position === '3'), 'the choice goes with every read');
  page.click('Values'); page.click('Undo');
  await until('the first reading', () => page.all('.vs-strip').length === 0);
}
// 6. The program: its places, every run of one, and the way into the steps.
{
  const page = screen(ready());
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); page.click('Program');
  await until('the program', () => page.words('.vs-instruction .vs-does').length === 6);
  assert.deepEqual(page.words('.vs-instruction .vs-place'), PLACES.map(String));
  assert.equal(page.words('.vs-instruction .vs-goes')[3], '2or on');
  page.all('.vs-instruction')[1].dispatchEvent(new page.window.Event('click', {bubbles: true}));
  const times = run.filter(row => row.at === 2);
  await until('its runs', () => page.words('.vs-ran').length === times.length);
  assert.equal(page.words('.vs-ran .vs-does')[1], 'x = 6'); assert.equal(page.words('.vs-ran-read')[1], 'from 3');
  // What the interpreter keeps for itself did change there.
  page.all('.vs-instruction')[2].dispatchEvent(new page.window.Event('click', {bubbles: true}));
  await until('runs of another place', () => page.words('.vs-ran .vs-does')[1] === 'changed nothing that is known');
  page.all('.vs-instruction')[1].dispatchEvent(new page.window.Event('click', {bubbles: true}));
  await until('the first runs again', () => page.words('.vs-ran .vs-does')[1] === 'x = 6');
  page.all('.vs-ran')[1].dispatchEvent(new page.window.Event('click', {bubbles: true}));
  await until('the step', () => page.all('.vs-step-input')[0]?.value === String(times[1].step));
  assert.equal(button(page, 'Steps').getAttribute('aria-pressed'), 'true');
  const jumps = page.part('RebVmStatesProgram').jumpsOf([{at: 0, next: [2]}, {at: 2, next: [4]}, {at: 4, next: [2, 6]}, {at: 6, next: [0]}]);
  assert.deepEqual([...jumps].map(({from, to, lane}) => [from, to, lane].join()), ['2,1,0', '3,0,1'], 'nested jumps have lanes of their own');
}
// 7. The steps: every way to move shows the state the machine had.
{
  const page = screen(ready());
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); page.click('Steps');
  const shows = async step => {
    await until(`step ${step}`, () => page.all('.vs-step-input')[0]?.value === String(step) && page.words('.vs-pane-value .vs-quiet')[0] === `at step ${step}`);
    await settle();
    for (const cell of ['2[0]', '2[1]', '2[2]', '1']) assert.equal(page.all(`.vs-cell[data-id="${cell}"] .vs-cell-value`)[0].textContent, run[step].before[cell], `${cell} at ${step}`);
    assert.equal(page.all('.vs-step[aria-selected="true"]')[0].id, `vs-step-${step}`);
  };
  await shows(0);
  assert.equal(page.words('.vs-pane-value h3')[0], 'x', 'the first value that the program sets is chosen');
  page.key('.vs-pane-steps .vs-pane-body', 'ArrowRight'); await shows(1);
  assert.deepEqual(page.all('.vs-cell[data-changed="true"]').map(row => row.dataset.id), ['2[0]', '1']);
  assert.equal(page.all('.vs-cell[data-id="2[0]"] .vs-cell-was')[0].textContent, '7');
  page.key('.vs-steps', 'ArrowRight', {shiftKey: true}); await shows(2);
  page.key('.vs-steps', 'ArrowRight', {shiftKey: true}); await shows(5);
  page.key('.vs-steps', 'ArrowLeft', {shiftKey: true}); await shows(2);
  page.key('.vs-steps', 'ArrowLeft', {shiftKey: true}); await shows(1);
  page.click('The next step at this place of the program'); await shows(4);
  page.click('The last step at this place of the program'); await shows(1);
  page.key('.vs-pane-steps .vs-pane-body', 'End'); await shows(LAST);
  assert.equal(page.all('.vs-cell[data-id="2[2]"] .vs-cell-value')[0].textContent, MARKUP);
  assert.equal(page.root.querySelectorAll('img').length, 0, 'captured text stays text');
  page.click('Pin'); page.key('.vs-steps', 'ArrowLeft'); await shows(LAST - 1);
  assert.match(page.words('.vs-pane-state .vs-pane-head')[0], new RegExp(`new since step ${LAST} is marked`));
  page.click('Last time here'); await shows(LAST - 1);
  assert.match(page.words('.vs-pane-state .vs-pane-head')[0], /it was not here before; new since step/);
  page.click('Step before'); page.click('Where it goes');
  await until('the readers', () => page.all('.vs-way .vs-pane-note').length || page.all('.vs-way-row').length);
  page.click('Copy state'); await until('the copy', () => page.copied.length === 1);
  const copy = JSON.parse(page.copied[0]);
  assert.equal(copy.step, LAST - 1); assert.equal(copy.values.regs.items.x, run[LAST - 1].before['2[0]']); assert.equal(copy.values.program.bytes, '4142ff');
  assert.equal(page.words('.vs-hex div')[0], '1641 42 ffAB·');
  page.all('.vs-step-input')[0].value = '7'; page.key('.vs-step-input', 'Enter'); await shows(7);
  assert.deepEqual(page.words('.vs-lane-name'), ['c', 'note', 'x'], 'a lane for each value that changes nearby');
  // A newer step wins over the answers of older ones.
  for (let press = 0; press < 5; press++) page.key('.vs-steps', 'ArrowRight');
  await shows(12);
}
// A place in a memory: its own number and way first, under the name it has at the step.
{
  const page = screen(ready()), whole = pages['/value'];
  pages['/value'] = q => q.get('cell') === '2[0]' ? {cell: '2[0]', step: Number(q.get('step')), kind: 'bytes', name: Number(q.get('step')) > 3 ? 'regs[-7]' : 'x', value: run[Number(q.get('step'))].before['2[0]'], bytes: '0300', from: 64, total: 65536, next: 66} : whole(q);
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); page.click('Steps');
  await until('the first name', () => page.words('.vs-pane-value h3')[0] === 'x' && page.words('.vs-whole-value')[0] === '7');
  page.all('.vs-step-input')[0].value = '6'; page.key('.vs-step-input', 'Enter');
  await until('the name there', () => page.words('.vs-pane-value h3')[0] === 'regs[-7]');
  assert.equal(page.words('.vs-whole-value')[0], run[6].before['2[0]']);
  assert.match(page.words('.vs-whole')[0], /7 places before regs\[0\] of this step/);
  assert.ok(page.all('.vs-way').length === 1 && page.words('.vs-pane-value .vs-hex').length === 1);
  pages['/value'] = whole;
}
// Below the heading of its list a slot is named by its place alone, and in full to whoever
// hears it. Bits are shown only of a number that has all of its digits.
{
  const at = pages['/at'], value = pages['/value'], names = {'2[0]': 'regs[161]', '2[1]': 'regs[7]'};
  pages['/at'] = q => { const state = at(q); for (const item of state.rows[1].items) item.name = names[item.id] ?? item.name; return state; };
  pages['/value'] = q => ({...value(q), ...({'2[0]': {name: 'regs[161]', value: '944943022015063800000'}, '2[1]': {name: 'regs[7]', value: '4096'}}[q.get('cell')] ?? {})});
  const page = screen(ready()); page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); page.click('Steps');
  await until('the slots', () => page.all('.vs-cell[data-id="2[0]"]').length && page.words('.vs-whole-value')[0] === '944943022015063800000');
  const slots = page.all('.vs-cell-name').map(node => [node.textContent, node.title, node.getAttribute('aria-label')]);
  assert.deepEqual(slots.slice(0, 3), [['[161]', 'regs[161]', 'regs[161]'], ['[7]', 'regs[7]', 'regs[7]'], ['note', 'note', null]]);
  assert.doesNotMatch(page.words('.vs-whole')[0], /0x/);
  page.key('.vs-pane-state .vs-cell', 'ArrowDown'); await until('the next slot', () => page.words('.vs-pane-value h3')[0] === 'regs[7]');
  assert.match(page.words('.vs-whole')[0], /0x1000$/);
  Object.assign(pages, {'/at': at, '/value': value});
}
// 8. A replay that left the recording says so before anything else.
{
  const page = screen({...ready(), replay: {...REPLAY, verdict: 'left', agreed_to_word: 1234}});
  page.view.setVisible(true);
  await until('the warning', () => /left the recording.*word 1,234/.test(page.words('.vs-verdict')[0] ?? ''));
  assert.equal(page.all('.vs-trust').length, 0);
}
// 9. A place that is no VM, and a run with something missing.
{
  const page = screen({...ready(), machine: {verdict: 'none', sure: null, note: 'No number walks.', roles: [], constants: [], position: null, left_out: 2, whole: false}});
  page.view.setVisible(true);
  await until('what it is', () => /does not look like a VM\. No number walks/.test(page.words('.vs-strip')[0] ?? ''));
  assert.match(page.words('.vs-strip')[0], /stopped before its end.*2 times something was too much to keep/s);
  assert.equal(page.all('.vs-list')[0].getAttribute('tabindex'), null, 'an empty list takes no focus');
  page.click('Look at the steps'); await until('the steps', () => page.words('.vs-step .vs-does').length > 5);
}
const click = (page, node) => node.dispatchEvent(new page.window.Event('click', {bubbles: true}));
const turn = (page, node, value) => { node.value = value; node.dispatchEvent(new page.window.Event('change', {bubbles: true})); };
const NEW = {...REPLAY, number: 3}, OTHER = {...SITE, site: 1, dispatcher: {...DISPATCHER, source_position: 9000}};
// 10. A second search that ends well shows what it found, also after another was picked by hand.
{
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE, OTHER]}]});
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); await settle();
  const shown = () => page.all('.vs-picker')[0]?.value;
  turn(page, page.all('.vs-picker')[0], '2:1'); await until('the other', () => shown() === '2:1' && page.words('.vs-item-name').length); await settle();
  page.click('Find again'); page.click('Find the VMs'); await until('the job', () => button(page, 'Stop'));
  server.replays.push({replay: NEW, states_bytes: 9, sites: [SITE]}); server.job = job({running: false, outcome: 'followed', replay: 3, site: 0});
  await until('the new VM', () => shown() === '3:0'); await settle();
  assert.equal(page.all('.vs-ended').length, 0, 'what went well needs no words');
}
// 11. One that does not says so above the VM from before, which stays.
const DAMAGED = 'Thread 5 could not be searched, so a VM can still be in it: It is damaged';
for (const [end, said] of [
  [{outcome: 'failed', error: 'The disk is full'}, /^The new search failed\. The disk is full\. What is shown is from before\./],
  [{outcome: 'failed', error: 'The disk is full', threads: [1, 5].map(stream => ({stream, outcome: 'failed', error: 'The disk is full'}))}, /^The new search failed\. The disk is full\. What is shown is from before\.$/],
  [{outcome: 'failed', error: 'The disk is full', threads: [{stream: 1, outcome: 'failed', error: 'It is damaged'}, {stream: 5, outcome: 'failed', error: 'The disk is full'}]}, /^The new search failed\. The disk is full\. What is shown is from before\. Thread 1 could not be searched, so a VM can still be in it: It is damaged\.$/],
  [{outcome: 'stopped'}, /^The new search was stopped\. What is shown is from before\./],
  [{outcome: 'no_dispatcher'}, /found no code that chooses.*from before/],
  [{outcome: 'not_reached', error: 'No state could be kept at this place: the script never ran'}, /^The place that was chosen could not be followed\..*the script never ran\. What is shown is from before/],
  [{outcome: 'no_machine'}, /^The new search found no VM\. What is shown is from before\.$/],
  [{outcome: 'failed', error: DAMAGED, replay: 3, looked_at: [{site: 0, dispatcher: DISPATCHER, note: 'A tokenizer'}], threads: [{stream: 1, outcome: 'no_machine', error: null}, {stream: 5, outcome: 'failed', error: 'It is damaged'}]}, /^The new search failed\. Thread 5 could not be searched, so a VM can still be in it: It is damaged\. What is shown is from before\.$/],
]) {
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE, OTHER]}]});
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); await settle();
  turn(page, page.all('.vs-picker')[0], '2:1'); await until('the other', () => page.all('.vs-picker')[0]?.value === '2:1'); await settle();
  page.click('Find again'); page.click('Find the VMs'); await until('the job', () => button(page, 'Stop'));
  server.job = job({id: 7, running: false, ...end});
  await until(`how it ended: ${end.outcome}`, () => said.test(page.words('.vs-ended p')[0] ?? '')); await settle();
  assert.equal(page.all('.vs-picker')[0].value, '2:1', 'the VM from before stays');
  if (end.looked_at) {
    page.click('What it looked at'); assert.match(page.words('.vs-looked li')[0], /A tokenizer/); assert.match(page.words('.vs-problem')[0], /Thread 5/);
    page.click('Back'); assert.equal(page.all('.vs-ended').length, 1);
  } else assert.equal(button(page, 'What it looked at'), undefined);
  page.click('Hide'); assert.equal(page.all('.vs-ended').length, 0);
  page.view.setVisible(false); page.view.setVisible(true); await settle(); assert.equal(page.all('.vs-ended').length, 0, 'once is enough');
}
// 12. The short look stays when the long replay fails, and says that it is short.
{
  const cut = {...SITE, most_steps: run.length}, dispatcher = {kind: 'js', id: 6, offset: 41};
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [cut]}], job: job({running: false, outcome: 'failed', error: 'The disk is full', replay: 2, site: 0})});
  page.view.setVisible(true);
  await until('what is missing', () => /^The replay that keeps every step failed\. The disk is full\. Only its first steps are here\./.test(page.words('.vs-ended p')[0] ?? ''));
  assert.equal(page.all('.vs-strip').length, 0, 'it is said once');
  page.click('Hide'); assert.match(page.words('.vs-strip')[0], new RegExp(`Only its first ${run.length} steps are here`));
  page.click('Keep every step'); await until('its job', () => server.posted.length === 1);
  assert.deepEqual(server.posted[0], {action: 'start', confirm_offline_execution: true, stream: 1, dispatcher});
}
// The place that is followed can be one the replay does not come to.
{
  const none = {...SITE, verdict: 'none', sure: null, note: 'A tokenizer'}, looked = {site: null, dispatcher: DISPATCHER, note: 'A tokenizer'};
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [none]}], job: job({running: false, outcome: 'no_machine', replay: 2, looked_at: [looked]})});
  page.view.setVisible(true); await until('the list', () => page.words('.vs-looked li').length === 1);
  page.click('Follow it anyway'); await until('its job', () => button(page, 'Stop'));
  server.job = job({running: false, outcome: 'not_reached', error: 'No state could be kept at this place: the script never ran'});
  await until('that it was not reached', () => page.words('.vs-blank h2')[0] === 'This place could not be followed');
  assert.match(page.words('.vs-problem')[0], /the script never ran/); assert.match(page.words('.vs-looked li')[0], /A tokenizer/);
}
// 13. With a thread that could not be searched nobody knows that there is no VM.
for (const looked_at of [[], [{site: null, dispatcher: DISPATCHER, note: 'A tokenizer'}]]) {
  const threads = [{stream: 1, outcome: looked_at.length ? 'no_machine' : 'no_dispatcher', error: null}, {stream: 5, outcome: 'failed', error: 'It is damaged'}, {stream: 9, outcome: 'failed', error: 'It is cut'}];
  const page = screen({job: job({running: false, outcome: 'failed', error: `${DAMAGED}\nThread 9 could not be searched, so a VM can still be in it: It is cut`, looked_at, threads})});
  page.view.setVisible(true); await until('the threads', () => page.words('.vs-problem').length === 2);
  assert.deepEqual(page.words('.vs-problem').map(text => text.slice(0, 8)), ['Thread 5', 'Thread 9'], 'a line for each reason');
  assert.doesNotMatch(page.words('.vs-blank').join(' '), /No guest VM was found/);
  assert.equal(page.words('.vs-looked li').length, looked_at.length);
  if (looked_at.length) page.click('Look again'); assert.ok(button(page, 'Find the VMs'));
}
// A VM that was found in one thread does not hide that another could not be searched, nor
// does it in a backend that did not run the search itself.
for (const own of [true, false]) {
  const search = {outcome: 'followed', error: null, not_looked_at: 0, threads: [{stream: 5, outcome: 'failed', error: 'It is damaged'}, {stream: 1, outcome: 'followed', error: null}]};
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, search, sites: [SITE]}], job: own ? job({running: false, replay: 2, site: 0, ...search}) : null});
  page.view.setVisible(true); await until('the thread', () => page.words('.vs-strip').join(' ').includes(DAMAGED));
}
// After a restart only the replays are left, and what is not known of them is not said.
{
  const none = {...SITE, verdict: 'none', sure: null, note: 'A tokenizer'}, threads = [{stream: 1, outcome: 'no_machine', error: null}, {stream: 5, outcome: 'failed', error: 'It is damaged'}];
  const after = async (replay, site, search) => {
    const page = screen({replays: [{replay, states_bytes: 9, ...(search === undefined ? {} : {search}), sites: [site]}]});
    page.view.setVisible(true); await until('the list', () => page.words('.vs-looked li').length); await settle();
    const [title] = page.words('.vs-blank h2'), text = page.words('.vs-blank').join(' ');
    page.click('Look again'); assert.ok(button(page, 'Find the VMs')); page.click('Back');
    return {title, text};
  };
  const failed = await after(REPLAY, none, {outcome: 'failed', error: DAMAGED, not_looked_at: 3, threads});
  assert.equal(failed.title, 'The search did not get to its end');
  assert.ok(failed.text.includes(DAMAGED) && failed.text.includes('3 less likely places were not looked at.') && !failed.text.includes('No guest VM was found'), failed.text);
  const whole = await after(REPLAY, none, {outcome: 'no_machine', error: null, not_looked_at: 1, threads: threads.slice(0, 1)});
  assert.equal(whole.title, 'No guest VM was found'); assert.match(whole.text, /1 less likely place was not looked at\./);
  for (const search of [undefined, null, {outcome: 'followed', error: null, not_looked_at: 0, threads: []}]) {
    const old = await after(REPLAY, none, search);
    assert.equal(old.title, 'No VM was found at these places'); assert.match(old.text, /a VM can still be at another place.*A tokenizer/);
  }
  assert.match((await after({...REPLAY, verdict: 'left', agreed_to_word: 7}, none)).text, /The replay left the recording\. It took another way at word 7/);
  assert.match((await after(REPLAY, {...SITE, steps: 0, verdict: null, sure: null, note: null, problem: 'its states are damaged'})).text, /Nothing is known of this place: its states are damaged\./);
}
// What a page's recording cannot be played without is said before the click.
{
  const page = screen({tools: {ready: true, missing: null, browser_global: false, worker_global: false, other_build: null}});
  page.view.setVisible(true); await until('the button', () => button(page, 'Find the VMs')?.disabled === false);
  assert.match(page.words('.vs-problem').join(' '), /window\.json, is not beside the replay program/);
}
// So is that the recording is of another browser than the program, and once it was
// tried the job says it, one time.
{
  const other_build = 'This recording is of another browser build', tools = {ready: true, missing: null, browser_global: true, worker_global: true, other_build};
  const page = screen({tools});
  page.view.setVisible(true); await until('the button', () => button(page, 'Find the VMs')?.disabled === false);
  assert.deepEqual(page.words('.vs-problem'), [other_build]);
  const tried = screen({tools, job: job({running: false, outcome: 'failed', error: `${other_build}.\nIt was refused`})});
  tried.view.setVisible(true); await until('the button', () => button(tried, 'Find the VMs'));
  assert.deepEqual(tried.words('.vs-problem'), [`${other_build}.`, 'It was refused']);
}
// A job that ended while another tab was looked at has its VM shown on the way back.
{
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE, OTHER]}]}), shown = () => page.all('.vs-picker')[0]?.value;
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); await settle();
  page.click('Find again'); page.click('Find the VMs'); await until('the job', () => button(page, 'Stop'));
  page.view.setVisible(false); await settle();
  server.replays.push({replay: NEW, states_bytes: 9, sites: [SITE]}); server.job = job({id: 2, running: false, outcome: 'followed', replay: 3, site: 0});
  page.view.setVisible(true); await until('the new VM', () => shown() === '3:0' && page.words('.vs-item-name').length); await settle();
  // Another that is picked then stays over the next way back.
  turn(page, page.all('.vs-picker')[0], '2:1'); await until('the other', () => shown() === '2:1'); await settle();
  page.view.setVisible(false); page.view.setVisible(true); await settle(); assert.equal(shown(), '2:1');
}
// While the states of a VM that was found are read, nothing invites to another search.
{
  const page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE]}]});
  const seen = new Set(), look = setInterval(() => { for (const title of page.words('.vs-blank h2')) seen.add(title); if (button(page, 'Find the VMs')) seen.add('a button'); }, 0);
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); clearInterval(look);
  assert.deepEqual([...seen].filter(one => !['Looking for the states of a VM', 'Reading the states'].includes(one)), []);
}
// A backend that does not answer for a while is asked again, until it says how the job ended.
{
  const page = screen(); page.view.setVisible(true); await until('the button', () => button(page, 'Find the VMs')?.disabled === false);
  page.click('Find the VMs'); await until('the job', () => button(page, 'Stop'));
  const before = server.asked.length; server.fails = 'It sleeps';
  await until('many questions', () => server.asked.length > before + 12);
  assert.match(page.words('.vs-notice')[0], /asked for again: It sleeps/); assert.ok(button(page, 'Stop'));
  Object.assign(server, {fails: null, replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE]}], job: job({running: false, outcome: 'followed', replay: 2, site: 0})});
  await until('the VM', () => page.words('.vs-item-name').length); assert.equal(page.all('.vs-notice').length, 0);
}
// The progress is read out by its phases, then the end, and the keyboard stays on the screen.
{
  const page = screen(), says = () => page.root.querySelector('.vs-told').textContent;
  const focused = []; let active = null;
  Object.defineProperty(page.document, 'activeElement', {configurable: true, get: () => active?.isConnected ? active : null});
  page.window.HTMLElement.prototype.focus = function () { active = this; focused.push(this.textContent); };
  page.view.setVisible(true); await until('the button', () => button(page, 'Find the VMs')?.disabled === false);
  assert.deepEqual(focused, [], 'nothing takes the focus by itself');
  active = button(page, 'Find the VMs'); page.click('Find the VMs'); await until('the job', () => button(page, 'Stop'));
  assert.equal(focused.at(-1), 'Stop');
  server.job = job({doing: 'Looking for registers and a stack (2 of 6)'}); await until('the phase', () => says() === 'Looking for registers and a stack');
  Object.assign(server, {replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE]}], job: job({running: false, outcome: 'followed', replay: 2, site: 0})});
  await until('the end', () => says() === 'The states of JavaScript · character 1,200 are here.');
  assert.ok(active === page.all('.vs-picker')[0], 'the keyboard is at what was found');
}
// Two copies of one script have the same places, and are told apart.
{
  const copy = {...SITE, site: 1, dispatcher: {...DISPATCHER, id: 9}}, page = screen({replays: [{replay: REPLAY, states_bytes: 9, sites: [SITE, copy, {...OTHER, site: 2}]}]});
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length);
  assert.deepEqual(page.words('.vs-picker option'), ['JavaScript · character 1,200, script 6', 'JavaScript · character 1,200, script 9', 'JavaScript · character 9,000']);
}
// 14. Several programs: each has a listing of its own, and a place names its program.
{
  const program = pages['/program'], steps = pages['/steps'], at = pages['/at'];
  const codes = [{code: 0, first_step: 0, steps: 20, length: 12, places: 6}, {code: 1, first_step: 20, steps: 13, length: 4, places: 1}];
  pages['/program'] = q => q.get('code') === '1' ? {code: 1, codes: 2, total: 1, next_at: null, rows: [{at: 4, op: 'less', does: 'c = x < 9', runs: 3, first_step: 20, next: [], more_next: false}]} : program(q);
  pages['/steps'] = q => { const page = steps(q); return {...page, rows: page.rows.map(row => ({...row, code: row.step >= 20 ? 1 : 0}))}; };
  pages['/at'] = q => { const state = at(q), code = row => row && {...row, code: row.step >= 20 ? 1 : 0}; return {...state, instruction: code(state.instruction), before: code(state.before), call: state.step >= 5 ? {from: 5, to: null} : null}; };
  const page = screen({...ready(), machine: {codes}});
  page.view.setVisible(true); await until('the VM', () => page.words('.vs-item-name').length); page.click('Program');
  await until('the first program', () => page.words('.vs-instruction .vs-does').length === 6);
  assert.deepEqual(page.words('.vs-codes option'), ['Program 0: 6 places, ran for 20 steps', 'Program 1: 1 place, ran for 13 steps']);
  turn(page, page.all('.vs-codes select')[0], '1');
  await until('the second program', () => page.words('.vs-instruction .vs-does').join() === 'c = x < 9');
  click(page, page.all('.vs-instruction')[0]); await until('its runs', () => server.asked.some(one => one.path === '/steps' && one.query.at === '4'));
  assert.equal(server.asked.find(one => one.path === '/steps' && one.query.at === '4').query.code, '1', 'the runs are those of this program');
  page.click('Steps'); page.all('.vs-step-input')[0].value = '6'; page.key('.vs-step-input', 'Enter');
  await until('the place', () => page.words('.vs-now-line .vs-link')[1] === `at ${run[6].at} of program 0`);
  await settle(); assert.equal(page.words('#vs-step-6 .vs-place')[0], `0:${run[6].at}`);
  assert.match(page.words('.vs-pane-state .vs-pane-head')[0], /in the call of step 4; new since step 5 is marked/);
  click(page, page.all('.vs-now-line .vs-link')[1]);
  await until('its listing', () => page.all('.vs-codes select')[0]?.value === '0' && page.all('.vs-instruction[aria-selected="true"] .vs-place')[0]?.textContent === String(run[6].at));
  Object.assign(pages, {'/program': program, '/steps': steps, '/at': at});
}
// 15. What is not certain says so: where the operation is, what a step did, and who uses a value.
{
  const trace = pages['/trace'], value = pages['/value'];
  pages['/trace'] = q => ({...trace(q), ...(q.get('direction') === 'forward' ? {rows: [], steps_unread: 1204, first_unread: 9} : {})});
  pages['/value'] = q => ({...value(q), ...(q.get('cell') === '1' ? {is: 'Map', stands_at: {cell: '2', name: 'regs'}} : {})});
  const page = screen({...ready(), machine: {sure: 'unsure', note: 'The operation can be code[pc] or code[pc - 3].', other_offset: -3, passed_over: {places: 2, changes: 14}}});
  page.view.setVisible(true); await until('the doubt', () => /can be code\[pc\] or code\[pc - 3\]\. Read it the other way/.test(page.words('.vs-strip')[0] ?? ''));
  assert.match(page.words('.vs-strip')[0], /2 places of a kind this version does not know were passed over, with 14 changes/);
  server.machine = {};
  page.click('Read it the other way'); await until('the other reading', () => /You said that the operation stands 3 before the position/.test(page.words('.vs-strip')[0] ?? ''));
  assert.equal(server.asked.filter(one => one.path === '/machine').at(-1).query.operation_offset, '-3');
  click(page, page.all('.vs-item[data-id="0"]')[0]); const select = page.all('.vs-offset select')[0]; assert.equal(select.value, '-3');
  turn(page, select, '1'); await until('one more', () => /stands 1 after the position/.test(page.words('.vs-strip')[0] ?? ''));
  page.click('Undo'); await until('the first reading', () => page.all('.vs-strip').length === 0); await settle();
  page.click('Steps'); page.all('.vs-step-input')[0].value = String(LAST); page.key('.vs-step-input', 'Enter');
  await until('the last step', () => page.words('.vs-now-line')[0]?.includes('note gets')); await settle();
  assert.equal(page.all('.vs-now-line .vs-checked')[0].textContent, 'not all of it is understood');
  assert.match(page.all(`#vs-step-${LAST - 1}`)[0].title, /not all of it is understood.*and 1 value that the interpreter keeps for itself/s);
  assert.match(page.all(`#vs-step-${LAST - 2}`)[0].title, /checked on 1,200 runs/);
  page.click('Where it goes'); await until('what could not be read', () => /1,204 steps on the way are not understood and may use it too, the first at 9\./.test(page.words('.vs-way').join(' ')));
  click(page, page.all('.vs-cell[data-id="1"] .vs-cell-name')[0]); await until('where it stands', () => /The same as regs\./.test(page.words('.vs-whole')[0] ?? ''));
  Object.assign(pages, {'/trace': trace, '/value': value});
}
// 16. Lists longer than a browser can lay out scroll in parts, without a jump.
{
  const page = screen(), {LongList} = page.part('RebVmStatesDraw'), {document} = page, holder = document.createElement('div');
  const list = new LongList(holder, {row: 20, make: index => { const node = document.createElement('i'); node.textContent = String(index); return node; }});
  list.set(3_000_000); list.paint();
  assert.equal(holder.querySelector('.vs-rows').style.height, '2000000px');
  const first = () => Number(holder.querySelector('i').textContent);
  list.show(2_000_000); list.paint(); assert.ok(first() < 2_000_000 && first() > 1_999_970);
  for (const way of [1, -1]) for (let turn = 0; turn < 200; turn++) { const before = list.first; holder.scrollTop += way * 20 * 5000; list.move(); assert.equal(list.first, before + way * 5000, 'a part moves along without a jump'); if (list.first < 10_000 || list.first > 2_980_000) break; }
  list.show(2_999_999); list.paint(); assert.equal(Number([...holder.querySelectorAll('i')].at(-1).textContent), 2_999_999);
  list.show(0); list.paint(); assert.equal(first(), 0);
}
// No window is so narrow that it hides how sure a role is or how long the run was.
{
  const styles = (await readFile(new URL('../apps/research-ui/vm_states.css', import.meta.url), 'utf8')).replace(/\/\*[\s\S]*?\*\//g, '');
  const hidden = [...styles.matchAll(/([^{}]+)\{[^{}]*display: none[^{}]*\}/g)].flatMap(([, names]) => names.split(',').map(name => name.trim().split(' ').at(-1)));
  assert(hidden.length > 3); for (const name of ['.vs-sure', '.vs-facts']) assert(!hidden.includes(name), `${name} is hidden`);
}
console.log('VM states UI passed: start, stop, refusals, values, program, steps, long lists and inert text');
