#!/usr/bin/env node
// Live session panel against the shipped scripts in an offline DOM model,
// with a fake native bridge: what each state shows, what the page asks
// native, that native values stay text and that a refused choice stays on
// screen. Not rendered QA: layout, focus and the real bridge are covered by
// the start panel tests in tools/origin-trace-rendered-ui/.
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {readFileSync} from 'node:fs';
import {runInContext} from 'node:vm';
import {setImmediate as nextTurn} from 'node:timers/promises';
import {readLiveSessionLauncher} from './live-session-launcher.mjs';

const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const {window, context, asyncErrors, release} = loadShippedUi();
const document = window.document;
const panel = document.getElementById('session-panel');
assert(panel, 'index.html declares the session panel');
assert.equal(panel.getAttribute('role'), 'dialog');
assert.equal(panel.getAttribute('aria-modal'), 'false', 'the panel is part of the workspace, not a modal');
assert(panel.closest('#workspace'), 'the panel lives inside the workspace');
const push = state => runInContext('__rebSessionPanel', context)(state);
const text = () => panel.textContent.replace(/\s+/g, ' ');
const buttonNamed = name => [...panel.querySelectorAll('button')].find(button => button.textContent === name);
const settle = async () => { for (let turn = 0; turn < 4; turn += 1) await nextTurn(); };

// Without the native app nothing is drawn and nothing is asked.
push({panel: 'hidden'});
assert.equal(panel.hidden, true);
assert.equal(panel.children.length, 0);

const posted = [];
// Every start also names all the session options and the capture defaults
// revision it shows. They are set aside here and checked in their own sections
// below.
const startOptions = [];
const startDefaults = [];
let answer = message => ({ok: true});
// Native's outbox (NativePageOutbox): the page's one waiting request for
// states, answered with every state posted for it.
const outbox = {queued: [], waiting: null, requests: 0, pages: new Set()};
const flushOutbox = () => {
  if (!outbox.waiting || !outbox.queued.length) return;
  const {resolve} = outbox.waiting;
  outbox.waiting = null;
  resolve({events: outbox.queued.splice(0)});
};
const publish = async (...states) => { outbox.queued.push(...states); flushOutbox(); await settle(); };
context.webkit = {messageHandlers: {rebSession: {postMessage: async message => {
  if (message.op === 'events') {
    outbox.requests += 1;
    outbox.pages.add(message.page);
    return new Promise((resolve, reject) => { outbox.waiting = {resolve, reject}; flushOutbox(); });
  }
  const copy = JSON.parse(JSON.stringify(message));
  if (copy.op === 'start') { startOptions.push(copy.options); startDefaults.push(copy.defaults); delete copy.options; delete copy.defaults; }
  posted.push(copy);
  const reply = answer(message);
  if (reply instanceof Error) throw reply;
  return reply;
}}}};

const modes = [{id: 'content', title: 'Content (default)'}, {id: 'metadata', title: 'Metadata only'}];
const hostile = '<img src=x onerror="window.__rebInjected=1">';
const choose = (sites, extra = {}) => ({panel: 'choose', mode: 'content', modes, sites, ...extra});
const saved = (generation, items) => ({state: 'saved', generation, limit: 8, items});

// The start choices, with the same wording as the alert they replace.
push(choose(saved(1, [{label: 'window.hsw', sourceURL: 'https://hcaptcha.test/glue.js'}, {label: hostile, sourceURL: null}])));
assert.equal(panel.hidden, false);
assert.equal(panel.dataset.state, 'choose');
for (const phrase of ['Start a live research session', 'Choose what this session captures.',
  'After Continue Offline, Start a session in the sidebar opens these choices again.', 'Capture mode', 'Content (default)', 'Metadata only',
  'Retains request paths, queries and bodies, every response body whole with media and fonts, request and response headers, cookies, and Canvas images.',
  'Keeps request hosts and each request body’s length, type and SHA-256, without headers, cookies or Canvas images.',
  'Stored scripts and modules keep their full URLs on this Mac. Only a redacted copy you export changes them.',
  'Tracking 2 functions', 'window.hsw', 'https://hcaptcha.test/glue.js', 'Source URL not recorded',
  'Content mode can also record digests of their results, chosen below.', 'Record settled-value digests',
  'A Brave without invocation capture starts without them and says so.']) {
  assert(text().includes(phrase), `the start panel says: ${phrase}`);
}
assert(text().includes(hostile), 'a saved label is shown as its own text');
assert.equal(panel.querySelectorAll('img').length, 0, 'a saved label never becomes markup');
assert.equal(window.__rebInjected, undefined);
assert.deepEqual([...panel.querySelectorAll('footer button')].map(button => button.textContent), ['Continue Offline', 'Start Session']);
const radio = id => panel.querySelector(`#session-panel-mode-${id}`);
assert.equal(radio('content').checked, true, 'native preselects the mode');
// Sessions from the panel always use the isolated profile: no Keychain choice.
assert(!/keychain/i.test(text()), 'the start panel offers no Keychain choice');
assert.deepEqual([...panel.querySelectorAll('input[type="checkbox"]')].map(box => box.id),
  ['session-panel-option-invocation-digests', 'session-panel-option-fresh-profile'],
  'the digest choice and the profile choice; Advanced options starts collapsed');
assert.equal(posted.length, 0, 'drawing the panel asks native nothing');

// The page selection drives the digest wording and is what Start sends.
radio('metadata').checked = true;
radio('metadata').dispatchEvent(new window.Event('change'));
assert(text().includes('Metadata mode records no settled-value digests.'));
assert.equal(panel.querySelector('#session-panel-option-invocation-digests'), null, 'Metadata offers no digests');
// Native republishing the same decision (a Remove reply) keeps that selection.
push(choose(saved(1, [{label: 'window.hsw', sourceURL: 'https://hcaptcha.test/glue.js'}, {label: hostile, sourceURL: null}])));
assert.equal(radio('metadata').checked, true, 'a redraw keeps the researcher’s mode');

// Remove names the list it saw; native answers with the new state.
answer = message => message.op === 'removeSite'
  ? choose(saved(2, [{label: hostile, sourceURL: null}]), {mode: 'content'}) : {ok: true};
panel.querySelector('[aria-label="Remove window.hsw"]').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'removeSite', index: 0, generation: 1});
assert(text().includes('Tracking 1 function'), text());
assert(!text().includes('window.hsw'));
assert.equal(radio('metadata').checked, true, 'native’s reply does not reset the selection');

