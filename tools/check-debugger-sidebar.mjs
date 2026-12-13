#!/usr/bin/env node
// Sources debugger sidebar behavior (apps/research-ui/debugger_sidebar.js).
// Each case loads the shipped script into a fresh linkedom document with real
// timers, a stub backend that holds an event store of byte-addressed records,
// and stub Traffic and Console globals. Not rendered QA: layout, focus and
// WebKit behavior are test31 in tools/origin-trace-rendered-ui.
// An optional argument names another copy of the script (its stylesheet is
// read from beside it), and REB_DEBUGGER_CASE runs only the cases whose name
// contains it, so a case can be shown to fail without its fix:
//   REB_DEBUGGER_CASE=stored node tools/check-debugger-sidebar.mjs old/debugger_sidebar.js
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
//
// The command line, the stub backend and the helpers live in
// debugger-sidebar-check/harness.mjs. The case modules beside it run one at a
// time in the order imported below.
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {POLL, check, chooseKind, click, createStore, event, key, mount, pollSeconds, record, results, root, settle, until} from './debugger-sidebar-check/harness.mjs';

await import('./debugger-sidebar-check/reads-and-requests.mjs');
await import('./debugger-sidebar-check/threads-and-sections.mjs');
await import('./debugger-sidebar-check/kept-place-and-cancelling.mjs');

// Round 3 helpers: a section that hands back the view, and the holes in the
// sequence of the rows the list holds (each record is the next sequence down).
const probe = ui => {
  let seen = null;
  ui.context.RebDebuggerSidebar.addSection({id: 'probe', title: 'Probe', order: 90, render(body, view) { seen = view; body.textContent = 'probe'; }});
  return () => seen;
};
const holes = view => {
  const sequences = [...(view.observations.list?.records ?? view.observations.head)].map(record => Number(record.sequence_number));
  return sequences.flatMap((sequence, index) => index && sequences[index - 1] - sequence !== 1 ? [`${sequences[index - 1]} to ${sequence}`] : []);
};

// Round 3, 1. Show older records continues exactly the rows it was asked
// from, whether a read answers or the researcher returns to the top meanwhile.
await check('a read answering during Show older leaves no hole', async () => {
  const store = createStore(300);
  let holding = false;
  const ui = mount({store, hold: url => holding && url.includes('before=')});
  const view = probe(ui);
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
  holding = true;
  click(ui, ui.sidebar.querySelector('.debugger-older'));
  const older = () => ui.reads().find(entry => entry.url.includes('before=') && entry.release);
  await until(() => older(), 'the older read, held');
  holding = false;
  store.add(60);
  await until(() => view().observations.query.store_end === String(store.storeEnd()), 'a read answers meanwhile', 3 * POLL);
  older().release();
  await until(() => !view().observations.loadingOlder, 'the older page');
  assert.deepEqual(holes(view()), [], 'no records are missing between the newest rows and the older page');
  assert.equal(view().observations.list.records.length, 360 - 44, 'records 360 to 45');
  ui.close();
});

await check('returning to the top during Show older leaves no hole', async () => {
  const store = createStore(300);
  let holding = false;
  const ui = mount({store, hold: url => holding && url.includes('before=')});
  const view = probe(ui);
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
  const list = ui.sidebar.querySelector('#debugger-observations');
  list.scrollTop = 44 * 20;
  list.dispatchEvent(event(ui, 'scroll'));
  store.add(40);
  await until(() => view().observations.list?.records.length === 168, 'new records join the kept rows', 3 * POLL);
  holding = true;
  click(ui, ui.sidebar.querySelector('.debugger-older'));
  const older = () => ui.reads().find(entry => entry.url.includes('before=') && entry.release);
  await until(() => older(), 'the older read, held');
  holding = false;
  list.scrollTop = 0;
  list.dispatchEvent(event(ui, 'scroll'));
  await settle();
  older().release();
  await sleep(200);
  assert.deepEqual(holes(view()), [], 'no records are missing');
  ui.close();
});

