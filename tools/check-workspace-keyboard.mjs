#!/usr/bin/env node
// The keyboard around the screens, run by every shipped script in the offline
// DOM model of check-native-only-ui.mjs, with a model of focus: which control a
// shortcut puts the keyboard on, where Tab goes from a request whose detail is
// open, what Escape closes, and the arrows of a menu. Focus rings, WebKit's own
// Tab order and pixels are the rendered gate's (test48WorkspaceKeyboard).
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {runInContext} from 'node:vm';

const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const {window, context, asyncErrors, release} = loadShippedUi();
const document = window.document, body = document.body;
const run = source => runInContext(source, context);
const find = selector => { const node = document.querySelector(selector); assert(node, `${selector} is on the page`); return node; };

// LinkeDOM has no focus, no layout and no tab order. Shown here means that
// nothing around a node is hidden or a closed <details>.
const shown = node => {
  for (let at = node; at && at !== document; at = at.parentElement) {
    if (at.hidden || at.hasAttribute?.('hidden')) return false;
    const box = at.parentElement;
    if (box?.tagName === 'DETAILS' && !box.open && at.tagName !== 'SUMMARY') return false;
  }
  return true;
};
const query = document.querySelector.bind(document);
// LinkeDOM does not know :modal; no dialog is open here.
document.querySelector = selector => selector === 'dialog:modal' ? null : query(selector);
let active = body;
Object.defineProperty(document, 'activeElement', {configurable: true, get: () => active.isConnected === false || !shown(active) ? body : active});
const prototype = window.HTMLElement.prototype;
prototype.focus = function () {
  if (this.disabled || !shown(this)) return;
  active = this;
  const event = new window.Event('focusin', {bubbles: true});
  this.dispatchEvent(event);
};
prototype.getClientRects = function () { return shown(this) ? [this.getBoundingClientRect()] : []; };
Object.defineProperty(prototype, 'tabIndex', {configurable: true,
  get() { const set = this.getAttribute('tabindex'); return set !== null ? Number(set) : /^(A|BUTTON|INPUT|SELECT|TEXTAREA|SUMMARY)$/.test(this.tagName) ? 0 : -1; },
  set(value) { this.setAttribute('tabindex', String(value)); }});
context.frames = [];
run('requestAnimationFrame = callback => frames.push(callback);');
// A page's capture listeners run first; here they run last, where this one would
// take the press that opened a screen for a later one.
run('retireInvestigationReturn = () => {};');
const settle = () => { while (context.frames.length) for (const callback of context.frames.splice(0)) callback(0); };

let reachedWindow = 0;
window.addEventListener('keydown', () => { reachedWindow += 1; });
/** Presses a key where the keyboard is, and says whether the page used it. */
function press(key, init = {}) {
  const event = Object.assign(new window.Event('keydown', {bubbles: true, cancelable: true}),
    {key, code: key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, repeat: false, isComposing: false, ...init});
  const before = reachedWindow;
  document.activeElement.dispatchEvent(event);
  // The model ends a bubbling event at the document; a page goes on to the window.
  if (reachedWindow === before && !event.cancelBubble) window.dispatchEvent(event);
  settle();
  return event.defaultPrevented;
}
const at = () => document.activeElement.id || document.activeElement.className || document.activeElement.tagName;
const shortcut = digit => press(String(digit), {code: `Digit${digit}`, metaKey: true});

