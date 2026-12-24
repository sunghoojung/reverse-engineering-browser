// Cases 1 to 7 of the debugger sidebar check: the Watch rules form, stored and
// empty reads, older pages kept as records arrive, Open request in Traffic,
// aborted reads and the live region.
import assert from 'node:assert/strict';
import {setTimeout as sleep} from 'node:timers/promises';
import {POLL, check, chooseKind, click, createStore, event, mount, record, settle, until} from './harness.mjs';

// 1. One Watch rules form, bound to the document its button names; arming
// refuses when the Console's document changed since the form was drawn.
await check('one watch form per Console document, stale arming refused', async () => {
  let live = {session_id: '5', target_id: '22', label: 'top #22'};
  const calls = [];
  let refusal = null;
  // The stub Console arms the way the renderer confirms: the next read reports the set.
  const ui = mount({globals: {RebNativeConsole: {liveDocument: () => live, watch: async rules => {
    calls.push(rules);
    if (refusal) return refusal;
    ui.store.watch = rules ? {state: 'armed', armed: {session_id: live.session_id, target_id: live.target_id, rules}} : {state: 'none', armed: null};
    return {status: 'ok'};
  }}}});
  ui.open();
  await until(() => ui.sidebar.querySelector('.debugger-watch-form'), 'the form appears');
  const forms = () => [...ui.sidebar.querySelectorAll('.debugger-watch-form')];
  for (const kind of ['timer_observation', 'all', 'listener_dispatch', 'all']) {
    chooseKind(ui, kind);
    await settle();
  }
  assert.equal(forms().length, 1, 'repeated renders keep one form');
  // Collapsing and expanding the section releases and redraws it.
  const pane = ui.sidebar.querySelector('[data-debugger-section="watch-rules"]');
  for (let turn = 0; turn < 2; turn += 1) {
    pane.open = false;
    pane.dispatchEvent(event(ui, 'toggle'));
    pane.open = true;
    pane.dispatchEvent(event(ui, 'toggle'));
    chooseKind(ui, 'all');
    await settle();
  }
  assert.equal(forms().length, 1, 'collapsing and expanding keeps one form');
  assert.equal(forms()[0].querySelector('.debugger-arm').textContent, 'Arm on document 22');
  // The Console moves to document 23; the form drawn for 22 sends nothing.
  live = {session_id: '5', target_id: '23', label: 'child #23'};
  const stale = forms()[0];
  stale.querySelector('textarea').value = '/collect';
  stale.dispatchEvent(event(ui, 'submit'));
  await settle();
  assert.equal(calls.length, 0, 'a form drawn for another document sends nothing');
  assert.equal(forms().length, 1, 'the redraw keeps one form');
  assert.equal(forms()[0].querySelector('.debugger-arm').textContent, 'Arm on document 23', 'the form is drawn again for the Console document');
  assert.match(ui.text('.debugger-watch-result'), /Not sent: the Console now holds document 23, not document 22/);
  forms()[0].querySelector('textarea').value = '/collect';
  forms()[0].dispatchEvent(event(ui, 'submit'));
  await until(() => /Armed on document 23/.test(ui.text('.debugger-watch-result')), 'arming the current document');
  assert.equal(calls.length, 1);
  assert.equal(JSON.stringify(calls[0].requests), JSON.stringify([{url_contains: '/collect'}]));
  // The renderer never saw a set the back end refused, so what was armed stays.
  refusal = {status: 'refused', text: 'Another native console action is running.'};
  await until(() => !forms()[0].querySelector('.debugger-arm').disabled, 'the form can be sent again');
  forms()[0].querySelector('textarea').value = '/other';
  forms()[0].dispatchEvent(event(ui, 'submit'));
  await until(() => /Not confirmed by document 23: Another native console action is running\. Nothing was retried\./.test(ui.text('.debugger-watch-result')), 'the refusal in its own words');
  assert.doesNotMatch(ui.text('.debugger-watch-result'), /leaves nothing armed/);
  // Disconnected: no form, and the outcome stays readable.
  live = null;
  chooseKind(ui, 'timer_observation');
  await settle();
  assert.equal(forms().length, 0, 'no live document, no form');
  live = {session_id: '5', target_id: '22', label: 'top #22'};
  chooseKind(ui, 'all');
  await settle();
  assert.equal(forms().length, 1);
  ui.close();
});