// Round 4, 1. A Show older read that fails, or is cut short by leaving
// Sources, added no page, so the rows follow the newest page as before.
await check('a Show older read that adds no page leaves the rows following the newest', async () => {
  for (const how of ['fails', 'is cut short by leaving Sources']) {
    const store = createStore(300);
    let failing = false, holding = false;
    const ui = mount({store, failing: url => failing && url.includes('before='), hold: url => holding && url.includes('before=')});
    const view = probe(ui);
    ui.open();
    await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
    if (how === 'fails') failing = true; else holding = true;
    click(ui, ui.sidebar.querySelector('.debugger-older'));
    if (how === 'fails') await until(() => view().observations.olderError, 'the older read fails');
    else {
      await until(() => ui.reads().some(entry => entry.url.includes('before=') && entry.release), 'the older read, held');
      const screen = ui.document.querySelector('#screen-sources');
      screen.hidden = true;
      await settle();
      screen.hidden = false;
    }
    failing = false; holding = false;
    store.add(400);
    await until(() => ui.rows('#debugger-observations')[0]?.dataset.key === '1:42:700', `${how}: the newest records`, 3 * POLL);
    assert.equal(ui.sidebar.querySelector('.debugger-observation-pinned').hidden, true, `${how}: no place is claimed as kept`);
    ui.close();
  }
});

// Round 4, 5. The read a Watch action asks for does nothing from a render.
await check('a read asked for from a render starts none', async () => {
  const ui = mount({store: createStore(2)});
  let renders = 0;
  ui.context.RebDebuggerSidebar.addSection({id: 'eager-action', title: 'Eager', order: 60, render(body, view) {
    body.textContent = 'eager';
    renders += 1;
    if (renders < 300) view.readAfterAction();
  }});
  ui.open();
  await sleep(POLL - 400);
  assert.equal(ui.reads().length, 1, `one read, not one per render (${renders} renders)`);
  ui.close();
});

// Round 3, 2. Choosing another record, the kind filter or leaving Sources
// cancels a Traffic lookup, and a cancelled lookup never switches screens.
await check('moving on in the sidebar cancels a Traffic lookup', async () => {
  const calls = [];
  let holding = true;
  const indexRow = {id: 'S1:R42:77', method: 'POST', path: '/collect'};
  const store = createStore(0);
  store.records.push(record(0, {type: 'request_watch_match', request_id: '77', detail: {rule: 0, method_matched: true}}));
  store.records.push(record(1));
  const state = {requests: [], sessionMode: 'live', inspectorTab: 'general', trafficIndex: {row: () => null}};
  const ui = mount({store, hold: url => holding && url.startsWith('/api/requests'), globals: {state,
    showScreen: name => calls.push(['screen', name]), setConsoleTrafficView: () => {}, renderInspector: () => {},
    selectTrafficRow: id => calls.push(['select', id]), loadTrafficRequest: row => calls.push(['load', row.id]),
    trafficIndexRequest: (row, origin) => ({id: row.id, origin, indexRow: row}),
    __requests: parameters => parameters.has('locate') ? {format: 'reb-request-index-v2', requests: [], located: {'S1:R42:77': 2400}}
      : {format: 'reb-request-index-v2', requests: [indexRow]}}});
  const lookups = () => ui.requests.filter(entry => entry.url.startsWith('/api/requests'));
  const row = key => ui.rows('#debugger-observations').find(item => item.dataset.key === key);
  const startLookup = async count => {
    click(ui, row('1:42:1'));
    await settle();
    click(ui, ui.sidebar.querySelector('.debugger-open-request'));
    await until(() => lookups()[count - 1]?.release, `lookup ${count}, held`);
    return lookups()[count - 1];
  };
  ui.open();
  await until(() => ui.rows('#debugger-observations').length === 2, 'rows');
  const first = await startLookup(1);
  click(ui, row('1:42:2'));
  await settle();
  assert.equal(first.signal.aborted, true, 'choosing another record cancels the lookup');
  const second = await startLookup(2);
  chooseKind(ui, 'timer_observation');
  await settle();
  assert.equal(second.signal.aborted, true, 'the kind filter cancels the lookup');
  chooseKind(ui, 'all');
  await until(() => ui.rows('#debugger-observations').length === 2, 'all records again');
  const third = await startLookup(3);
  const screen = ui.document.querySelector('#screen-sources');
  screen.hidden = true;
  await settle();
  screen.hidden = false;
  await settle();
  holding = false;
  for (const entry of [first, second, third]) entry.release();
  await sleep(200);
  assert.deepEqual(calls, [], 'no cancelled lookup, nor one begun before leaving Sources, switches screens');
  ui.close();
});

