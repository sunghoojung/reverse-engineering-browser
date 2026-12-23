#!/usr/bin/env node
// The status bar's completeness chip for an ended session, through the
// production read (noteSessionCompleteness), the model that words the verdict
// (completenessStatusChip), the status bar's render function and the shared
// chips module in a LinkeDOM document. It is a function model, not rendered
// UI: make rendered-ui-check covers the packaged window, its layout and focus.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {runInNewContext} from 'node:vm';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const read = name => readFile(new URL(`../apps/research-ui/${name}`, import.meta.url), 'utf8');
const [chipsSource, appState, app] = await Promise.all([read('evidence_chips.js'), read('app_state.js'), readResearchUiApp()]);
const models = evidenceModelsSource();
const section = (start, end) => {
  const first = app.indexOf(start), last = app.indexOf(end, first);
  assert(first >= 0 && last > first, `Missing production boundary: ${start}`);
  return app.slice(first, last);
};
const reading = section('      function endedSessionShown(', '      // Redraws the views that show evidence times');
const rendering = section('      function renderStatusCompleteness(', '      // The gap chip covers');

// The real initial state, so a new field cannot be missing from it.
const stub = () => ({});
const initialState = () => runInNewContext(`${appState};state`, {
  location: {search: '', protocol: 'http:'}, URLSearchParams, Map, Set,
  document: {querySelector: stub, querySelectorAll: () => [], documentElement: {classList: {add() {}}}}
});

const cause = (code, certainty, message, count) => ({code, certainty, message, ...(count === undefined ? {} : {count})});
const answer = (verdict, causes = [], qualifier = null) => ({protocol_version: 1, verdict, qualifier, capture: 'recorded', causes});

function harness() {
  const {window, document} = parseHTML('<!doctype html><html><body><footer><span id="completeness-status" hidden></span></footer></body></html>');
  Object.defineProperty(document, 'activeElement', {get: () => document.body, configurable: true});
  const state = initialState();
  state.sessionMode = 'live';
  const slot = document.getElementById('completeness-status');
  const requests = [];
  const timers = [];
  const fetch = (path, options = {}) => new Promise((resolve, reject) => {
    requests.push({path, options, resolve, reject});
  });
  const context = {
    state, elements: {completeness: slot}, window, document, fetch, setTimeout: (run, ms) => { timers.push({run, ms}); return timers.length; },
    clearTimeout() {}, AbortSignal: {timeout: () => new AbortController().signal}, navigator: {}, TextEncoder, TextDecoder, TypeError, Error
  };
  runInNewContext(chipsSource, context);
  const api = runInNewContext(`${models}\n${reading}\n${rendering}\n;({noteSessionCompleteness, renderStatusCompleteness, completenessStatusChip, isCompletenessAnswer})`, context);
  const reply = (request, value, status = 200) => request.resolve({ok: status < 400, status,
    json: async () => (typeof value === 'string' ? JSON.parse(value) : value)});
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const chip = () => slot.querySelector('.ev-chip');
  const panel = () => document.getElementById(chip().getAttribute('aria-controls'));
  return {state, api, slot, requests, timers, reply, settle, chip, panel, document, chips: context.RebEvidenceChips};
}

// The certainty headings of a panel, and a row label's tooltip: the raw code and the backend's message.
const groupsOf = panel => [...panel.querySelectorAll('.ev-panel-group')].map(group => group.textContent);
const rawOf = (t, label) => t.document.getElementById(label.querySelector('button').getAttribute('aria-describedby')).textContent;

const passed = [];
const pass = name => passed.push(name);

// A session that is not ended has no verdict to show, and asks for none.
{
  const t = harness();
  t.api.renderStatusCompleteness();
  assert.equal(t.requests.length, 0, 'a live session reads no verdict');
  assert.equal(t.slot.hidden, true);
  assert.equal(t.slot.children.length, 0);
  // Stored evidence with no live session has no capture to judge, ended or not.
  for (const mode of ['idle', 'demo', 'preview']) {
    t.state.sessionMode = mode;
    t.state.sessionEnded = true;
    t.api.renderStatusCompleteness();
    assert.equal(t.requests.length, 0, `${mode}: nothing is read`);
    assert.equal(t.slot.hidden, true, mode);
  }
  pass('a session that is not ended, or that is not a live session, shows no chip and reads nothing');
}

