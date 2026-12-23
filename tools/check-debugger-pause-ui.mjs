// The paused-state sidebar sections against protocol/native-debugger-pause-v1.md:
// the production debugger_pause.js module with only DOM leaves and fetch
// faked. It checks what a researcher sees and what the controls send, that a
// value from a page reaches the DOM as text, and that a new lease drops every
// value read under the previous one.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runInNewContext} from 'node:vm';
import {fakeDocument} from './check-command-palette.mjs';
import {countTextSource} from './count-text-source.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const read = path => readFile(join(root, path), 'utf8');
const settle = () => new Promise(resolve => setImmediate(resolve));
const source = countTextSource + await read('apps/research-ui/debugger_pause.js');

function load(fetch) {
  const {document, create, fire} = fakeDocument();
  const context = {document, globalThis: undefined, fetch, AbortSignal: {timeout: () => null},
    console: {error() {}}};
  context.globalThis = context;
  runInNewContext(source, context);
  const panel = context.RebDebuggerPause.create({fetch});
  return {panel, document, create, fire, context};
}

const sectionOf = (panel, id) => panel.sections.find(section => section.id === id);
const texts = node => node.all.slice(1).filter(child => child.className?.includes?.('debugger-pause-value'))
  .map(child => child.textContent);
const buttons = node => node.all.slice(1).filter(child => child.tagName === 'BUTTON');
const buttonNamed = (node, text) => buttons(node).find(button => button.textContent.includes(text));

const DOCUMENT = Object.freeze({target_id: '22', frame: 'top'});
const FRAME = Object.freeze({
  index: 0, function_name: 'collect', script_id: 11, line: 7, column: 4, this_object_id: null,
  scopes: [{type: 'local', name: 'collect', object_id: '2'}, {type: 'global', object_id: '1'}]
});

function paused(overrides = {}) {
  return {
    contract_version: 1, availability: 'available', reason: null, policy: 'approved', detectable: true,
    lease_limit_ms: 60000, active_indication: 'Debugger active (detectable)',
    quiet_mode: true, document: DOCUMENT, last_clear: null, exceptions: 'uncaught',
    breakpoints: [{breakpoint_id: '1', kind: 'conditional', resolved: true, hits: 1, script_id: 11,
      line: 7, column: 4, condition_set: true, logpoint: false}],
    lease: {lease_id: '4', state: 'active', expires_in_ms: 58000},
    paused: true,
    pause: {reason: 'breakpoint', breakpoint_id: '1', lease_id: '4', frames_recorded: 2, async_frames: 0,
      frames_truncated: false, frames: [FRAME, {...FRAME, index: 1, function_name: '', line: 11}]},
    ...overrides
  };
}

// Unsupported says so plainly; it is never an idle debugger with no breakpoints.
{
  const {panel} = load(async () => { throw new Error('no request is sent'); });
  const {create} = load(async () => { throw new Error('unused'); });
  for (const [reason, text] of [['browser_debugger_unsupported', 'experiment is off for this session'],
    ['peer_unavailable', 'did not answer'], ['peer_not_answering', 'is not known']]) {
    const body = create('div', 'body');
    sectionOf(panel, 'pause').render(body, {status: 'ready', document: {contract_version: 1, availability: 'unsupported',
      reason, active_indication: null, document: null, paused: false, pause: null, breakpoints: []}});
    assert(body.textContent.includes(text), reason);
    assert(!body.textContent.includes('Debugger active'), reason);
  }
  // Every section says the same honest thing while the session has no
  // debugger: there is no authorized document to say anything else about.
  for (const id of ['breakpoints', 'call-stack', 'scope', 'watch']) {
    const body = create('div', id);
    sectionOf(panel, id).render(body, {status: 'ready',
      document: {availability: 'unsupported', reason: 'browser_debugger_unsupported', paused: false, pause: null}});
    assert(body.textContent.includes('experiment is off for this session'), id);
    assert(!body.textContent.includes('No breakpoint is set'), id);
    assert(!body.textContent.includes('not paused'), id);
  }
  const stack = create('div', 'stack');
  sectionOf(panel, 'call-stack').render(stack, {status: 'ready',
    document: {availability: 'available', document: null, paused: false, pause: null}});
  assert(stack.textContent.includes('not paused'));
}

// A pause names the reason, the document, quiet mode and the lease, and says
// the page can tell. The step controls send exactly one command each.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push([url, JSON.parse(options.body)]);
    return {ok: true, status: 200, json: async () => ({action: JSON.parse(options.body).action, status: 'ok',
      paused: false, resumed: true, lease: null, pause: null, breakpoint: null, value: null, properties: null})};
  });
  const body = create('div', 'body');
  const view = {status: 'ready', document: paused()};
  sectionOf(panel, 'pause').render(body, view);
  assert(body.textContent.includes('Debugger active (detectable)'));
  assert(body.textContent.includes('target 22, the top frame'));
  assert(body.textContent.includes('ignored (quiet mode)'));
  assert(body.textContent.includes('active, 58 s left'));
  assert(body.textContent.includes('paused at a breakpoint'));
  for (const [label, action] of [['Resume', 'resume'], ['Step over', 'step_over'], ['Step into', 'step_into'],
    ['Step out', 'step_out'], ['Release lease', 'release_lease']]) {
    const button = buttonNamed(body, label);
    assert(button && !button.disabled, label);
    sent.length = 0;
    button.listeners.click[0]();
    await settle();
    assert.equal(sent.length, 1, label);
    assert.equal(sent[0][0], '/api/native-debugger/actions');
    assert.deepEqual(sent[0][1], {action, target_id: '22', lease_id: '4'});
  }
  assert(buttonNamed(body, 'Pause').disabled, 'Pause is for a page that is running');
}