// Round 3, 3. A selection carried into a Threads scope keeps its place.
await check('a selection carried into a thread scope keeps its place', async () => {
  const store = createStore(200);
  const ui = mount({store});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
  const list = ui.sidebar.querySelector('#debugger-observations');
  list.scrollTop = 44 * 110;
  list.dispatchEvent(event(ui, 'scroll'));
  click(ui, ui.rows('#debugger-observations').find(item => item.dataset.key === '1:42:81'));
  await settle();
  click(ui, ui.rows('#debugger-threads').find(item => item.dataset.key === 'F:1:42:200'));
  await until(() => /in frame 200/.test(ui.text('.debugger-observation-notes')), 'the scoped read');
  assert.equal(list.querySelector('[aria-selected="true"]')?.dataset.key, '1:42:81', 'the record stays selected in the scope');
  store.add(10);
  await until(() => Number(ui.rows('#debugger-observations')[0]?.getAttribute('aria-setsize')) === 138, 'the next read adds to the kept rows', 2 * POLL + 1500);
  assert.equal(list.querySelector('[aria-selected="true"]')?.dataset.key, '1:42:81', 'the selection stays in the list');
  assert.doesNotMatch(ui.text('.debugger-detail'), /no longer in the list/);
  ui.close();
});

// Round 3, 4. Arming reads the confirmed set at once, not at the next poll.
await check('arming reads the confirmed set at once', async () => {
  const live = {session_id: '5', target_id: '22', label: 'top #22'};
  const store = createStore(1);
  const ui = mount({store, globals: {RebNativeConsole: {liveDocument: () => live, watch: async rules => {
    store.watch = rules ? {state: 'armed', armed: {session_id: '5', target_id: '22', rules}} : {state: 'none', armed: null};
    return {status: 'ok'};
  }}}});
  const section = () => ui.text('[data-debugger-section="watch-rules"] .debugger-section-body');
  ui.open();
  await until(() => ui.sidebar.querySelector('.debugger-watch-form'), 'the form');
  // Slow reads stretch the poll to 6 seconds or more; arming just after one read ends.
  store.delay = 1500;
  await until(() => pollSeconds(ui) >= 6, 'an interval of at least 6 seconds', 4 * POLL);
  const form = ui.sidebar.querySelector('.debugger-watch-form');
  form.querySelector('textarea').value = '/collect';
  form.dispatchEvent(event(ui, 'submit'));
  await until(() => /Armed on document 22/.test(section()), 'the outcome');
  assert.doesNotMatch(section(), /The renderer confirmed the set below/, 'before its read answers, the outcome does not point at a set not shown');
  await until(() => /Armed on Console document 22/.test(section()), 'the confirmed set, well before the next poll', 4000);
  assert.match(section(), /Armed on document 22\. The renderer confirmed the set below\./);
  // Clearing: until its read answers, the outcome does not stand as final
  // beside the set that was armed.
  click(ui, [...ui.sidebar.querySelectorAll('.debugger-watch-form button')].find(button => button.textContent === 'Clear rules'));
  await until(() => /Cleared on document 22/.test(section()), 'the clear outcome');
  assert.match(section(), /Armed on Console document 22/, 'the read of the cleared set is still out');
  assert.match(section(), /Cleared on document 22\. Reading the set that is left/);
  await until(() => /No rules armed/.test(section()), 'the cleared set', 4000);
  assert.match(section(), /Cleared on document 22\.$|Cleared on document 22\.(?! Reading)/);
  ui.close();
});