// Each verdict in plain words, in a tone, with what is missing worst first.
const words = [
  ['complete', 'Capture complete', 'ok', []],
  // Left out on purpose reads as whole: the same word and tone as complete, never a warning.
  ['complete_with_named_exclusions', 'Capture complete', 'ok', [cause('captures_disabled', 'exclusion', 'Browser-internal evidence is off.', '2')]],
  ['unproven', 'Not proven complete', 'limit', [cause('browser_end_missing', 'unproven', 'The browser did not report its final counts.', '2')]],
  ['incomplete', 'Capture incomplete', 'loss', [cause('queue_drops', 'loss', 'The browser dropped events.', '12')]]
];
for (const [verdict, text, tone, causes] of words) {
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  assert.equal(t.requests.length, 1);
  assert.equal(t.requests[0].path, '/api/session/completeness');
  assert.equal(t.slot.hidden, false, 'the slot shows while the read is out');
  assert.equal(t.chip().textContent, 'Checking completeness…', 'the read in flight is named');
  assert.equal(t.chip().dataset.tone, 'neutral');
  t.reply(t.requests[0], answer(verdict, causes));
  await t.settle();
  assert.equal(t.state.completeness.status, 'ready');
  assert.equal(t.chip().textContent, text, verdict);
  assert.equal(t.chip().dataset.tone, tone, verdict);
  assert.equal(t.chip().getAttribute('aria-label'), `Capture completeness: ${text.toLowerCase()}${verdict === 'complete_with_named_exclusions' ? ', what was left out on purpose is listed in its panel' : ''}`);
  assert.equal(t.slot.hidden, false);
  t.chip().click();
  const panel = t.panel();
  assert.equal(panel.hidden, false, `${verdict}: the chip opens its panel`);
  assert.equal(panel.querySelector('.ev-panel-title').textContent, 'Capture completeness');
  assert.equal(panel.querySelectorAll('.ev-panel-row').length, causes.length, verdict);
  assert(panel.querySelector('.ev-panel-lede').textContent.length > 20, 'the panel says in a sentence what the word means');
  // The record is read once: more renders and polls ask for nothing.
  t.api.renderStatusCompleteness();
  t.api.noteSessionCompleteness();
  assert.equal(t.requests.length, 1, 'an ended session is read once');
}
pass('each verdict has a plain phrase, a tone and a panel; the record is read once');

// What was left out on purpose is not a warning: a session with only named exclusions reads whole,
// in the same word and tone as a complete one, and what was left out is one click away, in no
// warning tone, each row labeled as left out on purpose with its exact count.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  t.reply(t.requests[0], answer('complete_with_named_exclusions', [
    cause('captures_disabled', 'exclusion', 'Browser-internal evidence and extension traffic are off.', '2'),
    cause('capture_limits', 'exclusion', 'A function deny list narrowed the Wasm samples.', '18446744073709551615')
  ]));
  await t.settle();
  const whole = harness();
  whole.state.sessionEnded = true;
  whole.api.renderStatusCompleteness();
  whole.reply(whole.requests[0], answer('complete'));
  await whole.settle();
  assert.equal(t.chip().textContent, whole.chip().textContent, 'the same word as a session that left nothing out');
  assert.equal(t.chip().dataset.tone, whole.chip().dataset.tone, 'the same tone');
  assert.equal(t.chip().dataset.tone, 'ok');
  t.chip().click();
  const panel = t.panel();
  const rows = [...panel.querySelectorAll('.ev-panel-row')];
  assert.deepEqual(rows.map(row => row.querySelector('.ev-panel-label').textContent), ['Captures that were switched off', 'Limits set for this session']);
  assert.deepEqual(groupsOf(panel), ['Left out on purpose']);
  assert.deepEqual(rows.map(row => row.dataset.tone ?? ''), ['', ''], 'no row is in a warning tone');
  assert.equal(rows[1].querySelector('.ev-panel-count').textContent, new Intl.NumberFormat().format(18446744073709551615n));
  assert(/Nothing is missing/.test(panel.querySelector('.ev-panel-lede').textContent), 'the panel says nothing is missing');
  assert(!/Missing|Not proven/.test(panel.textContent), 'nothing in the panel reads as a loss or as unproven');
  pass('a session with only named exclusions reads whole, never as a warning, with what was left out one click away');
}