// Clear All asks first, in place.
const before = posted.length;
buttonNamed('Clear All').click();
assert.equal(posted.length, before, 'the first Clear All only asks');
assert(buttonNamed('Confirm Clear All'));
answer = message => message.op === 'clearSites' ? choose({state: 'empty', generation: 3, limit: 8, items: []}) : {ok: true};
buttonNamed('Confirm Clear All').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'clearSites', generation: 2});
assert(text().includes('Tracking no functions'));
assert(text().includes('Choose Track calls in Sources during the capture to save a function. The capture tracks its calls from then on'));
assert.equal(buttonNamed('Clear All'), undefined, 'nothing to clear');

// Start sends the page's selection; native validates it.
answer = () => ({ok: true});
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'}, 'Start sends the capture mode and nothing else');

// A refused choice stays on screen with the reason and working controls.
answer = () => new Error('This start choice is no longer open.');
buttonNamed('Start Session').click();
await settle();
const refusal = panel.querySelector('[role="alert"]');
assert(refusal && refusal.textContent.includes('This start choice is no longer open.'), text());
assert(refusal.textContent.includes('New Live Session…'));
assert.equal(buttonNamed('Start Session').disabled, false, 'controls come back after a refusal');
assert.equal(panel.dataset.state, 'choose');

// An unreadable site file can be cleared.
push({panel: 'hidden'});
push(choose({state: 'unreadable', generation: 4, limit: 8, items: []}));
assert(text().includes('Saved functions unreadable'));
assert(buttonNamed('Clear All'));
assert.equal(radio('content').checked, true, 'a new decision starts from native’s choice');
assert.equal(panel.querySelector('[role="alert"]'), null, 'a new decision clears an old refusal');

// Starting: a status, no actions.
push({panel: 'starting', mode: 'metadata', modes});
assert.equal(panel.dataset.state, 'starting');
assert(text().includes('Starting a live session'));
assert(text().includes('Capture mode: Metadata only.'));
assert.equal(panel.querySelectorAll('button').length, 0);
assert.equal(panel.querySelector('[role="status"]')?.textContent.includes('within a minute'), true);
assert.equal(panel.getAttribute('aria-busy'), 'true');

// A session that never became ready, then one that ended.
const log = `Brave stopped during native startup. ${hostile}\n\nSession log: /tmp/live-session.log`;
push({panel: 'failed', mode: 'content', modes,
  failure: {title: 'Live session unavailable', message: log, afterStartup: false}});
assert.equal(panel.dataset.state, 'failed');
assert(text().includes('Live session unavailable'));
assert.equal(panel.querySelector('#session-panel-failure').textContent, log, 'the launcher cause and log path are shown as text');
assert.equal(panel.querySelectorAll('img').length, 0);
assert(text().includes('Retry starts a new session with the same capture mode: Content (default).'));
assert(!/keychain/i.test(text()), 'Retry names no Keychain choice');
assert(!text().includes('replaces this ended workspace'));
assert.deepEqual([...panel.querySelectorAll('footer button')].map(button => button.textContent), ['Continue Offline', 'Retry']);
answer = () => ({ok: true});
buttonNamed('Retry').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'retry'});
push({panel: 'failed', mode: 'metadata', modes,
  failure: {title: 'Live session ended', message: 'The live capture coordinator stopped unexpectedly.', afterStartup: true}});
assert(text().includes('Live session ended'));
assert(text().includes('the same capture mode: Metadata only.'));
assert(text().includes('Continue Offline replaces this ended workspace'));
buttonNamed('Continue Offline').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'offline'});

// A Content session keeps every body whole: the panel offers no size or media
// choice, says the disk reserve is the only bound, and Start sends the mode.
const diskNote = 'Content stays on this Mac with the session and has no size limit. Capture keeps 4 GiB of disk free '
  + 'by default and names each body it could not store.';
push({panel: 'hidden'});
answer = () => ({ok: true});
push(choose({state: 'empty', generation: 5, limit: 8, items: []}));
assert(text().includes(diskNote), 'Content names the disk reserve');
for (const removed of ['budget', 'Budget', 'Capture media and fonts', 'Content limits', '16 MiB']) {
  assert(!text().includes(removed), `the panel no longer says ${removed}`);
}
assert.deepEqual([...panel.querySelectorAll('input')].filter(input => !input.id.startsWith('session-panel-option-'))
  .map(input => input.type), ['radio', 'radio'], 'beside the session options, the capture mode is the only input');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'content'}, 'a Content start names only its mode');
radio('metadata').checked = true;
radio('metadata').dispatchEvent(new window.Event('change'));
assert(!text().includes(diskNote), 'Metadata keeps no content, so it names no reserve');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'}, 'a Metadata start names only its mode');
// An inherited opt-out preselects Metadata, and the panel says why beside the mode.
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 8, limit: 8, items: []}, {mode: 'metadata',
  modeNote: 'Metadata only is held for this app run because REB_CAPTURE_REQUEST_CONTENT=0 is set.'}));
assert.equal(radio('metadata').checked, true, 'the opt-out preselects Metadata');
const modeNote = panel.querySelector('#session-panel-mode-note');
assert.equal(modeNote?.textContent, 'Metadata only is held for this app run because REB_CAPTURE_REQUEST_CONTENT=0 is set.');
assert(modeNote.closest('.session-panel-modes'), 'the note sits with the mode control');
assert.equal(panel.querySelector('.session-panel-modes').getAttribute('aria-describedby'), 'session-panel-mode-note');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'}, 'Start without touching the mode starts Metadata');
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 9, limit: 8, items: []}));
assert.equal(panel.querySelector('#session-panel-mode-note'), null, 'no note when nothing preselected the mode');
// Starting and failed sessions name only the mode they run with.
push({panel: 'starting', mode: 'content', modes});
assert(text().includes('Capture mode: Content (default). Origin Trace opens the live workspace when'), text());
push({panel: 'failed', mode: 'content', modes,
  failure: {title: 'Live session unavailable', message: 'Brave stopped.', afterStartup: false}});
assert(text().includes('Retry starts a new session with the same capture mode: Content (default).'), text());
assert(!/limit|budget/i.test(text()), 'a failed session names no limit');