// Running: every stepping control is disabled and nothing can be sent.
{
  const {panel, create} = load(async () => { throw new Error('no request is sent while running'); });
  const body = create('div', 'body');
  const running = paused({paused: false, pause: null, lease: {lease_id: '4', state: 'released', expires_in_ms: 0}});
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: running});
  assert(body.textContent.includes('released; the page is running'));
  for (const label of ['Resume', 'Step over', 'Step into', 'Step out', 'Release lease']) {
    assert(buttonNamed(body, label).disabled, label);
  }
  assert(!buttonNamed(body, 'Pause').disabled);
  const expired = paused({paused: false, pause: null, lease: {lease_id: '4', state: 'expired', expires_in_ms: 0}});
  const second = create('div', 'second');
  sectionOf(panel, 'pause').render(second, {status: 'ready', document: expired});
  assert(second.textContent.includes('expired; the browser resumed the page'));
}

// The call stack is every recorded frame, innermost first, and says when the
// stack was deeper than the bound.
{
  const {panel, create} = load(async () => { throw new Error('unused'); });
  const body = create('div', 'body');
  const deep = paused();
  deep.pause.frames_recorded = 1024;
  deep.pause.async_frames = 32;
  deep.pause.frames_truncated = true;
  sectionOf(panel, 'call-stack').render(body, {status: 'ready', document: deep});
  const frames = body.all.slice(1).filter(node => node.className === 'debugger-pause-frame');
  assert.equal(frames.length, 2);
  assert.equal(buttonNamed(body, 'Show all'), undefined, 'a short stack needs no control');
  assert(frames[0].textContent.includes('collect · script 11 line 7:4'));
  assert(frames[1].textContent.includes('(anonymous)'));
  assert(body.textContent.includes('1024 recorded'));
  assert(body.textContent.includes('32 async'));
  assert(body.textContent.includes('deeper than the 1,024 frame bound'));

  // Only the rows a reader can use are mounted until they ask for the rest.
  const long = paused();
  long.pause.frames = Array.from({length: 200}, (value, index) => ({...FRAME, index}));
  long.pause.frames_recorded = 200;
  const wide = create('div', 'wide');
  const section = sectionOf(panel, 'call-stack');
  section.render(wide, {status: 'ready', document: long});
  assert.equal(wide.all.slice(1).filter(node => node.className === 'debugger-pause-frame').length, 64);
  buttonNamed(wide, 'Show all 200 frames').listeners.click[0]();
  section.render(wide, {status: 'ready', document: long});
  assert.equal(wide.all.slice(1).filter(node => node.className === 'debugger-pause-frame').length, 200);
}

// A scope is read only when it is opened, in pages, and a value that looks
// like markup is still only text.
{
  const sent = [];
  const pages = [
    {object_id: '2', offset: 0, next_offset: '1', total: 2,
      items: [{name: 'item', kind: 'number', text: '2', truncated: false, object_id: null}]},
    {object_id: '2', offset: 1, next_offset: null, total: 2,
      items: [{name: 'title', kind: 'string', text: '"<img src=x onerror=alert(1)>"', truncated: true, object_id: null}]}
  ];
  const {panel, create} = load(async (url, options) => {
    const body = JSON.parse(options.body);
    sent.push(body);
    return {ok: true, status: 200, json: async () => ({action: body.action, status: 'ok', paused: true,
      resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: pages[sent.length - 1]})};
  });
  const view = {status: 'ready', document: paused()};
  const body = create('div', 'body');
  const scope = sectionOf(panel, 'scope');
  scope.render(body, view);
  assert.equal(sent.length, 0, 'a closed scope reads nothing');
  buttonNamed(body, 'local').listeners.click[0]();
  await settle();
  assert.deepEqual(sent[0], {action: 'get_properties', target_id: '22',
    lease_id: '4', object_id: '2', offset: 0, limit: 256});
  // The section painted itself again when the read landed, with no second
  // render from the sidebar and without losing the scope just opened.
  assert(body.textContent.includes('item'), 'the opened scope shows at once');
  buttonNamed(body, 'Show more of 2').listeners.click[0]();
  await settle();
  assert.equal(sent[1].offset, 1);
  const markup = body.all.slice(1).find(node => node.className === 'debugger-pause-value' &&
    node.textContent.includes('onerror'));
  assert.equal(markup.children.length, 0, 'a captured value is a text node, never parsed markup');
  assert(markup.textContent.endsWith('(cut)'), 'a cut value says so');

  // A new lease is a new pause: nothing read under the old one survives.
  const next = paused();
  next.lease = {lease_id: '5', state: 'active', expires_in_ms: 60000};
  scope.render(body, {status: 'ready', document: next});
  assert(!body.textContent.includes('onerror'), 'values do not cross a pause');
}