// What is missing: worst first, never by colour alone, counts exact, text only.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  const hostile = '<img src=x onerror=alert(1)> <b>bold</b>';
  t.reply(t.requests[0], answer('incomplete', [
    cause('capture_limits', 'exclusion', 'The session stopped at its time limit.'),
    cause('browser_end_missing', 'unproven', hostile, '3'),
    cause('queue_drops', 'loss', 'The browser dropped events.', '18446744073709551615'),
    cause('broker_refusals', 'loss', 'The broker refused records.', 'many')
  ], 'stored files present, contents not checked'));
  await t.settle();
  t.chip().click();
  const panel = t.panel();
  const rows = [...panel.querySelectorAll('.ev-panel-row')];
  assert.deepEqual(rows.map(row => row.querySelector('.ev-panel-label').textContent), [
    'Records dropped', 'Records refused', 'A process sent no final counts', 'Limits set for this session'],
  'losses first, then what is not shown, then what was left out on purpose, each in order of the answer');
  assert.deepEqual(groupsOf(panel), ['Missing', 'Not proven', 'Left out on purpose']);
  assert.deepEqual(rows.map(row => row.dataset.tone ?? ''), ['loss', 'loss', 'limit', '']);
  assert.equal(rows[0].querySelector('.ev-panel-count').textContent, new Intl.NumberFormat().format(18446744073709551615n), 'a uint64 count stays exact');
  assert.equal(rows[1].querySelector('.ev-panel-count'), null, 'a count that is not a number is not shown');
  assert.equal(rows[2].querySelector('.ev-panel-detail').textContent, hostile, 'a captured value is text');
  assert.equal(panel.querySelector('img'), null, 'a captured value is never markup');
  assert.equal(panel.querySelector('b'), null);
  assert.equal(panel.querySelector('.ev-panel-note').textContent, 'Stored files present, contents not checked.',
    'an answer that did not read the stored files back says so');
  assert.equal(t.chip().getAttribute('aria-label'), 'Capture completeness: capture incomplete, stored files present, contents not checked');
  pass('the panel lists losses before what is not shown before exclusions, by label and tone, counts exact, text only, qualifier named');
}