// The session options: native's values beside their defaults, the browser
// profile and Advanced options, a dependency kept in step, and every option
// sent with Start. The profile folder is native text.
const optionValues = {fresh_profile: false, shields_lists: false, invocation_digests: true, request_stacks: true, promise_stacks: false,
  wasm_dispatch: true, wasm_every_record: false, ignore_debugger_statements: true, native_debugger: false, light_recording: false, complete_recording: false,
  document_start: true, canvas_images: true, browser_internal: false, extension_traffic: false};
const options = (changes = {}) => Object.fromEntries(Object.entries(optionValues)
  .map(([key, value]) => [key, {value: changes[key] ?? value, default: value}]));
const option = key => panel.querySelector(`#session-panel-option-${key.replaceAll('_', '-')}`);
const toggle = key => { option(key).checked = !option(key).checked; option(key).dispatchEvent(new window.Event('change')); };
const folder = `~/Library/Application Support/Origin Trace/research-profiles/default ${hostile}`;
const optionsChoice = () => choose({state: 'empty', generation: 10, limit: 8, items: []},
  {options: options({browser_internal: true}), researchProfile: folder});
push({panel: 'hidden'});
answer = () => ({ok: true});
push(optionsChoice());
for (const phrase of ['Browser profile', 'Fresh profile', 'Start signed out, with a new, empty profile that only this session uses.',
  'Sessions share the research profile, so sign-ins and site data carry over. Each session’s evidence still stays in its own folder.',
  'Advanced options', '1 changed']) {
  assert(text().includes(phrase), `the session options say: ${phrase}`);
}
assert.equal(panel.querySelector('.session-panel-path')?.textContent, folder, 'the profile folder is shown as text');
assert.equal(panel.querySelectorAll('img').length, 0);
assert.equal(window.__rebInjected, undefined);
assert.equal(option('request_stacks'), null, 'Advanced options starts collapsed');
assert.equal(panel.querySelector('#session-panel-advanced').getAttribute('aria-expanded'), 'false');
panel.querySelector('#session-panel-advanced').click();
const disclosure = panel.querySelector('#session-panel-advanced');
assert.equal(disclosure.getAttribute('aria-expanded'), 'true');
assert.equal(disclosure.getAttribute('aria-controls'), 'session-panel-advanced-options');
assert(panel.querySelector('#session-panel-advanced-options'));
assert(!/REB_/.test(text()), 'the options name no environment variable');
assert.deepEqual([...panel.querySelectorAll('#session-panel-advanced-options input')].map(box => [box.id, box.checked]), [
  ['session-panel-option-shields-lists', false], ['session-panel-option-request-stacks', true], ['session-panel-option-promise-stacks', false],
  ['session-panel-option-wasm-dispatch', true], ['session-panel-option-wasm-every-record', false],
  ['session-panel-option-ignore-debugger-statements', true], ['session-panel-option-native-debugger', false],
  ['session-panel-option-light-recording', false], ['session-panel-option-complete-recording', false], ['session-panel-option-document-start', true], ['session-panel-option-canvas-images', true],
  ['session-panel-option-browser-internal', true], ['session-panel-option-extension-traffic', false]],
  'native’s values, a saved choice included, in a fixed order');
// The pausing debugger is labeled an experiment, off by default, and says
// what it allows and that the page can tell.
assert(text().includes('Pausing debugger (experiment)'));
assert(text().includes('Pausing changes the page’s timing and the page can detect it.'));
// Complete recording is an experiment for one session, off by default. The one
// plain sentence beside the switch says whose pages it is for, and the costs
// are said where it is chosen.
for (const phrase of ['Complete recording (experiment)',
  'Only for a page you own or may test, never for passive observation of public pages.',
  'The page runs much slower, a script can notice that, and a recording can use many gigabytes of disk.']) {
  assert(text().includes(phrase), `complete recording says: ${phrase}`);
}
{
  const implied = ['request_stacks'];
  // Its stream holds every branch, so the samplers are not armed unasked.
  const samplers = ['wasm_dispatch', 'wasm_every_record'];
  const rowOf = key => option(key).closest('label');
  // Turning it on turns on what it keeps, and holds those on while it is on.
  assert.deepEqual([...implied, ...samplers].map(key => option(key).checked), [true, true, false]);
  toggle('complete_recording');
  assert.deepEqual(implied.map(key => option(key).checked), [true], 'complete recording turns on what it implies');
  assert.deepEqual(samplers.map(key => option(key).checked), [false, false], 'complete recording leaves sampling off');
  assert(rowOf('wasm_dispatch').textContent.includes('A complete recording holds every branch and takes no samples'), 'and says why');
  // Asking for every record samples beside the recording.
  toggle('wasm_every_record');
  assert.deepEqual(samplers.map(key => option(key).checked), [true, true], 'sampling asked for is taken');
  toggle('wasm_every_record');
  for (const key of implied) {
    assert.equal(option(key).getAttribute('aria-disabled'), 'true', `${key} is held while complete recording is on`);
    assert.equal(rowOf(key).dataset.held, 'true');
    assert(rowOf(key).textContent.includes('Part of complete recording; turn that off to change it.'));
    option(key).checked = !option(key).checked;
    option(key).dispatchEvent(new window.Event('change'));
    assert.equal(option(key).checked, true, `${key} cannot be turned off by itself`);
  }
  assert.equal(option('complete_recording').getAttribute('aria-disabled'), null);
  // Turning it off frees them and brings back what was chosen for them.
  toggle('complete_recording');
  assert.deepEqual([...implied, ...samplers].map(key => option(key).checked), [true, true, false], 'complete recording leaves no choice behind');
  for (const key of implied) assert.equal(option(key).getAttribute('aria-disabled'), null, `${key} is free again`);
  toggle('wasm_every_record');
}
// Light recording is the other experiment that records, and only one can be on.
// It leaves the page near its own speed, so no sampler runs beside it.
for (const phrase of ['Light recording (experiment)', 'none of the steps the code takes', 'A replay adds the steps later',
  'A script can time its calls into the browser.']) {
  assert(text().includes(phrase), `light recording says: ${phrase}`);
}
{
  const samplers = ['wasm_dispatch', 'wasm_every_record'], shown = keys => keys.map(key => option(key).checked);
  toggle('light_recording');
  assert.deepEqual(shown(['request_stacks', ...samplers]), [true, false, false], 'light recording turns no sampler on');
  for (const key of samplers) {
    assert.equal(option(key).getAttribute('aria-disabled'), 'true', `${key} is held while light recording is on`);
    assert(option(key).closest('label').textContent.includes('A light recording takes no samples'), 'and says why');
    toggle(key);
    assert.equal(option(key).checked, false, `${key} cannot be turned on beside it`);
  }
  assert.equal(option('request_stacks').getAttribute('aria-disabled'), null, 'request stacks stay a choice');
  toggle('complete_recording');
  assert.deepEqual(shown(['light_recording', 'complete_recording', ...samplers]), [false, true, true, true], 'one recording at a time');
  toggle('light_recording');
  assert.deepEqual(shown(['light_recording', 'complete_recording', ...samplers]), [true, false, false, false], 'in both directions');
  toggle('light_recording');
  assert.deepEqual(shown(['request_stacks', ...samplers]), [true, true, true], 'light recording leaves no choice behind');
}
// Promise stacks need request stacks: turning one on turns on the other, and
// turning request stacks off takes promise stacks with it.
toggle('promise_stacks');
assert.equal(option('request_stacks').checked, true);
toggle('request_stacks');
assert.equal(option('promise_stacks').checked, false, 'request stacks off takes promise stacks with them');
toggle('promise_stacks');
assert.equal(option('request_stacks').checked, true, 'promise stacks turn request stacks back on');
toggle('promise_stacks');
toggle('request_stacks');
// Every Wasm record needs Wasm dispatch sampling in the same way.
toggle('wasm_dispatch');
toggle('wasm_every_record');
assert.equal(option('wasm_dispatch').checked, true, 'every record turns Wasm dispatch sampling back on');
toggle('wasm_dispatch');
assert.equal(option('wasm_every_record').checked, false, 'Wasm dispatch off takes every record with it');
toggle('wasm_dispatch');
toggle('extension_traffic');
assert(text().includes('3 changed'), text());
toggle('fresh_profile');
assert(text().includes('The research profile is left as it is for later sessions.'));
assert.equal(panel.querySelector('.session-panel-path'), null, 'a fresh profile names no shared folder');
// Canvas images are Content capture: Metadata hides them and keeps the choice.
radio('metadata').checked = true;
radio('metadata').dispatchEvent(new window.Event('change'));
assert.equal(option('canvas_images'), null, 'Metadata hides Canvas images');
assert(option('request_stacks'), 'Advanced options stays open');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'});
const chosenOptions = {...optionValues, fresh_profile: true, request_stacks: false, browser_internal: true, extension_traffic: true};
assert.deepEqual(startOptions.at(-1), chosenOptions, 'Start sends every option as chosen');
// A native redraw keeps the selection; a new decision starts from native's.
push(optionsChoice());
assert.equal(option('fresh_profile').checked, true, 'a redraw keeps the options');
assert(option('request_stacks'), 'a redraw keeps Advanced options open');
push({panel: 'hidden'});
push(optionsChoice());
assert.equal(option('fresh_profile').checked, false);
assert.equal(option('request_stacks'), null, 'a new decision collapses Advanced options');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(startOptions.at(-1), {...optionValues, browser_internal: true}, 'native’s values when nothing changed');