// "Live" is only for a session that captures.
await check('the state says when nothing is captured', async () => {
  for (const [state, text] of [[{sessionMode: 'live'}, 'Live'], [{sessionMode: 'idle'}, 'Not capturing'],
    [{sessionMode: 'live', sessionEnded: true}, 'Not capturing'], [{sessionMode: 'live', captureStopped: true}, 'Not capturing']]) {
    const ui = mount({store: createStore(1), globals: {state}});
    ui.open();
    await until(() => ui.text('.debugger-status-state') === text, `${JSON.stringify(state)} reads ${text}`);
    assert.equal(ui.sidebar.querySelector('.debugger-sidebar-status').dataset.capturing, String(text === 'Live'));
    ui.close();
  }
});

// 2. The stored-evidence window reads once and says so; a window without a
// backend reads nothing.
await check('stored window reads once, no-backend window never reads', async () => {
  const stored = mount({protocol: 'reb:', store: createStore(5)});
  stored.open();
  await until(() => stored.rows('#debugger-observations').length === 5, 'stored rows');
  await sleep(POLL + 600);
  assert.equal(stored.reads().length, 1, 'the stored window does not poll');
  // The state in words, the time beside it, and how often in the tooltip.
  assert.equal(stored.text('.debugger-status-state'), 'Stored evidence');
  assert.match(stored.text('.debugger-status-time'), /\d:\d\d/);
  assert.match(stored.sidebar.querySelector('.debugger-sidebar-status').title, /^Read once at .+: nothing captures in this window\.$/);
  const again = [...stored.sidebar.querySelectorAll('.debugger-sidebar-status button')].find(button => button.textContent === 'Read again');
  assert(again && !again.hidden, 'the stored window offers Read again');
  click(stored, again);
  await until(() => stored.reads().length === 2, 'Read again reads once');
  // Leaving Sources and coming back reads nothing more once read.
  const screen = stored.document.querySelector('#screen-sources');
  screen.hidden = true;
  await settle();
  screen.hidden = false;
  await settle();
  assert.equal(stored.reads().length, 2, 'returning to Sources does not read the fixed store again');
  stored.close();

  const offline = mount({protocol: 'file:'});
  offline.open();
  await sleep(POLL + 300);
  assert.equal(offline.requests.length, 0, 'no backend, no request');
  assert.match(offline.text('.debugger-sidebar-status'), /No backend serves this window/);
  offline.close();
});

// 3. An empty bounded read never says that no records exist.
await check('empty bounded read states how much was read', async () => {
  const store = createStore(0);
  store.end = 5000;
  store.budget = true;
  const ui = mount({store});
  ui.open();
  await until(() => /newest/.test(ui.text('.debugger-observation-notes')), 'the coverage note');
  const note = ui.text('.debugger-observation-notes');
  assert.doesNotMatch(note, /^No observation records in the event store/);
  assert.equal(note, 'No records in the newest 1000 bytes of 5 KiB, where the read stopped at its 64 MiB budget. Older ones may exist.');
  const more = ui.sidebar.querySelector('.debugger-older');
  assert.equal(more.hidden, false, 'the older bytes can be read');
  ui.close();
  // The whole store read empty: only then is nothing said to exist.
  const whole = mount({store: createStore(0)});
  whole.open();
  await until(() => /event store/.test(whole.text('.debugger-observation-notes')), 'the whole-store note');
  assert.match(whole.text('.debugger-observation-notes'), /^No observation records in the event store\./);
  whole.close();
});