// A complete recording's causes (protocol/capture-completeness-v1.md, "The complete recording") need no
// code of their own in the page: a lost recording is one row of losses with the verifier's own words, a
// recording that is not judged is never worded as a loss, and the browser's own pages are left out on
// purpose, in no warning tone. A whole recording adds only the note that the decoder was not run.
{
  const verifier = 'The complete recording lost page execution: the verifier reports: the manifest is not closed, so the recorder had not stored every stream; 1 of 3 streams are not whole (first: stream 2, main thread of process 502, gave_up: condition 1); the browser reported 2 gap events that a renderer ran without a ring or a probe (recording_rings_unavailable 2). Nothing a missing renderer or stream ran is in it.';
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  t.reply(t.requests[0], answer('incomplete', [
    cause('recording_renderers_excluded', 'exclusion', '2 renderer processes have no recording stream, on purpose.', '2'),
    cause('recording_report_stale', 'unproven', 'The recording\'s verification report is not the report of the recording on disk.'),
    cause('recording_incomplete', 'loss', verifier, '2')
  ]));
  await t.settle();
  t.chip().click();
  const rows = [...t.panel().querySelectorAll('.ev-panel-row')];
  assert.deepEqual(rows.map(row => row.querySelector('.ev-panel-label').textContent),
    ['The recording is not whole', 'The recording\'s check is out of date', 'The browser\'s own pages, in the recording']);
  assert.deepEqual(groupsOf(t.panel()), ['Missing', 'Not proven', 'Left out on purpose']);
  assert.deepEqual(rows.map(row => row.dataset.tone ?? ''), ['loss', 'limit', '']);
  assert.equal(rows[0].querySelector('.ev-panel-detail').textContent, verifier.replace('gave_up', 'gave up').replace('recording_rings_unavailable', 'recording rings unavailable'),
    'the verifier\'s reasons and the events are in the one row, their names as words');
  assert.equal(rawOf(t, rows[0]), `recording_incomplete: ${verifier} Click to copy recording_incomplete.`, 'the tooltip has the message as it is');
  assert.equal(rows[0].querySelector('.ev-panel-count').textContent, '2');
  const pending = harness();
  pending.state.sessionEnded = true;
  pending.api.renderStatusCompleteness();
  pending.reply(pending.requests[0], answer('unproven', [
    cause('recording_not_judged_yet', 'unproven', 'The recording is not judged yet: the session or its recorder is still running.')]));
  await pending.settle();
  assert.equal(pending.chip().dataset.tone, 'limit', 'a recording not judged yet is not shown as a loss');
  assert.equal(pending.chip().textContent, 'Not proven complete');
  const whole = harness();
  whole.state.sessionEnded = true;
  whole.api.renderStatusCompleteness();
  whole.reply(whole.requests[0], answer('complete', [], 'recording checked by conditions 1 to 4 of its contract, not by the decoder'));
  await whole.settle();
  whole.chip().click();
  assert.equal(whole.chip().dataset.tone, 'ok');
  assert.equal(whole.panel().querySelectorAll('.ev-panel-row').length, 0, 'a whole recording adds no row');
  assert.equal(whole.panel().querySelector('.ev-panel-note').textContent, 'Recording checked by conditions 1 to 4 of its contract, not by the decoder.');
  const qualifier = 'recording checked by conditions 1 to 4 of its contract and for inputs marked as not kept, not by the decoder';
  const light = harness();
  light.state.sessionEnded = true;
  light.api.renderStatusCompleteness();
  light.reply(light.requests[0], answer('complete_with_named_exclusions', [
    cause('recording_steps_not_recorded', 'exclusion', 'The session was started as a light recording.')], qualifier));
  await light.settle();
  light.chip().click();
  assert.equal(light.panel().querySelector('.ev-panel-note').textContent, 'Recording checked by conditions 1 to 4 of its contract and for inputs marked as not kept, not by the decoder.');
  pass('the causes of a complete recording read as a loss, as not shown, as left out on purpose or as whole with the decoder\'s limit named, in the page\'s existing rows, and a light recording says its inputs were judged');
}

// Every cause is listed, however many there are: the panel is the one place that names them.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  const many = Array.from({length: 15}, (_, index) => cause(`cause_${index}`, 'unproven', `Cause ${index}.`));
  t.reply(t.requests[0], answer('unproven', many));
  await t.settle();
  t.chip().click();
  const rows = [...t.panel().querySelectorAll('.ev-panel-row')];
  assert.equal(rows.length, 15);
  assert.equal(rows[14].querySelector('.ev-panel-label').textContent, 'Cause 14', 'a code this page does not know reads as its own words');
  assert.equal(t.panel().querySelector('.ev-panel-note'), null);
  pass('every cause is listed, a code this page does not know as its own words');
}