// Settings saves new capture defaults while the panel is open
// (macos/SessionPanel.swift adoptSavedDefaults): native republishes the
// choice with a new defaults revision. The panel takes only the defaults that
// changed and keeps every other choice made here, so a Settings change to one
// option never brings Content or another option back. It keeps per-session
// choices Settings does not hold (saved false: Fresh profile, the pausing
// debugger) and a dependent off whose prerequisite was turned off here, names
// what changed, and keeps Advanced options as it was. Start names the
// revision it showed, which native compares.
const perSession = changes => Object.fromEntries(Object.entries(options(changes)).map(([key, value]) =>
  [key, {...value, saved: !['fresh_profile', 'shields_lists', 'native_debugger', 'light_recording', 'complete_recording'].includes(key)}]));
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession(), defaults: 4}));
panel.querySelector('#session-panel-advanced').click();
toggle('request_stacks');
toggle('document_start');
toggle('fresh_profile');
toggle('native_debugger');
radio('metadata').checked = true;
radio('metadata').dispatchEvent(new window.Event('change'));
// A redraw with the same revision (a Remove reply, a sharing change) keeps them.
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession(), defaults: 4}));
assert.equal(option('request_stacks').checked, false, 'a redraw keeps the researcher’s option');
assert.equal(radio('metadata').checked, true, 'a redraw keeps the researcher’s mode');
assert.equal(panel.querySelector('.session-panel-notice'), null, 'a redraw says nothing');
// Settings turns Wasm dispatch sampling off and Extension traffic on, turns
// Promise stacks on (whose Request stacks the researcher turned off here),
// and turns document-start off, as the researcher already did here.
const fromSettings = {wasm_dispatch: false, extension_traffic: true, promise_stacks: true, document_start: false};
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession(fromSettings), defaults: 5}));
assert.equal(radio('metadata').checked, true, 'a Settings change elsewhere keeps Metadata only');
assert.deepEqual(['wasm_dispatch', 'extension_traffic'].map(key => option(key).checked), [false, true],
  'the defaults Settings changed are taken');
assert.deepEqual(['request_stacks', 'document_start'].map(key => option(key).checked), [false, false],
  'what the researcher turned off here stays off');
assert.equal(option('promise_stacks').checked, false, 'a dependent stays off while the researcher has its prerequisite off');
assert.equal(option('fresh_profile').checked, true, 'Fresh profile stays the panel’s choice');
assert.equal(option('native_debugger').checked, true, 'the pausing debugger stays the panel’s choice');
assert(option('request_stacks'), 'Advanced options stays open');
const adoptedNotice = () => panel.querySelector('.session-panel-notice');
assert.equal(adoptedNotice()?.textContent, 'Settings changed the capture defaults: Wasm dispatch sampling off, Extension traffic on. '
  + 'The panel shows these changes; your other choices here are kept.', 'the notice names what changed');
assert.equal(adoptedNotice().getAttribute('role'), 'status', 'the change is announced, not an alert');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'});
assert.deepEqual(startOptions.at(-1), {...optionValues, request_stacks: false, document_start: false,
  wasm_dispatch: false, extension_traffic: true, fresh_profile: true, native_debugger: true},
  'Start sends the changed defaults with every other choice made here');