// 4 and 13. Older pages stay when records arrive, with scroll and selection;
// a span too long to read keeps the list and says which bytes it lacks.
await check('older pages, scroll and selection survive new records', async () => {
  const store = createStore(300);
  const ui = mount({store});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'the newest page');
  const list = ui.sidebar.querySelector('#debugger-observations');
  const size = () => Number(ui.rows('#debugger-observations')[0].getAttribute('aria-setsize'));
  assert.equal(size(), 128);
  assert(ui.rows('#debugger-observations').length <= 14, 'only rows near the view mount');
  click(ui, ui.sidebar.querySelector('.debugger-older'));
  await until(() => size() === 256, 'the older page');
  list.scrollTop = 44 * 50;
  list.dispatchEvent(event(ui, 'scroll'));
  const chosen = ui.rows('#debugger-observations').find(row => row.dataset.key === '1:42:250');
  assert(chosen, 'row 250 is mounted at the scroll position');
  click(ui, chosen);
  await settle();
  assert(ui.reveals.includes('debugger-detail'), 'choosing a row brings its details into view');
  store.add(3);
  const before = ui.reads().length;
  await until(() => size() === 259, 'the next poll adds the new records to the loaded pages', 2 * POLL + 1000);
  assert(ui.reads().length > before);
  assert.equal(list.scrollTop, 44 * 53, 'rows that arrive above the view do not move it');
  assert.equal(ui.sidebar.querySelector('#debugger-observations [aria-selected="true"]')?.dataset.key, '1:42:250', 'the selection stays');
  assert.match(ui.text('.debugger-detail'), /sequence 250/, 'its details stay');
  // More than the head page and two bridging reads: the list is kept as it is.
  store.add(600);
  await until(() => !ui.sidebar.querySelector('.debugger-observation-pinned').hidden, 'the kept list says so', 2 * POLL + 1000);
  assert.equal(size(), 259, 'the loaded pages stay');
  assert.equal(ui.text('.debugger-observation-pinned .debugger-note'), '59 KiB of newer records are not in this list.');
  assert.equal(ui.sidebar.querySelector('.debugger-observation-pinned .debugger-note').title,
    'Kept where you were: the 59 KiB written since (bytes 30300 to 90300) are more than 2 reads.');
  click(ui, [...ui.sidebar.querySelectorAll('.debugger-show-newest')][0]);
  await until(() => size() === 128 && ui.sidebar.querySelector('.debugger-observation-pinned').hidden, 'Show newest');
  ui.close();
});

// 5. A watched request opens through Traffic's own row selection, and a row
// outside Traffic's block is located in the request index first.
await check('Open request in Traffic selects through selectTrafficRow', async () => {
  const calls = [];
  const indexRow = {id: 'S1:R42:77', method: 'POST', path: '/collect'};
  let block = new Map([['S1:R42:77', {id: 'S1:R42:77', indexRow}]]);
  const store = createStore(0);
  store.records.push(record(0, {type: 'request_watch_match', request_id: '77', detail: {rule: 0, method_matched: true}}));
  const state = {requests: [], sessionMode: 'live', inspectorTab: 'general', trafficIndex: {row: id => block.get(id) ?? null}};
  const ui = mount({store, globals: {state,
    showScreen: name => calls.push(['screen', name]), setConsoleTrafficView: open => calls.push(['console', open]),
    selectTrafficRow: id => calls.push(['select', id, state.inspectorTab]), loadTrafficRequest: (row, select) => calls.push(['load', row.id, select, state.inspectorTab]),
    trafficIndexRequest: (row, origin) => ({id: row.id, origin, indexRow: row}), renderInspector: () => calls.push(['inspector']),
    __requests: parameters => parameters.has('locate')
      ? {format: 'reb-request-index-v2', requests: [], located: {[parameters.get('locate')]: block.size ? null : 2400}}
      : {format: 'reb-request-index-v2', requests: Number(parameters.get('offset')) === 2400 ? [indexRow] : []}}});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length === 1, 'the request record');
  const openRequest = async () => {
    click(ui, ui.rows('#debugger-observations')[0]);
    await settle();
    click(ui, [...ui.sidebar.querySelectorAll('.debugger-detail button')].find(button => button.textContent === 'Open request in Traffic'));
    await settle();
  };
  await openRequest();
  assert.deepEqual(calls.filter(call => call[0] !== 'inspector'), [['screen', 'traffic'], ['console', false], ['select', 'S1:R42:77', 'initiator']]);
  // Outside the block Traffic holds: located, then read the way a row click reads it.
  block = new Map();
  calls.length = 0;
  ui.sidebar.querySelector('.debugger-detail-close').click();
  await openRequest();
  assert.deepEqual(ui.requests.filter(entry => entry.url.startsWith('/api/requests')).map(entry => entry.url),
    ['/api/requests?sort=capture&order=asc&limit=1&offset=0&locate=S1%3AR42%3A77', '/api/requests?sort=capture&order=asc&limit=1&offset=2400']);
  assert.deepEqual(calls.filter(call => call[0] === 'load'), [['load', 'S1:R42:77', true, 'initiator']]);
  // Not indexed: nothing is selected, and the detail says why.
  ui.context.__requests = () => ({format: 'reb-request-index-v2', requests: [], located: {'S1:R42:77': null}});
  calls.length = 0;
  ui.sidebar.querySelector('.debugger-detail-close').click();
  await openRequest();
  assert.equal(calls.length, 0, 'an unindexed request selects nothing');
  assert.match(ui.text('.debugger-detail'), /Request 77 of renderer 42 is not in the request index/);
  ui.close();
});