// A workspace opened by its shortcut starts on what it is used through.
{
  shortcut(3); assert.equal(at(), 'vm-show-findings', 'VM with no finding starts on its open view');
  shortcut(6); assert.equal(at(), 'backend-tab-stack');
  shortcut(8); assert.equal(at(), 'analyst-new-script', 'Analyst with nothing saved starts on New script');
  shortcut(9); assert.equal(at(), 'decoder-input', 'Tools starts where a value is pasted');
  run("setToolsTab('jwt')"); find('.primary-nav [data-screen="traffic"]').focus();
  shortcut(9); assert.equal(at(), 'jwt-token', 'and on the open tool\'s own field');
  run("setToolsTab('decoder')");
  const list = find('#vm-list'), row = document.createElement('button');
  row.className = 'vm-row'; row.id = 'finding'; row.setAttribute('tabindex', '0'); list.append(row);
  const weak = document.createElement('button'); weak.className = 'vm-weak-toggle'; list.append(weak);
  shortcut(3); assert.equal(at(), 'finding', 'VM with findings starts on the selected one');
  row.remove(); find('.primary-nav [data-screen="traffic"]').focus();
  shortcut(3); assert.equal(at(), 'vm-weak-toggle', 'and with only weak ones folded, on what shows them');
  weak.remove();
  run("showScreen('evidence')"); settle(); assert.equal(at(), 'evidence-search');
  assert.equal(document.querySelectorAll('.back-button').length, 0, 'the history bar is the one way back');
  // Return to Traffic in the VM menu needs no arrow either.
  shortcut(3); find('[data-vm-command="vm-return-traffic"]').click(); settle();
  assert.equal(find('#screen-traffic').hidden, false);
}
// Tab goes from the list to the open request, and past it when none is open.
{
  shortcut(1);
  const rows = find('#request-rows'), pane = find('#screen-traffic .detail-pane');
  const row = document.createElement('button'); row.className = 'request-row'; row.id = 'row'; rows.append(row);
  row.focus(); assert.equal(press('Tab'), false, 'with no request open Tab is the page\'s own');
  run('state.trafficDetailOpen = true'); pane.hidden = false; pane.removeAttribute('hidden');
  assert.equal(press('Tab', {shiftKey: true}), false, 'Shift+Tab stays the page\'s own');
  assert.equal(at(), 'row');
  assert.equal(press('Tab'), true); assert.equal(at(), 'inspector-tab-general', 'Tab enters the open request');
  row.focus(); press('Tab', {altKey: true}); assert.equal(at(), 'inspector-tab-general', 'and so does Option+Tab, WebKit\'s Tab without Full Keyboard Access');
  run('state.trafficDetailOpen = false'); pane.hidden = true; row.remove();
}
// Sources opened by a control of another screen: the code takes the keyboard that
// went away with it, but not while the debugger still reads the record that was
// asked for, whose row takes it. The answer can come before or after that frame.
{
  const record = {type: 'request_watch_match', session_id: '1', process_id: 7, sequence_number: '3', frame_id: '9'};
  context.record = record;
  shortcut(1); find('#request-filter').focus();
  run("showScreen('sources')"); settle(); assert.equal(at(), 'source-code-wrap');
  shortcut(1); find('#request-filter').focus();
  run("showScreen('sources')"); assert.equal(run('RebDebuggerSidebar.showObservation(record)'), true);
  assert.equal(run('RebDebuggerSidebar.revealing()'), true);
  settle(); assert.notEqual(at(), 'source-code-wrap', 'the record that is still read keeps its claim to the keyboard');
  run('RebDebuggerSidebar.close()'); assert.equal(run('RebDebuggerSidebar.revealing()'), false);
}
// Escape closes a dock, the Console and History from anywhere outside a field.
{
  shortcut(6);
  const outside = find('#backend-tab-stack'), panes = [
    ['Console', '#native-console-panel', '#native-console-toggle', '#native-console-close'],
    ['Cross-references', '#xrefs-dock', '#xrefs-toggle', '#xrefs-close'],
    ['Agent', '#agent-dock', '#agent-toggle', '#agent-close']];
  for (const [name, root, toggle, inside] of panes) {
    find(toggle).click(); settle(); assert.equal(find(root).hidden, false, `${name} opens`);
    find(inside).focus(); outside.focus();
    assert.equal(press('Escape'), true); assert.equal(find(root).hidden, true, `${name}: Escape after Tab left it closes it`);
    assert.equal(at(), outside.id, `${name}: and the keyboard stays where it went`);
    assert.equal(press('Escape'), false, 'with nothing open Escape is left alone');
    find(toggle).click(); settle(); find(inside).focus();
    press('Escape'); assert.equal(find(root).hidden, true, `${name}: Escape on its own controls closes it`);
    assert.notEqual(at(), inside.slice(1));
    // A field elsewhere keeps the key; the pane stays.
    find(toggle).click(); settle(); find('#backend-tab-hosts').focus(); shortcut(9); assert.equal(at(), 'decoder-input');
    assert.equal(press('Escape'), false); assert.equal(find(root).hidden, false, `${name}: Escape in a field elsewhere leaves it open`);
    shortcut(6); outside.focus(); press('Escape'); assert.equal(find(root).hidden, true);
  }
  // Of two, the one the keyboard was in last goes first.
  find('#native-console-toggle').click(); find('#xrefs-toggle').click(); settle();
  find('#native-console-close').focus(); outside.focus();
  press('Escape');
  assert.deepEqual([find('#native-console-panel').hidden, find('#xrefs-dock').hidden], [true, false], 'the Console was left last');
  press('Escape'); assert.equal(find('#xrefs-dock').hidden, true);
  const history = find('#investigation-navigation details');
  assert.equal(find('#investigation-navigation').hidden, false);
  history.open = true; find('#investigation-clear').focus();
  assert.equal(press('Escape'), true); assert.equal(history.open, false, 'Escape closes History'); assert.equal(document.activeElement.tagName, 'SUMMARY');
  history.open = true; outside.focus(); press('Escape'); assert.equal(history.open, false); assert.equal(at(), outside.id);
  // What a handler on the page used, a held key and a half-typed character are not it.
  find('#xrefs-toggle').click(); settle(); outside.focus();
  for (const init of [{repeat: true}, {isComposing: true}]) assert.equal(press('Escape', init), false);
  const taken = event => event.preventDefault(); outside.addEventListener('keydown', taken);
  press('Escape'); assert.equal(find('#xrefs-dock').hidden, false); outside.removeEventListener('keydown', taken);
  press('Escape');
}
// The arrows enter a menu and go round it, past what cannot be used now.
{
  shortcut(3);
  const menu = find('.vm-menu'), items = [...menu.querySelectorAll('button')];
  menu.querySelector('summary').focus();
  assert.equal(press('End'), false, 'a closed menu opens on an arrow only');
  assert.equal(press('ArrowDown'), true); assert.equal(menu.open, true); assert.equal(document.activeElement, items[0]);
  press('ArrowUp'); assert.equal(document.activeElement, items.at(-1)); press('ArrowDown'); assert.equal(document.activeElement, items[0]);
  press('End'); assert.equal(document.activeElement, items.at(-1)); press('Home'); assert.equal(document.activeElement, items[0]);
  press('Escape'); assert.equal(menu.open, false); assert.equal(document.activeElement, menu.querySelector('summary'));
  shortcut(2);
  const more = find('#source-more'), goto = find('#source-goto'), details = find('#source-sidebar-toggle');
  more.open = true; more.querySelector('summary').focus(); goto.disabled = true;
  press('ArrowDown'); assert.notEqual(document.activeElement, goto, 'a control that cannot be used is passed over'); assert(more.contains(document.activeElement));
  press('End'); assert.equal(document.activeElement, details);
  press('Escape'); assert.equal(more.open, false);
}
assert.deepEqual(asyncErrors, []);
release();
console.log('PASS workspace keyboard: shortcuts reach each screen\'s main control, Tab enters the open request, a record asked for in the debugger keeps the keyboard from the code, Escape closes docks, Console and History, and arrows walk the menus (DOM model; focus rings and WebKit Tab order are rendered checks)');