assert.equal(startDefaults.at(-1), 5, 'Start names the defaults revision it showed');
// Complete recording is a per-session choice like the pausing debugger:
// Settings never changes it and a redraw keeps it. Start names it only for a
// Content start, since it keeps request content, and a Metadata only start
// sends it off without changing what the researcher chose.
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession(), defaults: 9}));
panel.querySelector('#session-panel-advanced').click();
toggle('complete_recording');
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession({extension_traffic: true}), defaults: 10}));
assert.equal(option('complete_recording').checked, true, 'Settings changing another default keeps complete recording');
assert.equal(option('request_stacks').getAttribute('aria-disabled'), 'true', 'what it implies stays held after the redraw');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'content'});
assert.deepEqual(startOptions.at(-1), {...optionValues, complete_recording: true, request_stacks: true,
  wasm_dispatch: false, extension_traffic: true}, 'a Content start names complete recording and what it implies');
radio('metadata').checked = true;
radio('metadata').dispatchEvent(new window.Event('change'));
assert.equal(option('complete_recording'), null, 'Metadata only hides complete recording, which needs request content');
for (const key of ['request_stacks', 'wasm_dispatch', 'wasm_every_record']) {
  assert.equal(option(key).getAttribute('aria-disabled'), null, `nothing hidden holds ${key} in Metadata only`);
}
assert.equal(option('wasm_every_record').checked, false, 'Metadata only shows the choice made for it');
buttonNamed('Start Session').click();
await settle();
assert.equal(startOptions.at(-1).complete_recording, false, 'a Metadata only start never names it');
{
  const back = posted.length;
  radio('content').checked = true;
  radio('content').dispatchEvent(new window.Event('change'));
  toggle('light_recording');
  buttonNamed('Start Session').click();
  await settle();
  assert.equal(posted.length, back + 1);
  assert.deepEqual(startOptions.at(-1), {...optionValues, light_recording: true, wasm_dispatch: false, extension_traffic: true},
    'a Content start names light recording and no sampler');
  radio('metadata').checked = true;
  radio('metadata').dispatchEvent(new window.Event('change'));
  assert.equal(option('light_recording'), null, 'Metadata only hides light recording too');
  buttonNamed('Start Session').click();
  await settle();
  assert.equal(startOptions.at(-1).light_recording, false, 'a Metadata only start never names light recording');
  radio('content').checked = true;
  radio('content').dispatchEvent(new window.Event('change'));
  toggle('complete_recording');
  radio('metadata').checked = true;
  radio('metadata').dispatchEvent(new window.Event('change'));
}
assert.equal(startOptions.at(-1).wasm_every_record, false, 'nor what it would have turned on');
radio('content').checked = true;
radio('content').dispatchEvent(new window.Event('change'));
assert.equal(option('complete_recording').checked, true, 'the choice is kept for a Content start');
// A mode default that changes is taken when the panel still shows the old
// one, and a prerequisite taken off takes its dependent with it.
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {options: perSession({wasm_every_record: true}), defaults: 6}));
push(choose({state: 'empty', generation: 12, limit: 8, items: []},
  {mode: 'metadata', options: perSession({wasm_every_record: true, wasm_dispatch: false}), defaults: 7}));
assert.equal(radio('metadata').checked, true, 'a changed mode default is taken');
panel.querySelector('#session-panel-advanced').click();
assert.deepEqual(['wasm_dispatch', 'wasm_every_record'].map(key => option(key).checked), [false, false],
  'a prerequisite taken off takes its dependent with it');
assert.equal(adoptedNotice()?.textContent, 'Settings changed the capture defaults: Metadata only capture, Wasm dispatch sampling off, '
  + 'Every Wasm record off. The panel shows these changes; your other choices here are kept.');
// A change the panel already shows is still announced, with nothing taken.
push(choose({state: 'empty', generation: 12, limit: 8, items: []},
  {mode: 'metadata', options: perSession({wasm_every_record: false, wasm_dispatch: false}), defaults: 8}));
assert.equal(adoptedNotice()?.textContent, 'Settings changed the capture defaults; the choices here already match them.');
// Native refuses a Start sent before the page saw newer defaults; the refusal
// stays on screen and the panel still offers the choice.
answer = () => new Error('Settings changed the capture defaults, and the panel shows them now. Check them, then start again.');
buttonNamed('Start Session').click();
await settle();
assert(panel.querySelector('[role="alert"]')?.textContent.includes('Settings changed the capture defaults'), text());
assert.equal(buttonNamed('Start Session').disabled, false);
answer = () => ({ok: true});