// Every code of the contract's table has plain words here, so a new one is not missed.
{
  const contract = await readFile(new URL('../protocol/capture-completeness-v1.md', import.meta.url), 'utf8');
  const table = contract.slice(contract.indexOf('\n## Cause codes'), contract.indexOf('\n## Numbers two parts both know'));
  const codes = [...table.matchAll(/^\| (`[a-z0-9_`, ]+`) \| (loss|unproven|exclusion) \|/gm)]
    .flatMap(([, names, certainty]) => [...names.matchAll(/`([a-z0-9_]+)`/g)].map(([, code]) => [code, certainty]));
  assert(codes.length > 90, `the contract's cause table was read: ${codes.length}`);
  const {breakdown} = harness().api.completenessStatusChip({status: 'ready', answer: answer('incomplete',
    codes.map(([code, certainty]) => cause(code, certainty, `Message of ${code}.`)))});
  const labels = new Map(Array.from(breakdown.rows, row => [row.raw.copy, row.label]));
  const own = code => `${code[0].toUpperCase()}${code.slice(1)}`.replaceAll('_', ' ');
  for (const [code] of codes) {
    assert(labels.has(code), `${code} is listed and copies its own name`);
    if (!code === 'broker_refusals') assert.notEqual(labels.get(code), own(code), `${code} has plain words of its own (COMPLETENESS_CAUSES)`);
    assert.doesNotMatch(labels.get(code), /\bbroker|\breceiver|\bmanifest|\bstream|\bstore\b/i, `${code} names no part of this program`);
  }
  pass('every cause code of the contract has plain words of its own, with the code in its tooltip');
}

// The backend has one cause per named gap reason. They are one row per kind of loss, in the words of
// the gap chip beside this one, with each reason's name in the tooltip.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  const named = (reason, count, code = 'named_gap', certainty = 'loss') => ({...cause(code, certainty, `${reason} in vm.`, count), category: 'vm', reason});
  t.reply(t.requests[0], answer('incomplete', [named('native_wasm_dispatch_module_unbound', '631'), named('native_wasm_dispatch_document_unavailable', '9'),
    named('native_wasm_dispatch_function_budget_incomplete', '18'), named('native_wasm_dispatch_filtered', '4', 'sample_policy_excluded', 'exclusion'),
    cause('artifact_capture_failed', 'loss', 'Artifact captures failed (capture_backpressure).', '2')]));
  await t.settle();
  t.chip().click();
  const rows = [...t.panel().querySelectorAll('.ev-panel-row')].map(row => [row.querySelector('.ev-panel-label').textContent, row.querySelector('.ev-panel-count').textContent]);
  assert.deepEqual(rows, [['VM records lost', '640'], ['VM steps skipped', '18 times'], ['Scripts, modules or buffers not stored', '2'], ['VM steps filtered out', '4 times']]);
  const label = t.panel().querySelector('.ev-panel-label');
  assert.match(rawOf(t, label), /^native_wasm_dispatch_module_unbound ×631, native_wasm_dispatch_document_unavailable ×9/);
  for (const words of t.panel().querySelectorAll('.ev-panel-label, .ev-panel-detail')) assert.doesNotMatch(words.textContent, /[a-z]_[a-z]/, 'no raw name is in the words themselves');
  pass('named gaps are one row per kind of loss in plain words, each reason in the tooltip');
}

// A read that fails says so, keeps the evidence untouched and is tried again.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  t.reply(t.requests[0], {error: 'busy'}, 503);
  await t.settle();
  assert.equal(t.state.completeness.status, 'failed');
  assert.equal(t.chip().textContent, 'Completeness not read');
  assert.equal(t.chip().dataset.tone, 'neutral', 'a failed read is not a verdict');
  assert.equal(t.chip().getAttribute('aria-label'), 'Capture completeness could not be read');
  assert.match(t.state.completeness.reason, /503/);
  assert.equal(t.chip().querySelector('.ev-chip-chevron'), null, 'a chip without a verdict opens no panel');
  assert.equal(t.requests.length, 1, 'no second read inside 30 seconds');
  t.api.noteSessionCompleteness();
  assert.equal(t.requests.length, 1);
  assert.equal(t.timers.at(-1).ms, 30500, 'the retry is scheduled');
  // Malformed answers fail the same way: a body that is no record, or a verdict no one defined.
  t.state.completeness.at -= 31000;
  t.timers.at(-1).run();
  assert.equal(t.requests.length, 2, 'the retry reads again');
  t.reply(t.requests[1], {verdict: 'complete-ish', causes: []});
  await t.settle();
  assert.equal(t.state.completeness.status, 'failed');
  assert.match(t.state.completeness.reason, /not a completeness record/);
  t.state.completeness.at -= 31000;
  t.api.noteSessionCompleteness();
  assert.equal(t.requests.length, 3);
  t.reply(t.requests[2], answer('complete'));
  await t.settle();
  assert.equal(t.chip().textContent, 'Capture complete', 'the retry that works shows the verdict');
  pass('a failed or malformed read is named and not a verdict, and is retried after 30 seconds');
}