// A watch is evaluated on the innermost frame, an exception is shown as one,
// and nothing is read while the page runs.
{
  const replies = [
    {kind: 'number', text: '3', truncated: false, object_id: null, threw: false},
    {kind: 'error', text: 'nope is not defined', truncated: false, object_id: null, threw: true}
  ];
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    const body = JSON.parse(options.body);
    sent.push(body);
    return {ok: true, status: 200, json: async () => ({action: body.action,
      status: replies[sent.length - 1].threw ? 'evaluation_error' : 'ok', paused: true, resumed: false,
      lease: null, pause: null, breakpoint: null, value: replies[sent.length - 1], properties: null})};
  });
  const view = {status: 'ready', document: paused()};
  const body = create('div', 'body');
  const watch = sectionOf(panel, 'watch');
  watch.render(body, view);
  const fieldOf = () => body.all.slice(1).find(node => node.className === 'debugger-pause-watch-input');
  fieldOf().value = 'total + item';
  buttonNamed(body, 'Watch').listeners.click[0]();
  await settle();
  assert.deepEqual(sent[0], {action: 'evaluate_on_frame', target_id: '22',
    lease_id: '4', call_frame_index: 0, expression: 'total + item'});
  assert(texts(body).includes('3'), 'the result shows without another sidebar render');
  fieldOf().value = 'nope';
  buttonNamed(body, 'Watch').listeners.click[0]();
  await settle();
  const threw = body.all.slice(1).find(node => node.className === 'debugger-pause-threw');
  assert(threw && threw.textContent.includes('not defined'));
  assert.equal(panel.state.watches.length, 2);

  const running = paused({paused: false, pause: null, lease: {lease_id: '4', state: 'released', expires_in_ms: 0}});
  watch.render(body, {status: 'ready', document: running});
  assert(body.textContent.includes('the page is running'));
  for (const button of buttons(body).filter(node => node.textContent === 'Read')) {
    assert(button.disabled, 'a watch cannot be read while the page runs');
  }
}

// A refusal from the backend is shown, and nothing is retried.
{
  const {panel, create} = load(async () => ({ok: false, status: 503,
    json: async () => ({error: 'This session did not turn on the pausing debugger experiment.', code: 'dependency_unavailable'})}));
  const body = create('div', 'body');
  const view = {status: 'ready', document: paused()};
  const section = sectionOf(panel, 'pause');
  section.render(body, view);
  buttonNamed(body, 'Resume').listeners.click[0]();
  await settle();
  section.render(body, view);
  assert(body.textContent.includes('This session did not turn on the pausing debugger experiment.'));
}

// A status the command did not expect is reported as a refusal that changed
// nothing, not as a success.
{
  const {panel, create} = load(async (url, options) => ({ok: true, status: 200,
    json: async () => ({action: JSON.parse(options.body).action, status: 'stale_lease', paused: true,
      resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: null})}));
  const body = create('div', 'body');
  const view = {status: 'ready', document: paused()};
  const section = sectionOf(panel, 'pause');
  section.render(body, view);
  buttonNamed(body, 'Step over').listeners.click[0]();
  await settle();
  section.render(body, view);
  assert(body.textContent.includes('step_over: stale lease; nothing else changed'));
}

// Breakpoints of every kind are listed with what they match, and a logpoint
// says it never pauses.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push(JSON.parse(options.body));
    return {ok: true, status: 200, json: async () => ({action: 'remove_breakpoint', status: 'ok',
      paused: true, resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: null})};
  });
  const answer = paused();
  answer.breakpoints = [
    {breakpoint_id: '1', kind: 'logpoint', resolved: true, hits: 0, script_id: 11, line: 7, column: 4,
      condition_set: false, logpoint: true},
    {breakpoint_id: '2', kind: 'conditional', resolved: true, hits: 3, script_id: 11, line: 9, column: 2,
      condition_set: true, logpoint: false},
    {breakpoint_id: '3', kind: 'line', resolved: false, hits: 1, script_id: 12, line: 2, column: 0,
      condition_set: false, logpoint: false}
  ];
  const body = create('div', 'body');
  sectionOf(panel, 'breakpoints').render(body, {status: 'ready', document: answer});
  assert(body.textContent.includes('Logpoint · script 11 line 7:4'));
  assert(body.textContent.includes('never pauses'));
  assert(body.textContent.includes('Conditional · script 11 line 9:2'));
  assert(body.textContent.includes('Line · script 12 line 2:0'));
  assert(body.textContent.includes('0 hits'));
  assert(body.textContent.includes('not bound yet'));
  assert(body.textContent.includes('3 hits'));
  assert(body.textContent.includes('1 hit'));
  buttons(body).find(button => button.textContent === 'Remove').listeners.click[0]();
  await settle();
  assert.deepEqual(sent[0], {action: 'remove_breakpoint', target_id: '22',
    breakpoint_id: '1'});
  const empty = create('div', 'empty');
  sectionOf(panel, 'breakpoints').render(empty, {status: 'ready', document: paused({breakpoints: []})});
  assert(empty.textContent.includes('No breakpoint is set'));
}

// Without an authorized document nothing can be sent at all.
{
  const {panel, create} = load(async () => { throw new Error('no request is sent'); });
  const body = create('div', 'body');
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: paused({document: null, active_indication: null,
    paused: false, pause: null, last_clear: 'navigated', lease: null})});
  assert(body.textContent.includes('Debugger attached to no document'));
  assert(body.textContent.includes('cleared: navigated'));
  for (const button of buttons(body)) assert(button.disabled, button.textContent);
}