// The title bar names a complete recording for the whole session, read from the
// session context, which says what the launcher gave Brave. Nothing is shown
// until it answers, for a session that is not one, for a stored or file
// workspace, or when the answer is not the session context.
{
  const label = document.getElementById('session-complete');
  assert(label, 'index.html declares the title bar label');
  assert.equal(label.hidden, true, 'the label starts hidden');
  assert.equal(label.textContent, 'Complete recording');
  const read = () => runInContext('__rebCompleteRecording', context)();
  const asked = [];
  const answerWith = body => { context.fetch = async url => { asked.push(url); return body; }; };
  const protocol = context.location.protocol;
  context.location.protocol = 'file:';
  answerWith({ok: true, json: async () => ({capture_options: {complete_recording: true}})});
  await read();
  assert.deepEqual(asked, [], 'a workspace that is not a live session asks nothing');
  assert.equal(label.hidden, true);
  context.location.protocol = 'reb:';
  await read();
  assert.deepEqual(asked, []);
  context.location.protocol = 'http:';
  for (const [body, shown] of [
    [{ok: true, json: async () => ({capture_options: {complete_recording: false}})}, false],
    [{ok: true, json: async () => ({capture_options: {complete_recording: 'yes'}})}, false],
    [{ok: true, json: async () => ({})}, false],
    [{ok: false, json: async () => ({capture_options: {complete_recording: true}})}, false],
    [{ok: true, json: async () => ({capture_options: {complete_recording: true}})}, true],
  ]) {
    label.hidden = true;
    answerWith(body);
    await read();
    assert.equal(label.hidden, !shown, JSON.stringify(body.ok));
  }
  assert.deepEqual([...new Set(asked)], ['/api/session/context']);
  for (const phrase of ['complete recording', 'much slower', 'a script can notice that', 'many gigabytes of disk', 'you own or may test']) {
    assert(label.title.includes(phrase), `the label says: ${phrase}`);
  }
  assert(label.getAttribute('aria-label').startsWith('Complete recording.'));
  // A light recording is named for what it is, never as a complete one.
  answerWith({ok: true, json: async () => ({capture_options: {complete_recording: false, light_recording: true}})});
  await read();
  assert.equal(label.hidden, false);
  assert.equal(label.textContent, 'Light recording');
  assert.match(label.title, /not the steps the code takes/);
  assert(label.getAttribute('aria-label').startsWith('Light recording.'));
  // Shields' filter lists, as the context says them. A session without the
  // record is not said to have been without lists.
  const lists = document.getElementById('session-lists');
  for (const [shields_lists, expected, state] of [
    [{state: 'off'}, 'Filter lists off', 'off'],
    [{state: 'loaded', default_list_version: '1.0.24557'}, 'Filter lists 1.0.24557', 'on'],
    [{state: 'loaded', default_list_version: '1.0.24557', custom_filters: 0, subscribed_lists: 0}, 'Filter lists 1.0.24557', 'on'],
    [{state: 'loaded', default_list_version: '1.0.24557', custom_filters: 1, subscribed_lists: 0}, 'Filter lists 1.0.24557 + 1 custom', 'on'],
    [{state: 'loaded', default_list_version: '1.0.24557', custom_filters: 3, subscribed_lists: 2},
      'Filter lists 1.0.24557 + 3 custom + 2 subscribed', 'on'],
    [{state: 'loaded', default_list_version: '1.0.24557', custom_filters: null, subscribed_lists: null}, 'Filter lists 1.0.24557', 'on'],
    [{state: 'not_confirmed', default_list_version: '1.0.24557'}, 'Filter lists not confirmed', 'unconfirmed'],
    [{state: 'loading', default_list_version: '1.0.24557'}, 'Filter lists not confirmed', 'unconfirmed'],
    [{state: 'unknown'}, null], [{state: 'toString'}, null], [undefined, null],
  ]) {
    answerWith({ok: true, json: async () => ({capture_options: {shields_lists}})});
    await read();
    assert.equal(lists.hidden, expected === null, JSON.stringify(shields_lists));
    if (expected === null) continue;
    assert.equal(lists.textContent, expected);
    assert.equal(lists.dataset.state, state);
    assert(lists.getAttribute('aria-label').startsWith(`${expected}. `));
    const {custom_filters:custom, subscribed_lists:subscribed} = shields_lists;
    assert.equal(lists.title.includes('The browser profile adds'), custom > 0, 'the profile’s own filters are named when it has any');
    if (custom === 1) assert.match(lists.title, /The browser profile adds 1 custom filter of its own\./);
    if (subscribed) assert.match(lists.title, /The browser profile adds 3 custom filters and 2 subscribed lists of its own\./);
  }
  context.location.protocol = protocol;
}

// An environment variable holds an option for the app run, above the panel's
// choice (macos/Preferences.swift): it is drawn held, stays reachable for its
// note, never changes, and holds what needs it off with it. The panel names
// no variable; Settings does.
const heldOptions = (changes = {}, held = []) => Object.fromEntries(Object.entries(options(changes))
  .map(([key, value]) => [key, {...value, held: held.includes(key)}]));
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 11, limit: 8, items: []},
  {options: heldOptions({request_stacks: false, browser_internal: true}, ['request_stacks', 'browser_internal'])}));
panel.querySelector('#session-panel-advanced').click();
for (const key of ['request_stacks', 'browser_internal', 'promise_stacks']) {
  assert.equal(option(key).getAttribute('aria-disabled'), 'true', `${key} is held`);
  assert.equal(option(key).disabled, false, `${key} stays reachable by Tab`);
  assert.equal(option(key).closest('label').dataset.held, 'true');
}
assert.equal(option('wasm_dispatch').getAttribute('aria-disabled'), null, 'an option nothing holds stays free');
assert(text().includes('Set for this app run when Origin Trace was opened; Settings shows how.'), text());
assert(!/REB_/.test(text()), 'a held option names no environment variable');
toggle('browser_internal');
assert.equal(option('browser_internal').checked, true, 'a held option does not change');
toggle('promise_stacks');
assert.equal(option('promise_stacks').checked, false, 'what needs a held-off option stays off');
assert.equal(option('request_stacks').checked, false);
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(startOptions.at(-1), {...optionValues, request_stacks: false, browser_internal: true},
  'Start sends the held values');
// REB_CAPTURE_REQUEST_CONTENT=0 holds Metadata only: Content cannot be chosen.
push({panel: 'hidden'});
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {mode: 'metadata', modeHeld: true,
  modeNote: 'Metadata only is held for this app run because REB_CAPTURE_REQUEST_CONTENT=0 is set.'}));
assert.equal(radio('content').disabled, true, 'a held mode disables Content');
assert.equal(radio('metadata').checked, true);
radio('content').checked = true;
radio('content').dispatchEvent(new window.Event('change'));
push(choose({state: 'empty', generation: 12, limit: 8, items: []}, {mode: 'metadata', modeHeld: true,
  modeNote: 'Metadata only is held for this app run because REB_CAPTURE_REQUEST_CONTENT=0 is set.'}));
assert.equal(radio('metadata').checked, true, 'a redraw keeps the held mode');
buttonNamed('Start Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'start', mode: 'metadata'}, 'a held mode starts Metadata');

// Data sharing rides on every state: the titlebar names it while the session
// on screen has it on, and the label opens Settings.
const sharingLabel = document.getElementById('session-sharing');
const localOnlyMark = document.getElementById('local-only');
assert(sharingLabel, 'index.html declares the data sharing label');
assert(localOnlyMark, 'index.html declares the Local only mark');
assert.equal(sharingLabel.hidden, true, 'hidden until native says sharing is on');
assert.equal(localOnlyMark.hidden, false, 'the status bar says Local only while sharing is off');
push({panel: 'hidden', sharing: {on: true, saved: true}});
assert.equal(sharingLabel.hidden, false, 'the titlebar names data sharing while it is on');
assert.equal(localOnlyMark.hidden, true, 'Local only is not claimed while data sharing is on');
assert.equal(sharingLabel.textContent, 'Data sharing on');
assert.match(sharingLabel.title, /model provider/);
assert.match(sharingLabel.getAttribute('aria-label'), /^Data sharing on\. /);
sharingLabel.click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'openSettings'}, 'the label opens Settings');
push({panel: 'hidden', sharing: {on: false, saved: true}});
assert.equal(sharingLabel.hidden, true, 'a session without sharing shows no label');
assert.equal(localOnlyMark.hidden, false, 'Local only returns once sharing is off');
push({panel: 'hidden'});
assert.equal(sharingLabel.hidden, true, 'a state without sharing changes nothing');
assert.equal(localOnlyMark.hidden, false);