// Round 3, 5. Reopened with nothing selected, the list shows the newest records.
await check('reopening shows the newest records, not kept ones', async () => {
  const store = createStore(200);
  const ui = mount({store});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
  click(ui, ui.rows('#debugger-observations')[0]);
  await settle();
  ui.close();
  store.add(500);
  const reads = ui.reads().length;
  ui.open();
  await until(() => ui.reads().length > reads && ui.rows('#debugger-observations')[0]?.dataset.key === '1:42:700', 'the newest records', 4000);
  assert.equal(ui.sidebar.querySelector('.debugger-observation-pinned').hidden, true, 'no place is claimed as kept');
  assert.equal(ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]'), null);
  ui.close();
});

// Round 3, 7. A read while the Console holds the session judges no outcome.
await check('a busy read leaves the arm outcome', async () => {
  const live = {session_id: '5', target_id: '22', label: 'top #22'};
  const store = createStore(1);
  const ui = mount({store, globals: {RebNativeConsole: {liveDocument: () => live, watch: async rules => {
    store.watch = rules ? {state: 'armed', armed: {session_id: '5', target_id: '22', rules}} : {state: 'none', armed: null};
    return {status: 'ok'};
  }}}});
  const section = () => ui.text('[data-debugger-section="watch-rules"] .debugger-section-body');
  ui.open();
  await until(() => ui.sidebar.querySelector('.debugger-watch-form'), 'the form');
  const form = ui.sidebar.querySelector('.debugger-watch-form');
  form.querySelector('textarea').value = '/collect';
  form.dispatchEvent(event(ui, 'submit'));
  await until(() => /Armed on Console document 22/.test(section()), 'the armed set', 2 * POLL + 1000);
  const armed = store.watch;
  store.watch = {state: 'busy', armed: null};
  await until(() => /A Console action holds the session/.test(section()), 'a busy read', 2 * POLL + 1000);
  assert.match(section(), /Armed on document 22/, 'a busy read does not end the outcome');
  assert.doesNotMatch(section(), /The renderer confirmed the set below/, 'while busy, the outcome does not point at a set not shown');
  store.watch = armed;
  await until(() => /Armed on Console document 22/.test(section()), 'armed again', 2 * POLL + 1000);
  assert.match(section(), /Armed on document 22\. The renderer confirmed the set below\./);
  ui.close();
});