// With no authorized document, each document the Console lists has one
// explicit action, and that action is the confirmation the contract asks for.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push(JSON.parse(options.body));
    return {ok: true, status: 200, json: async () => ({action: 'select_document', status: 'ok', paused: false,
      resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: null})};
  });
  const body = create('div', 'body');
  const frames = [{target_id: '22', label: 'top #22 · <b>Shop</b>', origin: 'https://a.test', frame: 'top', out_of_process: false},
    {target_id: '23', label: 'child #23', origin: 'https://b.test', frame: 'child', out_of_process: true}];
  const answer = paused({document: null, active_indication: null, paused: false, pause: null, lease: null,
    breakpoints: [], threads: {frames}});
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: answer});
  assert(body.textContent.includes('the page can detect the debugger'), 'the consent says what it allows');
  assert(body.textContent.includes('top #22 · <b>Shop</b>'), 'a page title is text');
  assert(body.textContent.includes('child #23 · another process'));
  const allow = buttons(body).filter(button => button.textContent === 'Allow pausing');
  assert.equal(allow.length, 2);
  for (const label of ['Resume', 'Step over', 'Pause', 'Release document', 'Uncaught']) {
    assert.equal(buttonNamed(body, label), undefined, `${label} needs an authorized document`);
  }
  allow[1].listeners.click[0]();
  await settle();
  assert.deepEqual(sent, [{action: 'select_document', target_id: '23', confirm_pause: true}]);
  // Nothing listed yet: a note, and nothing to press.
  const none = create('div', 'none');
  sectionOf(panel, 'pause').render(none, {status: 'ready', document: {...answer, threads: {frames: []}}});
  assert(none.textContent.includes('No document is listed yet'));
  assert.equal(buttons(none).length, 0);
  // Breakpoints wait for a document too.
  const marks = create('div', 'marks');
  sectionOf(panel, 'breakpoints').render(marks, {status: 'ready', document: answer});
  assert(marks.textContent.includes('Allow pausing on a document'));
  assert.equal(marks.all.slice(1).filter(node => node.tagName === 'INPUT').length, 0);
}

// The exception mode is three buttons, the current one pressed and disabled;
// Release document ends the authorization. Each sends exactly one command.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push(JSON.parse(options.body));
    return {ok: true, status: 200, json: async () => ({action: JSON.parse(options.body).action, status: 'ok',
      paused: false, resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: null})};
  });
  const body = create('div', 'body');
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: paused()});
  const current = buttonNamed(body, 'Uncaught');
  assert(current.disabled && current.getAttribute('aria-pressed') === 'true', 'the current mode is pressed');
  assert.equal(buttonNamed(body, 'All').getAttribute('aria-pressed'), 'false');
  buttonNamed(body, 'All').listeners.click[0]();
  await settle();
  buttons(body).find(button => button.textContent === 'None').listeners.click[0]();
  await settle();
  buttonNamed(body, 'Release document').listeners.click[0]();
  await settle();
  assert.deepEqual(sent, [
    {action: 'pause_on_exceptions', target_id: '22', mode: 'all', confirm_pause: true},
    {action: 'pause_on_exceptions', target_id: '22', mode: 'none', confirm_pause: true},
    {action: 'release_document', target_id: '22'}
  ]);
  // A Pause that is still to come says so and is not sent twice.
  const waiting = create('div', 'waiting');
  sectionOf(panel, 'pause').render(waiting, {status: 'ready', document: paused({paused: false, pause: null,
    lease: null, pause_pending: true, document: {target_id: '23', frame: 'child'}})});
  assert(waiting.textContent.includes('running; stops at this document’s next JavaScript'));
  assert(buttonNamed(waiting, 'Pause').disabled);
  // It can be taken back, which names no lease because nothing has stopped.
  sent.length = 0;
  buttonNamed(waiting, 'Cancel pause').listeners.click[0]();
  await settle();
  assert.deepEqual(sent, [{action: 'resume', target_id: '23'}]);
  assert.equal(buttonNamed(body, 'Cancel pause'), undefined, 'nothing to take back while the page is stopped');
}