// While the backend's event index is behind the store it answers unproven with the one cause
// index_behind. That is not a verdict, so the chip keeps saying it is checking and the read is made
// again after 2 seconds, until the cause is gone; the verdict that follows is then kept.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  const behind = () => answer('unproven', [cause('index_behind', 'unproven', 'The event index covers part of the store.')]);
  t.reply(t.requests[0], behind());
  await t.settle();
  assert.equal(t.state.completeness.status, 'loading', 'an index_behind answer is not read as a verdict');
  assert.equal(t.state.completeness.answer, null);
  assert.equal(t.chip().textContent, 'Checking completeness…');
  assert.equal(t.chip().dataset.tone, 'neutral');
  assert.equal(t.chip().querySelector('.ev-chip-chevron'), null, 'it opens no panel of unproven causes');
  assert.equal(t.slot.hidden, false);
  assert.equal(t.timers.at(-1).ms, 2100, 'the next read is scheduled for 2 seconds on');
  t.api.noteSessionCompleteness();
  assert.equal(t.requests.length, 1, 'no second read inside the 2 seconds');
  // The wait passes: it is read again, and again while the index is still behind.
  t.state.completeness.waitUntil = 0;
  t.timers.at(-1).run();
  assert.equal(t.requests.length, 2, 'the read is made again');
  t.reply(t.requests[1], behind());
  await t.settle();
  assert.equal(t.chip().textContent, 'Checking completeness…', 'still behind: still checking');
  t.state.completeness.waitUntil = 0;
  t.api.noteSessionCompleteness();
  assert.equal(t.requests.length, 3);
  // The index caught up: the answer is a verdict and is read once from here on.
  t.reply(t.requests[2], answer('complete'));
  await t.settle();
  assert.equal(t.state.completeness.status, 'ready');
  assert.equal(t.chip().textContent, 'Capture complete');
  t.api.noteSessionCompleteness();
  t.api.renderStatusCompleteness();
  assert.equal(t.requests.length, 3, 'a verdict is not read again');
  // An index_behind cause beside others is still not a verdict.
  const mixed = harness();
  mixed.state.sessionEnded = true;
  mixed.api.renderStatusCompleteness();
  mixed.reply(mixed.requests[0], answer('unproven', [cause('browser_end_missing', 'unproven', 'No end record.'),
    cause('index_behind', 'unproven', 'Behind.')]));
  await mixed.settle();
  assert.equal(mixed.chip().textContent, 'Checking completeness…');
  // Leaving the session while it waits drops the wait, and a late answer belongs to no one.
  mixed.state.sessionEnded = false;
  mixed.api.renderStatusCompleteness();
  assert.equal(mixed.state.completeness.status, 'idle');
  assert.equal(mixed.slot.hidden, true);
  mixed.timers.at(-1).run();
  assert.equal(mixed.requests.length, 1, 'the scheduled read of a left session asks for nothing');
  pass('an answer that says the index is behind is not a verdict: the chip keeps checking and reads again after 2 seconds');
}

// A verdict already read is never replaced by an apology.
{
  const t = harness();
  const spec = t.api.completenessStatusChip({status: 'failed', reason: 'unreachable', answer: answer('incomplete', [cause('queue_drops', 'loss', 'Dropped.', '1')])});
  assert.equal(spec.text, 'Capture incomplete');
  assert.equal(spec.key, 'completeness');
  assert.equal(t.api.completenessStatusChip({status: 'failed', reason: 'x', answer: {verdict: 'complete'}}).text, 'Completeness not read',
    'an answer without its causes is not worded');
  pass('the last understandable verdict outlasts a failed read');
}

// Leaving the ended session forgets the verdict, so the next one is read afresh.
{
  const t = harness();
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  t.reply(t.requests[0], answer('complete'));
  await t.settle();
  assert.equal(t.slot.hidden, false);
  t.state.sessionEnded = false;
  t.api.renderStatusCompleteness();
  assert.equal(t.slot.hidden, true);
  assert.equal(t.slot.children.length, 0);
  assert.equal(t.state.completeness.status, 'idle');
  t.state.sessionEnded = true;
  t.api.renderStatusCompleteness();
  assert.equal(t.requests.length, 2, 'the next ended session is read');
  // An answer that arrives after the review was left belongs to no one.
  t.state.sessionEnded = false;
  t.api.renderStatusCompleteness();
  t.reply(t.requests[1], answer('incomplete', [cause('queue_drops', 'loss', 'Dropped.')]));
  await t.settle();
  assert.equal(t.slot.hidden, true);
  assert.equal(t.state.completeness.answer, null);
  pass('leaving an ended session clears the chip, and a late answer is discarded');
}

console.log(`PASS completeness footer: ${passed.length} contracts (LinkeDOM function model; layout, focus and the packaged window are rendered QA)`);
for (const name of passed) console.log(`  ${name}`);
