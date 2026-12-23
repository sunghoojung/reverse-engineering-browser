// Cases 9 to 13 of the debugger sidebar check: thread details and what the
// event index covered, the Pausing statement, registry sections, the
// Observations list height, and a closed or hidden sidebar staying idle.
import assert from 'node:assert/strict';
import {setTimeout as sleep} from 'node:timers/promises';
import {POLL, check, click, createStore, css, event, key, mount, settle, until} from './harness.mjs';

// 9. The selected thread's origin, frame and process are shown in full.
await check('selected thread details show every field', async () => {
  const store = createStore(1);
  const origin = `https://${'very-long-subdomain.'.repeat(8)}example.test:8443`;
  store.frames = [{target_id: '22', label: 'top #22', origin, frame: 'child', out_of_process: true}];
  const ui = mount({store});
  ui.open();
  await until(() => ui.rows('#debugger-threads').length > 0, 'thread rows');
  const row = ui.rows('#debugger-threads').find(item => item.dataset.key === 'D:22');
  assert.equal(row.querySelector('.debugger-row-main').textContent, origin, 'the origin has the first line');
  click(ui, row);
  await settle();
  const detail = ui.sidebar.querySelector('.debugger-thread-detail');
  assert(detail, 'the selected thread has details');
  for (const value of [origin, 'child · document 22', 'own renderer (site isolation)', 'Out-of-process frame']) {
    assert([...detail.querySelectorAll('dd')].some(dd => dd.textContent === value), `details show ${value}`);
  }
  // A double-click is one choice, not three toggles.
  const reads = ui.reads().length;
  const frame = ui.rows('#debugger-threads').find(item => item.dataset.key === 'F:1:42:200');
  click(ui, frame, 1);
  click(ui, ui.rows('#debugger-threads').find(item => item.dataset.key === 'F:1:42:200'), 2);
  ui.rows('#debugger-threads').find(item => item.dataset.key === 'F:1:42:200').dispatchEvent(event(ui, 'dblclick', {detail: 2}));
  await settle();
  assert.equal(ui.reads().length, reads + 1, 'a double-click selects once');
  assert.equal(ui.sidebar.querySelector('#debugger-threads [aria-selected="true"]')?.dataset.key, 'F:1:42:200');
  // Keyboard: arrows move, Enter chooses.
  const list = ui.sidebar.querySelector('#debugger-threads');
  key(ui, list, 'Home');
  key(ui, list, 'Enter');
  await settle();
  assert.equal(ui.sidebar.querySelector('#debugger-threads [aria-selected="true"]')?.dataset.key, 'D:22', 'Home and Enter choose the first thread');
  ui.close();
});

// A 20-digit identifier would leave the name "Servic…": the row shows its end,
// the tooltip and the details all of it.
await check('a long identifier leaves room for the thread name', async () => {
  const store = createStore(1);
  store.observed = [{session_id: '1', process_id: 81527, frame_id: '3641052457852025084', last_sequence: '9', records: 9}];
  const ui = mount({store, globals: {sourceTreeDocumentArtifact: () => true, sourceTreeUrl: () => ({identity: ['url'], origin: 'http://a.test'}),
    state: {sessionMode: 'live', artifacts: [{session_id: '1', frame_id: '3641052457852025084', url: 'http://a.test/'}]}}});
  ui.open();
  await until(() => ui.rows('#debugger-threads').length > 1, 'thread rows');
  const row = ui.rows('#debugger-threads').find(item => item.dataset.key.startsWith('F:'));
  assert.equal(row.querySelector('.debugger-row-main').textContent, 'http://a.test');
  assert.equal(row.querySelector('.debugger-thread-ids').textContent, 'F…025084 P81527');
  assert.match(row.title, /frame 3641052457852025084/);
  ui.close();
});

// The thread listing says what the event index covered.
await check('the thread listing says what the event index covered', async () => {
  const store = createStore(1);
  const ui = mount({store});
  ui.open();
  const foot = () => ui.sidebar.querySelector('.debugger-thread-foot');
  // The whole store indexed: the Console's state, and nothing about coverage.
  await until(() => foot()?.textContent === 'Console idle', 'the Console state');
  assert.equal(foot().querySelector('.debugger-flag'), null, 'no coverage flag once the index covers the store');
  store.threadsCoverage = {scope: 'bounded_range', complete: false, scan_start: '0', scan_end: String(3 * 1024 * 1024), store_end: String(8 * 1024 * 1024)};
  await until(() => foot().querySelector('.debugger-flag'), 'the catching-up flag');
  const flag = foot().querySelector('.debugger-flag');
  assert.match(flag.textContent, /^Indexed 3\.0 MiB of 8\.0 MiB\. /);
  assert.equal(flag.title, 'Workers and observed frames cover the event store\'s indexed part while its index catches up.');
  assert(!/newest|2,048|64 MiB/.test(foot().textContent), `no window is named: ${foot().textContent}`);
  ui.close();
});