// Adding a breakpoint: the form checks what it can before anything is sent,
// sends one set_breakpoint per kind, and keeps what is typed through repaints.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push(JSON.parse(options.body));
    return {ok: true, status: 200, json: async () => ({action: 'set_breakpoint', status: 'ok', paused: false,
      resumed: false, lease: null, pause: null, breakpoint: null, value: null, properties: null})};
  });
  const body = create('div', 'body');
  const section = sectionOf(panel, 'breakpoints');
  const view = {status: 'ready', document: paused({breakpoints: []})};
  section.render(body, view);
  const fields = () => body.all.slice(1).filter(node => node.tagName === 'INPUT');
  const [script, line, column, text] = fields();
  assert.equal(column.value, '0', 'column starts at 0');
  assert.equal(text.disabled, true, 'a line breakpoint takes no text');
  script.value = '11';
  line.value = 'nine';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.equal(sent.length, 0, 'a line that is not a number sends nothing');
  assert(body.textContent.includes('line must be a whole number; nothing was sent'));
  line.value = '9';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'set_breakpoint', target_id: '22', script_id: 11, line: 9, column: 0,
    confirm_pause: true});
  // A repaint keeps the same fields, so typing and focus survive a poll.
  section.render(body, view);
  assert.equal(fields()[0], script, 'the same field after a repaint');
  assert.equal(script.value, '11');
  buttonNamed(body, 'Conditional').listeners.click[0]();
  assert.equal(text.disabled, false);
  assert.equal(buttonNamed(body, 'Conditional').disabled, true, 'the chosen kind is pressed');
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert(body.textContent.includes('a condition is needed; nothing was sent'));
  text.value = 'i === 3';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'set_breakpoint', target_id: '22', script_id: 11, line: 9, column: 0,
    condition: 'i === 3', confirm_pause: true});
  assert.equal(text.value, '', 'the text clears once sent');
  buttonNamed(body, 'Logpoint').listeners.click[0]();
  text.value = 'é'.repeat(513);
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert(body.textContent.includes('over 1024 bytes'), 'the byte bound counts UTF-8');
  text.value = 'reached ${total}';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'set_breakpoint', target_id: '22', script_id: 11, line: 9, column: 0,
    log_message: 'reached ${total}', confirm_pause: true});
  assert.equal(sent.length, 3);
  // The same field takes a URL, for a script that has no id yet.
  buttons(body).find(button => button.textContent === 'Line').listeners.click[0]();
  script.value = ' https://a.test/late.js ';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'set_breakpoint', target_id: '22', url: 'https://a.test/late.js', line: 9,
    column: 0, confirm_pause: true});
  script.value = '';
  buttonNamed(body, 'Add breakpoint').listeners.click[0]();
  await settle();
  assert.equal(sent.length, 4);
  assert(body.textContent.includes('a script id or a URL of at most 2048 bytes is needed; nothing was sent'));
}

// A breakpoint by URL names it, one that waits for its script says so, and a
// condition that threw is not a breakpoint that was never reached.
{
  const {panel, create} = load(async () => { throw new Error('unused'); });
  const answer = paused();
  answer.breakpoints = [
    {breakpoint_id: '1', kind: 'line', resolved: false, hits: 0, script_id: 0, url: 'https://a.test/late.js', line: 7,
      column: 0, condition_set: false, condition_error: null, logpoint: false},
    {breakpoint_id: '2', kind: 'conditional', resolved: true, hits: 0, script_id: 11, url: null, line: 9, column: 2,
      condition_set: true, condition_error: 'ReferenceError: x is not defined', logpoint: false}
  ];
  const body = create('div', 'body');
  sectionOf(panel, 'breakpoints').render(body, {status: 'ready', document: answer});
  assert(body.textContent.includes('Line · https://a.test/late.js line 7:0'));
  assert(body.textContent.includes('waits for its script'));
  assert(body.textContent.includes('Condition failed: ReferenceError: x is not defined'));
}

// A refusal gives its reason, and so does an answer that ended something.
{
  const reasons = ['SyntaxError: Unexpected end of input', 'The document went away while the expression ran. The debugger is off.'];
  const {panel, create} = load(async (url, options) => ({ok: true, status: 200,
    json: async () => ({action: JSON.parse(options.body).action, status: reasons.length === 2 ? 'invalid_input' : 'ok',
      reason: reasons.shift(), paused: true, resumed: false, lease: null, pause: null, breakpoint: null, value: null,
      properties: null})}));
  const body = create('div', 'body');
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: paused()});
  buttonNamed(body, 'Step over').listeners.click[0]();
  await settle();
  assert(body.textContent.includes('step_over: SyntaxError: Unexpected end of input'));
  buttonNamed(body, 'Step over').listeners.click[0]();
  await settle();
  assert(body.textContent.includes('step_over: The document went away while the expression ran.'));
}