// 6. A newer read, closing, leaving Sources and a replaced store abort reads.
await check('superseded and closed reads are aborted', async () => {
  let holding = false;
  const ui = mount({store: createStore(300), hold: url => holding && url.startsWith('/api/native-debugger')});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length > 0, 'the first read');
  holding = true;
  chooseKind(ui, 'timer_observation');
  await until(() => ui.reads().length === 2, 'a held read');
  chooseKind(ui, 'all');
  await until(() => ui.reads().length === 3, 'the newer read');
  assert.equal(ui.reads()[1].signal.aborted, true, 'a newer read aborts the one it replaces');
  ui.close();
  assert.equal(ui.reads()[2].signal.aborted, true, 'closing aborts the read in flight');
  // Leaving Sources aborts too.
  ui.open();
  await until(() => ui.reads().length === 4, 'reopened');
  ui.document.querySelector('#screen-sources').hidden = true;
  await settle();
  assert.equal(ui.reads()[3].signal.aborted, true, 'leaving Sources aborts the read in flight');
  holding = false;
  ui.document.querySelector('#screen-sources').hidden = false;
  await until(() => ui.rows('#debugger-observations').length > 0, 'coming back reads again');
  // An older-page read is aborted by a replaced (shorter) store.
  holding = true;
  click(ui, ui.sidebar.querySelector('.debugger-older'));
  await until(() => ui.reads().some(entry => entry.url.includes('before=')), 'the older read');
  const older = ui.reads().find(entry => entry.url.includes('before='));
  holding = false;
  ui.store.records.length = 10;
  await until(() => older.signal.aborted, 'a replaced store aborts the older read', 2 * POLL + 1000);
  await until(() => Number(ui.rows('#debugger-observations')[0]?.getAttribute('aria-setsize')) === 10, 'the replaced store is listed');
  ui.close();
});

// 7. Only real state changes are announced.
await check('the live region announces state changes only', async () => {
  const ui = mount({store: createStore(3)});
  ui.open();
  await until(() => ui.rows('#debugger-observations').length === 3, 'rows');
  const regions = [...ui.sidebar.querySelectorAll('.debugger-sidebar-status [aria-live], .debugger-sidebar-status[aria-live]')];
  assert.equal(regions.length, 1, 'one live region in the status line');
  const changes = [];
  const observer = new ui.window.MutationObserver(records => changes.push(...records));
  observer.observe(regions[0], {childList: true, characterData: true, subtree: true});
  const before = ui.reads().length;
  await until(() => ui.reads().length > before + 1, 'two more polls', 3 * POLL);
  await settle();
  assert.equal(changes.length, 0, `unchanged polls announce nothing: ${regions[0].textContent}`);
  // A failure is a state change and is announced.
  ui.context.fetch = async () => { throw new Error('offline'); };
  ui.store.answer = () => { throw new Error('offline'); };
  await until(() => /Disconnected: offline/.test(regions[0].textContent), 'the failure is announced', 2 * POLL + 1000);
  observer.disconnect();
  ui.close();
});