// A session that ended after it started, with its folder: Review Session opens
// its evidence, Start Again repeats the choices. A close the researcher chose
// is not drawn as a fault.
const ended = `Brave was closed, so the live session ended. Its evidence stays in /tmp/sessions/42 ${hostile}.`;
push({panel: 'failed', mode: 'content', modes, options: options(),
  failure: {title: 'Live session ended', message: ended, afterStartup: true, reviewable: true, endedNormally: true}});
assert.equal(panel.dataset.state, 'failed');
assert.equal(panel.querySelector('#session-panel-title').textContent, 'Live session ended');
assert.equal(panel.querySelector('#session-panel-failure').textContent, ended, 'the cause is shown as text');
assert.equal(panel.querySelectorAll('img').length, 0);
assert.equal(panel.querySelector('#session-panel-failure').dataset.tone, 'ended');
assert.equal(panel.querySelector('.session-panel-head').dataset.tone, undefined, 'a chosen end has no error tone');
assert(text().includes('Review Session opens its evidence in the offline workspace, in place of this ended workspace'));
assert(text().includes('Start Again starts a new session with the same choices.'));
assert.deepEqual([...panel.querySelectorAll('footer button')].map(button => button.textContent), ['Start Again', 'Review Session']);
buttonNamed('Review Session').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'review'});
buttonNamed('Start Again').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'retry'});
// A fault after startup is reviewable too, and keeps the error tone.
push({panel: 'failed', mode: 'content', modes, options: options(), failure: {title: 'Live session ended',
  message: 'The event broker exited with status 1, so the live session closed.', afterStartup: true, reviewable: true, endedNormally: false}});
assert.equal(panel.querySelector('#session-panel-failure').dataset.tone, undefined);
assert.equal(panel.querySelector('.session-panel-head').dataset.tone, 'error');
assert(buttonNamed('Review Session') && buttonNamed('Start Again'));
// Without its folder, an ended session offers Retry and Continue Offline.
push({panel: 'failed', mode: 'content', modes, options: options(), failure: {title: 'Live session ended',
  message: 'The live capture coordinator stopped unexpectedly.', afterStartup: true, reviewable: false, endedNormally: false}});
assert.deepEqual([...panel.querySelectorAll('footer button')].map(button => button.textContent), ['Continue Offline', 'Retry']);
// A session that ran with the pausing debugger experiment: Start Again and
// Retry start a new session, which native starts without it, and the panel
// says so. A start that never ran keeps it for its Retry, and says nothing.
const dropped = 'The new session starts without the pausing debugger experiment; choose it again in New Live Session to pause a page.';
assert(!text().includes(dropped), 'nothing is said when the experiment was off');
push({panel: 'failed', mode: 'content', modes, options: options({native_debugger: true}),
  failure: {title: 'Live session ended', message: ended, afterStartup: true, reviewable: true, endedNormally: true}});
assert(text().includes('Start Again starts a new session with the same choices.') && text().includes(dropped),
  'Start Again after a session with the experiment says it is not carried over');
push({panel: 'failed', mode: 'content', modes, options: options({native_debugger: true}), failure: {title: 'Live session ended',
  message: 'The live capture coordinator stopped unexpectedly.', afterStartup: true, reviewable: false, endedNormally: false}});
assert(text().includes(dropped), 'Retry after a session that ran says the same');
push({panel: 'failed', mode: 'content', modes, options: options({native_debugger: true}),
  failure: {title: 'Live session unavailable', message: 'Brave did not start.', afterStartup: false, reviewable: false, endedNormally: false}});
assert(!text().includes(dropped), 'a Retry of a start that never ran keeps the experiment');

// Native's states come as the answers to one request the page keeps waiting,
// started by its first request to native; states posted together arrive in order.
assert(outbox.waiting, 'the page keeps a request for states waiting');
await publish(choose(saved(4, [])), {panel: 'failed', mode: 'content', modes, options: options(),
  failure: {title: 'Live session unavailable', message: 'Brave did not start.', afterStartup: false, reviewable: false, endedNormally: false}});
assert.equal(panel.dataset.state, 'failed', 'the states native posted are drawn in order');
assert.equal(panel.querySelector('#session-panel-failure').textContent, 'Brave did not start.');
assert(outbox.waiting, 'the page asks again once it has the answer');
assert.equal(outbox.pages.size, 1, 'the page names itself the same in every request');
// A refusal, as native gives a document it saw leave, ends the wait; the next
// request to native starts it again.
const waits = outbox.requests;
outbox.waiting.reject(new Error('This document is no longer the application’s.'));
outbox.waiting = null;
await settle();
assert.equal(outbox.requests, waits, 'a refused wait is not asked again by itself');
buttonNamed('Retry').click();
await settle();
assert.deepEqual(posted.at(-1), {op: 'retry'});
assert.equal(outbox.requests, waits + 1, 'a request to native starts the wait again');
assert(outbox.waiting);

push({panel: 'hidden'});
assert.equal(panel.hidden, true);
assert.equal(panel.children.length, 0);
await settle();