// What a pause could not read, what was thrown, what scheduled the code, whose
// place the selection took and a page that does not answer are all said.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    sent.push(JSON.parse(options.body));
    return {ok: true, status: 200, json: async () => ({action: 'get_properties', status: 'ok', paused: true, resumed: false,
      lease: null, pause: null, breakpoint: null, value: null, properties: {object_id: '40', offset: 0, next_offset: null,
        total: 4, items: [
          {name: 'message', kind: 'string', text: '"a\ufffd"', truncated: true, lone_surrogates: 1, slot: 'own', object_id: null},
          {name: '#key', kind: 'number', text: '7', truncated: false, slot: 'private', object_id: null},
          {name: '[[Entries]]', kind: 'object', text: 'Array(2)', truncated: false, slot: 'internal', object_id: '41'},
          {name: 'n\ufffd', name_truncated: true, name_lone_surrogates: 2, kind: 'number', text: '1', wasm_type: 'i32',
            truncated: false, slot: 'own', object_id: null}]}})};
  });
  const answer = paused({renderer: 'not_answering', replaced_document: '21'});
  Object.assign(answer.pause, {reason: 'other', note: 'V8 called this stop OOM.',
    exception: {kind: 'object', text: 'Error: no', truncated: false, object_id: '40', threw: true, uncaught: true},
    async_frames: 2, async_truncated: true, async_stack: [
      {cause: 'Promise.then', function_name: 'later', script_id: 11, line: 10, column: 1},
      {function_name: '', script_id: 11, line: 2, column: 0}]});
  const view = {status: 'ready', document: answer};
  const body = create('div', 'body');
  sectionOf(panel, 'pause').render(body, view);
  assert(body.textContent.includes('V8 called this stop OOM.'));
  assert(body.textContent.includes('target 21; its breakpoints are gone'));
  assert(body.textContent.includes('busy or showing a dialog'));
  buttonNamed(body, '▶ Thrown: Error: no · uncaught').listeners.click[0]();
  await settle();
  assert.equal(sent[0].object_id, '40');
  assert(body.textContent.includes('"a\ufffd" (cut, 1 lone surrogate)'));
  assert(body.textContent.includes('#key') && body.textContent.includes('private'));
  assert(buttonNamed(body, '▶ [[Entries]]') && body.textContent.includes('internal'));
  assert(body.textContent.includes('n\ufffd (cut, 2 lone surrogates)') && body.textContent.includes('i32'));
  const stack = create('div', 'stack');
  sectionOf(panel, 'call-stack').render(stack, view);
  const async = stack.all.slice(1).filter(node => node.className.includes?.('debugger-pause-async'));
  assert.deepEqual(async.map(node => node.textContent), ['later · script 11 line 10:1', '(anonymous) · script 11 line 2:0']);
  assert(stack.textContent.includes('Scheduled by Promise.then'));
  assert(stack.textContent.includes('the async part goes back further'));
  // A read that was not answered neither shows a running page nor drops what
  // was read under the pause.
  const unread = {...paused(), availability: 'unknown', reason: 'peer_not_answering', paused: null, pause: null,
    lease: null, document: null};
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: unread});
  assert(body.textContent.includes('whether a page is paused is not known'));
  assert(!body.textContent.includes('running'));
  sectionOf(panel, 'pause').render(body, view);
  assert(body.textContent.includes('#key'), 'the values of this pause are still there');
  assert.equal(sent.length, 1);
}

// Choosing a frame in Call stack moves Scope and Watch to it, and Break here
// sets a line breakpoint where that frame stands.
{
  const sent = [];
  const {panel, create} = load(async (url, options) => {
    const body = JSON.parse(options.body);
    sent.push(body);
    return {ok: true, status: 200, json: async () => ({action: body.action, status: 'ok', paused: true, resumed: false,
      lease: null, pause: null, breakpoint: null, properties: null,
      value: {kind: 'number', text: '5', truncated: false, object_id: null, threw: false}})};
  });
  const answer = paused();
  answer.pause.frames[1] = {...FRAME, index: 1, function_name: 'outer', line: 11, column: 2,
    scopes: [{type: 'closure', name: 'outer', object_id: '9'}]};
  const view = {status: 'ready', document: answer};
  const stack = create('div', 'stack'), scope = create('div', 'scope'), watch = create('div', 'watch');
  sectionOf(panel, 'call-stack').render(stack, view);
  sectionOf(panel, 'scope').render(scope, view);
  sectionOf(panel, 'watch').render(watch, view);
  assert(scope.textContent.includes('Frame 0: collect'));
  buttonNamed(stack, 'outer · script 11 line 11:2').listeners.click[0]();
  assert(scope.textContent.includes('Frame 1: outer'), 'Scope follows the chosen frame at once');
  assert(buttonNamed(scope, 'closure · outer'));
  const rows = stack.all.slice(1).filter(node => node.className === 'debugger-pause-frame');
  assert.equal(rows[1].dataset.selected, 'true');
  watch.all.slice(1).find(node => node.className === 'debugger-pause-watch-input').value = 'depth';
  buttonNamed(watch, 'Watch').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'evaluate_on_frame', target_id: '22', lease_id: '4',
    call_frame_index: 1, expression: 'depth'});
  buttons(rows[1]).find(button => button.textContent === 'Break here').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'set_breakpoint', target_id: '22', script_id: 11, line: 11, column: 2,
    confirm_pause: true});
  // A new pause starts at the innermost frame again.
  const next = paused();
  next.lease = {lease_id: '5', state: 'active', expires_in_ms: 60000};
  sectionOf(panel, 'scope').render(scope, {status: 'ready', document: next});
  assert(scope.textContent.includes('Frame 0: collect'));
}

// An object inside a scope opens in place, read only when opened, and to a
// bounded depth.
{
  const sent = [];
  const pages = {
    2: {object_id: '2', offset: 0, next_offset: null, total: 1,
      items: [{name: 'config', kind: 'object', text: 'Object', truncated: false, object_id: '30'}]},
    30: {object_id: '30', offset: 0, next_offset: null, total: 1,
      items: [{name: 'key', kind: 'string', text: '"k-1"', truncated: false, object_id: null}]}
  };
  const {panel, create} = load(async (url, options) => {
    const body = JSON.parse(options.body);
    sent.push(body);
    return {ok: true, status: 200, json: async () => ({action: body.action, status: 'ok', paused: true, resumed: false,
      lease: null, pause: null, breakpoint: null, value: null, properties: pages[body.object_id]})};
  });
  const view = {status: 'ready', document: paused()};
  const body = create('div', 'body');
  sectionOf(panel, 'scope').render(body, view);
  buttonNamed(body, 'local').listeners.click[0]();
  await settle();
  assert.equal(sent.length, 1);
  buttonNamed(body, '▶ config').listeners.click[0]();
  await settle();
  assert.deepEqual(sent.at(-1), {action: 'get_properties', target_id: '22', lease_id: '4', object_id: '30', offset: 0, limit: 256});
  assert(body.textContent.includes('"k-1"'), 'the nested page shows in place');
  buttonNamed(body, '▼ config').listeners.click[0]();
  assert(!body.textContent.includes('"k-1"'), 'closing it hides the nested page');
  assert.equal(sent.length, 2, 'closing reads nothing');
}