// Traffic's watched request opens its observation: the kind is listed and the
// record chosen once a read holds it, or the list says that read lacks it.
await check('showObservation chooses the record Traffic names', async () => {
  const store = createStore(6);
  const matched = {type: 'request_watch_match', request_id: '5100', detail: {rule: 0, method_matched: true}};
  store.add(1, matched);
  store.add(4);
  const ui = mount({store});
  // linkedom keeps no focus, so the focus calls are what is checked; WebKit focus is test33's.
  const focused = [];
  ui.window.Element.prototype.focus = function focus() { focused.push(this.id); };
  const target = {...store.records[6]};
  assert.equal(ui.context.RebDebuggerSidebar.showObservation(target), true);
  assert.equal(ui.sidebar.hidden, false, 'it opens the sidebar');
  const list = () => ui.sidebar.querySelector('#debugger-observations');
  await until(() => list()?.querySelector('[aria-selected="true"]'), 'the record is chosen');
  assert(ui.reads().every(entry => new URL(entry.url, 'http://local').searchParams.get('type') === 'request_watch_match'), 'its kind is read');
  assert.equal(list().querySelector('[aria-selected="true"]').dataset.key, '1:42:7');
  assert.match(ui.text('.debugger-detail'), /sequence 7/);
  assert(focused.includes('debugger-observations'), 'focus moves to the list it chose in');
  const listAt = ui.reveals.lastIndexOf('debugger-list');
  assert(listAt >= 0 && ui.reveals.indexOf('debugger-list-row', listAt) > listAt, `the chosen row is brought into view after its list: ${ui.reveals}`);
  // An arrow that leaves the one row active chooses nothing new: the pane
  // stays as the reveal left it, the row whole above its details.
  const revealed = ui.reveals.length;
  key(ui, list(), 'ArrowDown');
  await sleep(250);
  await settle();
  assert.equal(ui.reveals.length, revealed, `an arrow on the chosen row scrolls nothing: ${ui.reveals.slice(revealed)}`);
  assert.equal(list().querySelector('[aria-selected="true"]').dataset.key, '1:42:7');
  assert.equal(ui.context.RebDebuggerSidebar.showObservation({...target, sequence_number: '999'}), true);
  await until(() => /Observation #999 of renderer 42 is not among these requests\. Show older records reads older ones, and it is chosen once read\./.test(ui.text('.debugger-observation-notes')), 'an absent record is named');
  assert.equal(ui.context.RebDebuggerSidebar.showObservation({...target, type: 'gap'}), false, 'only an observation kind');
  // A kind the researcher picks before the read answers drops the request.
  store.delay = 200;
  ui.context.RebDebuggerSidebar.showObservation(target);
  chooseKind(ui, 'timer_observation');
  await until(() => ui.text('.debugger-observation-state') === '' && ui.rows('#debugger-observations').length > 0 &&
    ui.rows('#debugger-observations').every(row => row.dataset.kind === 'timer_observation'), 'the picked kind is read');
  await settle();
  assert.doesNotMatch(ui.text('.debugger-observation-notes'), /Observation #7/, 'an abandoned request names nothing');
  assert.equal(list().querySelector('[aria-selected="true"]'), null, 'and chooses nothing');
  store.delay = 0;
  ui.close();
});

// What a watch rule cannot see is said where rules are armed and where they stand armed.
await check('watch rules state what they cannot observe', async () => {
  const store = createStore(1);
  store.watch = {state: 'armed', armed: {session_id: '5', target_id: '22', rules: {requests: [{url_contains: '/api/x'}]}}};
  const ui = mount({store, globals: {RebNativeConsole: {liveDocument: () => ({session_id: '5', target_id: '22', label: 'top #22'}), watch: async () => ({status: 'ok'})}}});
  ui.open();
  await until(() => ui.sidebar.querySelector('.debugger-watch-limits'), 'the arming form');
  const limits = ui.text('.debugger-watch-limits');
  for (const said of [/^Main thread of armed documents only/, /never workers or other documents/, /Navigation clears these rules/, /not ones already open\.$/]) assert.match(limits, said);
  // The armed set's heading says it in a few words, and in full in its tooltip.
  assert.equal(ui.text('.debugger-watch-head .debugger-watch-limit'), 'main thread only · navigation clears');
  assert.match(ui.sidebar.querySelector('.debugger-watch-head').title, /Only its main thread is observed/);
  ui.close();
});

// Review round 1: moving on cancels a pending showObservation, as it cancels a
// Traffic lookup: another row, closing, leaving Sources or a thread pick made
// before the read answers leaves that choice, and focus, where it is.
await check('moving on cancels a pending showObservation', async () => {
  for (const how of ['another row', 'closing', 'leaving Sources', 'a thread', 'Show newest', 'a replaced store']) {
    const store = createStore(6);
    store.add(1, {type: 'request_watch_match', request_id: '5100', detail: {rule: 0, method_matched: true}});
    store.add(4);
    let holding = false;
    const ui = mount({store, hold: url => holding && url.includes('type=request_watch_match')});
    const focused = [];
    ui.window.Element.prototype.focus = function focus() { focused.push(this.id); };
    ui.open();
    await until(() => ui.rows('#debugger-observations')[0]?.getAttribute('aria-setsize') === '11', `${how}: rows`);
    holding = true;
    ui.context.RebDebuggerSidebar.showObservation({...store.records[6]});
    const held = () => ui.reads().find(entry => entry.url.includes('type=request_watch_match') && entry.release);
    await until(() => held(), `${how}: the read, held`);
    const screen = ui.document.querySelector('#screen-sources');
    if (how === 'another row') click(ui, ui.rows('#debugger-observations').find(row => row.dataset.key === '1:42:8'));
    else if (how === 'closing') ui.close();
    else if (how === 'leaving Sources') { screen.hidden = true; await settle(); }
    else if (how === 'a thread') click(ui, ui.rows('#debugger-threads').find(row => row.dataset.key === 'F:1:42:200'));
    else if (how === 'Show newest') click(ui, ui.sidebar.querySelector('.debugger-show-newest'));
    // A shorter store: cleared or replaced, though it still holds the record.
    else store.records = store.records.slice(0, 8);
    await settle();
    const before = focused.length;
    holding = false;
    // Every read held so far, including one the choice itself started.
    for (const entry of ui.reads().filter(entry => entry.release)) entry.release();
    if (how === 'closing') ui.open();
    if (how === 'leaving Sources') screen.hidden = false;
    await until(() => ui.rows('#debugger-observations').length > 0, `${how}: rows again`);
    await sleep(POLL + 500);
    const chosen = ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]')?.dataset.key ?? null;
    assert.notEqual(chosen, '1:42:7', `${how}: the abandoned record is not chosen`);
    assert(!focused.slice(before).includes('debugger-observations'), `${how}: focus does not jump to the list`);
    if (how === 'another row') assert.match(ui.text('.debugger-detail'), /sequence 8/, 'the row chosen instead stays chosen');
    assert.doesNotMatch(ui.text('.debugger-observation-notes'), /Observation #7/, `${how}: nothing names the abandoned record`);
    ui.close();
  }
});

// A control the researcher picks before the read answers keeps focus: the
// record is still chosen, and focus moves only when it is where it was.
await check('showObservation leaves focus on a control picked meanwhile', async () => {
  for (const picked of ['a file in the tree', 'the Watch form', 'nothing']) {
    const store = createStore(6);
    store.add(1, {type: 'request_watch_match', request_id: '5100', detail: {rule: 0, method_matched: true}});
    let holding = true;
    const ui = mount({store, hold: url => holding && url.includes('type=request_watch_match'),
      globals: {RebNativeConsole: {liveDocument: () => ({session_id: '5', target_id: '22', label: 'top #22'}), watch: async () => ({status: 'ok'})}}});
    let active = ui.document.body;
    Object.defineProperty(ui.document, 'activeElement', {configurable: true, get: () => active});
    const focused = [];
    ui.window.Element.prototype.focus = function focus() { focused.push(this.id); active = this; };
    ui.open();
    await until(() => ui.sidebar.querySelector('.debugger-watch-form'), `${picked}: the sidebar`);
    ui.context.RebDebuggerSidebar.showObservation({...store.records[6]});
    await until(() => ui.reads().some(entry => entry.url.includes('type=request_watch_match') && entry.release), `${picked}: the read, held`);
    if (picked === 'a file in the tree') active = ui.document.querySelector('#source-tree');
    else if (picked === 'the Watch form') active = ui.sidebar.querySelector('.debugger-watch-form textarea');
    const before = focused.length;
    holding = false;
    for (const entry of ui.reads().filter(entry => entry.release)) entry.release();
    await until(() => ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]')?.dataset.key === '1:42:7', `${picked}: still chosen`);
    const moved = focused.slice(before).includes('debugger-observations');
    assert.equal(moved, picked === 'nothing', `${picked}: focus ${moved ? 'moved' : 'stayed'}`);
    ui.close();
  }
});

// A record older than the newest page stays asked for: Show older records
// reads its page, and it is chosen then, with the note gone.
await check('showObservation waits for Show older to reach its record', async () => {
  const store = createStore(0);
  store.add(201, {type: 'request_watch_match', request_id: '5100', detail: {rule: 0, method_matched: true}});
  const ui = mount({store});
  const target = {...store.records[0]};
  ui.context.RebDebuggerSidebar.showObservation(target);
  await until(() => /Observation #1 of renderer 42 is not among these requests/.test(ui.text('.debugger-observation-notes')), 'the absent record is named');
  assert.equal(ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]'), null);
  click(ui, ui.sidebar.querySelector('.debugger-older'));
  await until(() => ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]')?.dataset.key === '1:42:1', 'chosen once its page is read');
  assert.doesNotMatch(ui.text('.debugger-observation-notes'), /is not among these/, 'the note goes once the rows hold it');
  ui.close();
});

// Loss and gap flags group their counts in the locale the status bar and its
// chips use (75,511 in English), in the flag and in its description.
await check('loss and gap flags group their counts', async () => {
  const chips = createRequire(import.meta.url)(join(root, 'apps/research-ui/evidence_chips.js'));
  const store = createStore(3);
  const answer = store.answer;
  store.answer = parameters => ({...answer(parameters), observations_malformed: 75511});
  const ui = mount({store, globals: {RebEvidenceChips: chips, shownSequenceGaps: () => 1234567n}});
  ui.open();
  await until(() => /malformed/.test(ui.text('.debugger-observation-notes')), 'the loss flags');
  const flags = [...ui.sidebar.querySelectorAll('.debugger-observation-notes .debugger-flag')];
  const malformed = flags.find(flag => /malformed/.test(flag.textContent));
  const gaps = flags.find(flag => /sequence gaps/.test(flag.textContent));
  assert.match(malformed.textContent, new RegExp(`^${chips.formatCount(75511)} malformed, not shown\\. ${chips.formatCount(75511)} records in these reads were malformed`));
  assert.match(gaps.textContent, new RegExp(`^${chips.formatCount(1234567n)} sequence gaps\\. ${chips.formatCount(1234567n)} sequence-gap IDs in the retained window`));
  assert.equal(malformed.title, `${chips.formatCount(75511)} records in these reads were malformed and are not shown.`);
  if (new Intl.NumberFormat().resolvedOptions().locale.startsWith('en')) assert.match(gaps.title, /^1,234,567 sequence-gap IDs/);
  ui.close();
});

// The compact states: the kind menu names each kind's count from the index,
// a row's time reads from its session's first record with the exact time in
// its tooltip, and with nothing armed and no live Console one line offers it.
await check('kind counts, session times and the Open Console empty state', async () => {
  const store = createStore(3);
  store.observed = [{session_id: '1', process_id: 42, frame_id: '200', last_sequence: '3', records: 3, kinds: {timer_observation: 3}}];
  store.origins = [{session_id: '1', monotonic_time_ns: '0'}];
  let opened = 0;
  const ui = mount({store, globals: {RebNativeConsole: {liveDocument: () => null, open: () => { opened += 1; }}}});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length === 3, 'rows');
  const menu = () => [...ui.sidebar.querySelectorAll('.debugger-kind-select option')].map(option => option.textContent);
  assert.deepEqual(menu(), ['All kinds · 3', 'Requests · 0', 'Listeners · 0', 'Timers · 3', 'CSP · 0', 'Exceptions · 0', 'DOM · 0']);
  assert.equal(ui.text('[data-debugger-section="observations"] .debugger-section-count'), '3');
  const row = ui.rows('#debugger-observations')[0];
  assert.equal(row.querySelector('.debugger-row-time').textContent, '+0:01.000', 'the newest record, 1 s into its session');
  assert.equal(row.querySelector('.debugger-row-ids').textContent.trim(), 'P42 F200 #3');
  assert.match(row.title, /\n1\.000000 s monotonic\n/, 'the exact time is in the tooltip');
  // While the index catches up a count is a lower bound.
  store.threadsCoverage = {scope: 'bounded_range', complete: false, scan_start: '0', scan_end: '100', store_end: '300'};
  await until(() => menu()[0] === 'All kinds · 3+', 'a partial count');
  // A session the index has not folded yet keeps the exact time.
  store.origins = [];
  await until(() => ui.rows('#debugger-observations')[0]?.querySelector('.debugger-row-time').textContent === '1.000000 s', 'the exact time without an origin');
  // Nothing armed, no live Console: one line, and the way to connect.
  const empty = ui.sidebar.querySelector('.debugger-empty-row');
  assert.equal(empty.querySelector('.debugger-empty-text').textContent, 'No rules armed');
  const open = empty.querySelector('.debugger-open-console');
  assert.equal(open.textContent, 'Open Console');
  click(ui, open);
  assert.equal(opened, 1, 'Open Console opens the Console');
  ui.close();
  // A Console that cannot be opened from here gets no button.
  const bare = mount({store: createStore(1), globals: {RebNativeConsole: {liveDocument: () => null}}});
  bare.open();
  await until(() => bare.sidebar.querySelector('.debugger-empty-row'), 'the empty state');
  assert.equal(bare.sidebar.querySelector('.debugger-open-console'), null);
  bare.close();
});

console.log(`PASS debugger sidebar: ${results.length} cases with real timers (offline DOM model; no rendered layout claimed)`);
for (const name of results) console.log(`  ${name}`);