// With no session the sidebar's state gives way to the button that opens the
// choices, in a window where native says it can. The backend answers `idle` for
// a session opened from a folder too, which is not an empty window.
{
  const start = document.getElementById('session-start'), capture = document.getElementById('capture-state');
  const shell = (mode, events = 0) => runInContext(`state.sessionMode = '${mode}'; state.events = Array.from({length: ${events}}, () => ({})); renderShellStatus();`, context);
  const offered = () => { assert.equal(capture.hidden, !start.hidden, 'one of the two is shown'); return !start.hidden; };
  assert.equal(offered(), false, 'nothing is offered before native speaks for it');
  shell('idle');
  assert.equal(offered(), false, 'a window without the native bridge, or whose app cannot start, keeps the state');
  push({panel: 'hidden', canStart: true});
  assert.equal(offered(), true, 'an empty window offers a session');
  assert.equal(start.tagName, 'BUTTON'); assert.equal(start.getAttribute('type'), 'button');
  assert.equal(start.querySelector('.nav-label').textContent, 'Start a session', 'it says what it does');
  assert.match(start.getAttribute('aria-label'), /Start a session\. No session is open\./, 'and the collapsed sidebar\'s icon says both');
  assert(start.closest('.sidebar-head'), 'it stands where the state stood');
  answer = () => ({ok: true});
  start.click(); await settle();
  assert.deepEqual(posted.at(-1), {op: 'new'}, 'it asks for what New Live Session does, and starts nothing itself');
  push({panel: 'choose', mode: 'content', modes, sites: {state: 'empty', generation: 20, limit: 8, items: []}, canStart: false});
  assert.equal(offered(), false, 'the open choices are the way on');
  push({panel: 'hidden', canStart: true}); assert.equal(offered(), true, 'Continue Offline leads back to it');
  shell('idle', 2); assert.equal(offered(), false, 'a session opened from a folder keeps its state');
  shell('live'); assert.equal(offered(), false, 'so does a live one');
  shell('idle'); push({panel: 'hidden', canStart: false}); assert.equal(offered(), false, 'a session that runs offers no other');
  // A refusal is native's to explain with its next state; nothing is thrown.
  push({panel: 'hidden', canStart: true}); answer = () => new Error('A session is already open or starting.');
  start.click(); await settle();
  answer = () => ({ok: true});
  push({panel: 'hidden', canStart: false}); shell('preview');
}
assert.deepEqual(asyncErrors, [], 'no unhandled rejection');
release();

// Native owns the decision: every choice the page can send is checked there.
const native = readFileSync(new URL('../apps/research-ui/macos/SessionPanel.swift', import.meta.url), 'utf8');
// A script native ran in the page would take the activation of a click it
// landed in; states go only as answers to the page's request (NativePageOutbox).
assert.doesNotMatch(native, /callAsyncJavaScript|evaluateJavaScript/, 'native runs no script in the page');
for (const op of ['state', 'new', 'start', 'retry', 'review', 'offline', 'removeSite', 'clearSites', 'openSettings']) {
  assert(native.includes(`case "${op}"`) || native.includes(`"${op}"`), `native handles ${op}`);
}
// A start is accepted only through LivePanelStart.parse, whose rules (the mode
// and no other key) tools/check-live-session-failure.swift runs.
assert(!/body\["keychain"\]/.test(native), 'native reads no Keychain value from the page');
assert.match(native, /if let modeNote \{ value\["modeNote"\] = modeNote \}/, 'native publishes why the mode is preselected');
const startCase = native.slice(native.indexOf('case "start":'), native.indexOf('case "retry":'));
assert.match(startCase, /switch LivePanelStart\.parse\(start\)/, 'native parses the rest of a start with the shared rules');
assert.match(startCase, /LiveSessionOptions\.parse\(start\.removeValue\(forKey: "options"\)\)/, 'native parses the options with their own rules');
assert.match(startCase, /accept\(\.start\(start\.mode, chosen\)\)/, 'native starts with the parsed mode and options only');
assert.doesNotMatch(startCase, /body\[/, 'the start case reads nothing from the page but through the parser');
const coordinator = readFileSync(new URL('../apps/research-ui/macos/LiveSessionCoordinator.swift', import.meta.url), 'utf8');
assert.match(coordinator, /isSubset\(of: \["op", "mode"\]\)/, 'the parser refuses any other key');
// Start a session is the page's New Live Session, guarded twice: only without a
// session, and only while no panel is open.
const newCase = native.slice(native.indexOf('case "new":'), native.indexOf('case "start":'));
assert.match(newCase, /guard content == \.hidden, canStart else/);
assert.match(native, /value\["canStart"\] = canStart && content == \.hidden/, 'every state says whether a session can be started');
assert.match(readFileSync(new URL('../apps/research-ui/macos/OriginTraceApp+LiveSession.swift', import.meta.url), 'utf8'),
  /case \(\.new, \.hidden\):\s+guard !liveSessionCoordinator\.isRunning else \{ return \}\s+newLiveSession\(nil\)/, 'and it opens the menu item\'s choices');
// No content size or media switch remains in the app or the launcher.
const launcher = await readLiveSessionLauncher();
for (const [name, source] of [['the app', coordinator + native], ['the launcher', launcher]]) {
  assert.doesNotMatch(source, /BUDGET_MIB|budget_mib|CAPTURE_RESPONSE_MEDIA|response_media|ContentLimits/, `${name} names no content limit`);
}
console.log('PASS session panel: states from native as the answers to the page’s one waiting request, start choices with the alert’s wording, no Keychain option, saved sites as text, Remove and Clear All by generation, '
  + 'Start with the page selection, a refused choice kept on screen, starting, unavailable and ended states with Retry and Continue Offline, '
  + 'Content naming the disk reserve and no size or media choice, a start that names only its mode, and no content limit left in the app or launcher '
  + '(offline DOM model; rendered layout, focus and the real bridge are in the rendered harness)');
// Settings shows each saved option with the panel's own sentence.
{
  const read = path => readFileSync(new URL(`../apps/research-ui/${path}`, import.meta.url), 'utf8');
  const swift = read('macos/LiveSessionOptions.swift');
  const start = swift.indexOf('static let details');
  const table = swift.slice(start, swift.indexOf('\n  ]\n', start)).replace(/"\n\s*\+ "/g, '');
  const settings = Object.fromEntries([...table.matchAll(/^ {4}"(\w+)": "(.*)",$/gm)].map(([, key, words]) => [key, words]));
  const saved = [...swift.matchAll(/^ {4}\("(\w+)", \\\.\w+, "REB_/gm)].map(([, key]) => key).filter(key => key !== 'fresh_profile');
  assert.deepEqual(Object.keys(settings).sort(), saved.sort(), 'Settings explains every saved option');
  const source = read('session_panel.js');
  for (const [key, words] of Object.entries(settings)) {
    assert(source.includes(`key: '${key}'`) && source.includes(`detail: '${words}'`), `Settings and the start panel say the same of ${key}`);
  }
}

console.log('PASS session panel options: the profile choice with the research profile folder as text, Advanced options collapsed '
  + 'with a changed count, native values and defaults, the promise-stack dependency, Canvas images only for Content, every option sent '
  + 'with Start, and an ended session with Review Session and Start Again, neutral when the researcher ended it (offline DOM model)');