// The titlebar indicator labels a session that turned the experiment on, a
// document the debugger holds, and a paused page; any other window asks
// nothing.
{
  const {create, context} = load(async () => { throw new Error('unused'); });
  const timers = [];
  const run = async () => { const pending = timers.splice(0); for (const fn of pending) fn(); await settle(); await settle(); };
  const make = (answers, live = true) => {
    const element = create('span', 'session-debugger');
    element.hidden = true;
    const asked = [];
    const indicator = context.RebDebuggerPause.indicator({element, live: () => live, visible: () => true,
      setTimer: fn => { timers.push(fn); return timers.length; }, clearTimer: () => {},
      fetch: async url => {
        asked.push(url);
        const next = url.startsWith('/api/session/context') ? answers.context : answers.states.shift();
        if (next instanceof Error) throw next;
        return {ok: true, status: 200, json: async () => next};
      }});
    return {element, asked, indicator};
  };
  const off = make({context: {capture_options: {native_debugger: false}}, states: []});
  await off.indicator.start();
  await settle();
  assert.equal(off.element.hidden, true, 'an experiment that is off shows nothing');
  assert.deepEqual(off.asked, ['/api/session/context'], 'and polls nothing');
  const stored = make({context: {capture_options: {native_debugger: true}}, states: []}, false);
  await stored.indicator.start();
  assert.deepEqual(stored.asked, [], 'a window that is not live asks nothing');

  const base = {availability: 'available', active_indication: null, document: null, paused: false};
  const on = make({context: {capture_options: {native_debugger: true}}, states: [
    base,
    {...base, active_indication: 'Debugger active (detectable)', document: {target_id: '22', frame: 'top'}},
    {...base, active_indication: 'Debugger active (detectable)', document: {target_id: '22', frame: 'top'}, paused: true},
    {...base, availability: 'unknown', reason: 'peer_not_answering', paused: null},
    {...base, active_indication: 'Debugger active (detectable)', document: {target_id: '22', frame: 'top'}, paused: true},
    new Error('backend gone')
  ]});
  await on.indicator.start();
  await settle();
  assert.equal(on.element.hidden, false);
  assert.equal(on.element.textContent, 'Pausing debugger on');
  assert.equal(on.asked[1], '/api/native-debugger?limit=1');
  await run();
  assert.equal(on.element.textContent, 'Debugger active (detectable)', 'the words the state carries');
  assert.equal(on.element.dataset.state, 'active');
  await run();
  assert.equal(on.element.textContent, 'Page paused (detectable)');
  assert.equal(on.element.dataset.state, 'paused');
  await run();
  assert.equal(on.element.textContent, 'Debugger not answering', 'never that nothing is paused');
  assert(on.element.title.includes('whether a page is paused is not known'));
  await run();
  assert.equal(on.element.textContent, 'Page paused (detectable)');
  await run();
  assert.equal(on.element.textContent, 'Page paused (detectable)', 'a failed read keeps the last state');
  assert.equal(on.element.dataset.stale, 'true');
  assert(on.element.title.includes('The last read failed'));
  on.indicator.stop();
}

// A session context that does not answer, because the backend is still
// starting or refused the read, is asked again on the indicator's schedule,
// and nothing is shown until it answers.
{
  const {create, context} = load(async () => { throw new Error('unused'); });
  const timers = new Map();
  let nextTimer = 0;
  const run = async () => { const pending = [...timers.values()]; timers.clear(); for (const fn of pending) fn(); await settle(); await settle(); };
  const element = create('span', 'session-debugger');
  element.hidden = true;
  const asked = [];
  const refused = Symbol('refused');
  const contexts = [new Error('backend still starting'), refused, {capture_options: {native_debugger: true}}];
  const indicator = context.RebDebuggerPause.indicator({element, live: () => true, visible: () => true,
    setTimer: fn => { timers.set(++nextTimer, fn); return nextTimer; }, clearTimer: id => timers.delete(id),
    fetch: async url => {
      asked.push(url);
      const next = url.startsWith('/api/session/context') ? contexts.shift()
        : {availability: 'available', active_indication: null, document: null, paused: false};
      if (next instanceof Error) throw next;
      if (next === refused) return {ok: false, status: 503, json: async () => ({error: 'starting'})};
      return {ok: true, status: 200, json: async () => next};
    }});
  await indicator.start();
  await settle();
  assert.equal(element.hidden, true, 'nothing is shown while the context has not answered');
  assert.deepEqual(asked, ['/api/session/context']);
  assert.equal(timers.size, 1, 'the context is asked again on the indicator schedule');
  await run();
  assert.equal(element.hidden, true, 'a refused read shows nothing either');
  assert.deepEqual(asked, ['/api/session/context', '/api/session/context']);
  await run();
  assert.equal(element.hidden, false, 'the label appears once the context answers');
  assert.equal(element.textContent, 'Pausing debugger on');
  assert.deepEqual(asked, ['/api/session/context', '/api/session/context', '/api/session/context', '/api/native-debugger?limit=1']);
  indicator.stop();
  await run();
  assert.equal(asked.length, 4, 'stopped, it asks nothing more');
}