// 10. The Pausing statement depends on the pausing sections registered.
await check('pausing statement names registered pausing sections', async () => {
  const store = createStore(0);
  store.availability = 'available';
  const ui = mount({store});
  ui.open();
  const statement = () => ui.text('[data-debugger-native="availability"]');
  await until(() => statement(), 'the statement');
  assert.match(statement(), /but this sidebar has no controls for it yet\.$/);
  // The head says the session can pause once the experiment answers.
  assert.equal(ui.text('.debugger-sidebar-mode'), 'Pausing debugger on');
  const remove = ui.context.RebDebuggerSidebar.addSection({id: 'breakpoints', title: 'Breakpoints', order: 45, native: 'pausing', render(body) { body.textContent = 'list'; }});
  await settle();
  assert.match(statement(), /^Available\. This session turned on the pausing debugger experiment; its controls are in the Breakpoints section\.$/);
  const more = ['call-stack', 'scope'].map((id, index) => ui.context.RebDebuggerSidebar.addSection({id, title: ['Call stack', 'Scope'][index],
    order: 46 + index, native: 'pausing', render(body) { body.textContent = 'list'; }}));
  await settle();
  assert.match(statement(), /its controls are in the Breakpoints, Call stack and Scope sections\.$/, 'the names read as a list');
  for (const removal of [remove, ...more]) removal();
  await settle();
  assert.match(statement(), /no controls for it yet/);
  // Off is the default, and the head goes back to observing only.
  store.availability = 'unsupported';
  await until(() => /^Off\./.test(statement()), 'the experiment-off statement');
  assert.match(statement(), /^Off\. This session did not turn on the pausing debugger experiment, so nothing is attached or paused\./);
  assert.equal(ui.text('.debugger-sidebar-mode'), 'Observes, never pauses');
  ui.close();
});

// 11. A section that refreshes from render does not read back to back, and a
// throwing summary leaves its body.
await check('registry sections cannot loop reads or blank themselves', async () => {
  const ui = mount({store: createStore(2)});
  ui.context.RebDebuggerSidebar.addSection({id: 'eager', title: 'Eager', order: 50, render(body, view) { body.textContent = 'eager body'; view.refresh(); }});
  ui.context.RebDebuggerSidebar.addSection({id: 'broken', title: 'Broken', order: 60, summary() { throw new Error('bad count'); }, render(body) { body.textContent = 'still here'; }});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length === 2, 'rows');
  await sleep(POLL / 2);
  assert.equal(ui.reads().length, 1, 'refresh during render reads nothing more');
  assert.equal(ui.text('[data-debugger-section="broken"] .debugger-section-body'), 'still here', 'a throwing summary leaves the body');
  assert(ui.errors.some(text => text.includes('bad count')), 'the failure is logged');
  ui.close();
});

// 13. The Observations list is sized by its rows up to a cap, not fixed.
await check('observations list height follows its rows', async () => {
  const rule = /\.debugger-observations \.debugger-list\s*\{([^}]*)\}/.exec(css)?.[1] ?? '';
  assert.doesNotMatch(rule, /(?:^|;)\s*height\s*:/, 'no fixed height');
  assert.match(rule, /max-height\s*:\s*clamp\(/, 'a capped height');
});

// Closed and hidden sidebars make no requests and run no timers.
await check('closed or hidden sidebar stays idle', async () => {
  const ui = mount({store: createStore(4096)});
  await sleep(POLL + 200);
  assert.equal(ui.requests.length, 0, 'never opened, never read');
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'rows');
  // Every record loaded, and still only the rows near the view mount.
  const size = () => Number(ui.rows('#debugger-observations')[0].getAttribute('aria-setsize'));
  for (let page = 1; size() < 4096; page += 1) {
    assert(page < 40, 'older pages load');
    click(ui, ui.sidebar.querySelector('.debugger-older'));
    const target = Math.min(4096, 128 * (page + 1));
    await until(() => size() === target, `page ${page}`);
  }
  const mounted = ui.rows('#debugger-observations').length;
  assert(mounted >= 6 && mounted <= 12, `6 to 12 of 4,096 rows mount: ${mounted}`);
  assert.equal(ui.sidebar.querySelector('.debugger-older').hidden, true, 'a full list offers no older page');
  ui.document.querySelector('#screen-sources').hidden = true;
  await settle();
  const hidden = ui.requests.length;
  await sleep(POLL + 600);
  assert.equal(ui.requests.length, hidden, 'a hidden Sources screen reads nothing');
  ui.document.querySelector('#screen-sources').hidden = false;
  await until(() => ui.requests.length > hidden, 'shown again, it reads');
  ui.close();
  const closed = ui.requests.length;
  await sleep(POLL + 600);
  assert.equal(ui.requests.length, closed, 'a closed sidebar reads nothing');
});