// The active indication the state carries is what the interface shows, so a
// client reading HTTP or MCP sees the same words.
{
  const {panel, create} = load(async () => { throw new Error('unused'); });
  const body = create('div', 'body');
  sectionOf(panel, 'pause').render(body, {status: 'ready', document: paused({
    active_indication: 'Debugger active (detectable)',
    document: {target_id: '23', frame: 'child'}})});
  assert(body.textContent.includes('Debugger active (detectable)'));
  assert(body.textContent.includes('target 23, a same-process iframe'));
}

// The registry is the only way these sections exist, and the five are the
// ones this contract adds.
{
  const added = [];
  const registry = {addSection(section) { added.push(section); return () => {}; }};
  const {context} = load(async () => { throw new Error('unused'); });
  context.RebDebuggerPause.register(registry);
  assert.deepEqual(added.map(section => section.id), ['pause', 'breakpoints', 'call-stack', 'scope', 'watch']);
  assert.deepEqual(added.map(section => section.order), [50, 51, 52, 53, 54]);
  assert.equal(context.RebDebuggerPause.register({}), null, 'no registry, no sections');
}

// The sidebar's contract for a later section: every one of these is a
// pausing section, and the real registry refuses anything else.
{
  const added = [];
  const registry = {addSection(section) { added.push(section); return () => {}; }};
  const {context} = load(async () => { throw new Error('unused'); });
  context.RebDebuggerPause.register(registry);
  for (const section of added) {
    assert.equal(section.native, 'pausing', section.id);
    assert(section.order >= 50, section.id);
    assert(typeof section.render === 'function' && typeof section.release === 'function', section.id);
  }
  assert(!added.some(section => section.id === 'pausing'), 'pausing is the sidebar\'s own id');
}

// Nothing is operable unless the last read is good and a browser serves the
// debugger: every control is a form control with disabled set, which is what
// the sidebar's guard checks. No control is a link, a summary or anything
// else that cannot be disabled.
{
  const {panel, create} = load(async () => { throw new Error('nothing is sent while frozen'); });
  const frozen = [
    ['loading', null],
    ['disconnected', null],
    ['malformed', null],
    ['unavailable', null],
    ['ready', {...paused(), availability: 'unsupported', reason: 'browser_debugger_unsupported'}],
    ['loading', paused()],
    ['disconnected', paused()]
  ];
  for (const [status, document_] of frozen) {
    for (const id of ['pause', 'breakpoints', 'call-stack', 'scope', 'watch']) {
      const body = create('div', `${id}-${status}`);
      sectionOf(panel, id).render(body, {status, document: document_});
      const operable = body.all.slice(1).filter(node => ['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA'].includes(node.tagName));
      for (const node of operable) assert(node.disabled === true, `${id} ${status} ${node.textContent}`);
      const unreachable = body.all.slice(1).filter(node => ['A', 'SUMMARY', 'DETAILS'].includes(node.tagName) ||
        node.getAttribute?.('tabindex') !== null && node.getAttribute?.('tabindex') !== undefined ||
        node.getAttribute?.('role') !== null && node.getAttribute?.('role') !== undefined ||
        node.getAttribute?.('contenteditable') !== null && node.getAttribute?.('contenteditable') !== undefined);
      assert.equal(unreachable.length, 0, `${id} ${status} draws only controls that can be disabled`);
      if (!document_) {
        assert(body.textContent.length > 0, `${id} ${status} says why it has nothing`);
        assert(!body.textContent.includes('No breakpoint is set'), `${id} ${status} claims nothing about a document it has not read`);
      }
    }
  }
  // The Watch expression field is a control too: while the debugger is there
  // but the read is not ready, the form is drawn and every part of it is
  // disabled.
  const watch = create('div', 'watch-frozen');
  sectionOf(panel, 'watch').render(watch, {status: 'loading', document: paused()});
  const field = watch.all.slice(1).find(node => node.tagName === 'INPUT');
  assert(field && field.disabled === true, 'the watch expression field is disabled');
  // Unsupported draws no form at all: there is no document to evaluate on.
  const gone = create('div', 'watch-unsupported');
  sectionOf(panel, 'watch').render(gone, {status: 'ready',
    document: {...paused(), availability: 'unsupported', reason: 'peer_unavailable'}});
  assert.equal(gone.all.slice(1).filter(node => ['INPUT', 'BUTTON'].includes(node.tagName)).length, 0,
    'no watch form while the debugger is unsupported');
  assert(gone.textContent.includes('did not answer'));
}

// The shipped asset lists name the module, and app.js loads nothing of its own.
{
  const html = await read('apps/research-ui/index.html');
  assert(html.includes('debugger_pause.js'), 'index.html serves the module');
  const assets = await read('apps/origin-trace-backend/src/app.rs');
  assert(assets.includes('"debugger_pause.js"'), 'UI_ASSETS serves the module');
}

console.log('PASS debugger pause UI: sections, controls, bounded text values and refusals');
