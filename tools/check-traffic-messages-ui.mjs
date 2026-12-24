// The shipped WebSocket parts of Traffic (apps/research-ui/traffic_messages.js
// and traffic_message_list.js) with the shipped code view in a DOM model: how
// every end of a connection reads, the facts on General, a list of a million
// messages of which only those near the view are read and mounted, filters that
// go on until the whole log is searched, a connection that goes on while it is
// shown, one message as JSON, text, hex, in parts, cut and not stored, Cancel,
// keyboard, and the handoff to Tools. The stand-in backend answers in the shapes
// protocol/http-api.md gives for /api/websocket. Captured markup must stay text.
// Not rendered QA.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {createContext, runInContext} from 'node:vm';

const require = createRequire(import.meta.url);
const {parseHTML} = require('./ui-startup-deps/node_modules/linkedom');
const ui = new URL('../apps/research-ui/', import.meta.url);
const {window, document} = parseHTML('<!doctype html><div id="general"><section class="traffic-general"></section></div><div id="panel"></div>');
// The DOM model has neither focus nor scrolling.
window.HTMLElement.prototype.scrollTop = 0;
let focused = null;
window.HTMLElement.prototype.focus = function focus() { focused = this; };
Object.defineProperty(document, 'activeElement', {get: () => focused ?? document.body, configurable: true});
const context = createContext({window, document, URL, URLSearchParams, TextDecoder, TextEncoder, Uint8Array, console, AbortController, Response, Date,
  setTimeout, clearTimeout, requestAnimationFrame: callback => setTimeout(callback, 0), cancelAnimationFrame: clearTimeout, navigator: {clipboard: {writeText: async () => {}}}});
for (const file of ['count_text.js', 'evidence_models_chromium.js', 'source_syntax.js', 'source_syntax_mapping.js', 'source_syntax_pretty.js', 'source_syntax_tokens.js', 'source_syntax_highlight.js',
  'source_format.js', 'code_view.js', 'source_facts.js', 'traffic_view.js', 'traffic_view_rows.js', 'traffic_body_view.js', 'traffic_messages.js',
  'traffic_message_list.js']) {
  runInContext(await readFile(new URL(file, ui), 'utf8'), context, {filename: file});
}
const api = runInContext('({trafficSocketState, createTrafficMessages, createTrafficMessageList, createSourceLayoutWorker, trafficStatusCell, trafficSizeCell})', context);

// How a connection ended, in words -------------------------------------------
const side = (messages = 0, bytes = 0, lost = 0) => ({messages, bytes, wire_bytes: null, lost});
const socket = (state, extra = {}) => ({state, closer: null, refusal: null, clean: null, code: null, net_error: null, handshake_status: null,
  sent: side(), received: side(), segments: 0, segments_not_stored: 0, contents: 'kept', ...extra});
for (const [value, shields, expected] of [
  [socket('closed', {closer: 'page', code: 1000, clean: true}), null, 'Closed by the page with code 1000 (normal).'],
  [socket('closed', {closer: 'page', code: 4001, clean: false}), null, 'Closed by the page with code 4001, and the page was told wasClean false.'],
  [socket('closed', {closer: 'server', code: 1001, clean: true}), null, 'Closed by the server with code 1001 (going away).'],
  [socket('closed', {closer: 'network', code: 1006, clean: false, net_error: -100}), null, /^Connection lost with code 1006 \(no closing handshake\): .*net::ERR_CONNECTION_CLOSED \(-100\)\.$/],
  [socket('closed', {closer: 'page_gone', clean: false}), null, 'Ended when its page went away.'],
  [socket('still_open', {closer: 'still_open'}), null, 'Still open when the capture ended.'],
  [socket('open'), null, 'Open. No end is recorded.'],
  [socket('connecting'), null, 'Connecting. No answer of the server is recorded.'],
  [socket('connecting', {closer: 'still_open'}), null, 'Still connecting when the capture ended.'],
  [socket('failed', {closer: 'network', handshake_status: 403, net_error: -2}), null, /^Refused by the server with HTTP 403: .*\(-2\)\.$/],
  [socket('failed', {closer: 'network', net_error: -102}), null, /^Never opened: .*net::ERR_CONNECTION_REFUSED \(-102\)\.$/],
  [socket('failed', {closer: 'page', net_error: -3}), null, 'Given up by the page before it opened.'],
  [socket('failed', {closer: 'page_gone', net_error: -3}), null, 'Never opened: its page went away first.'],
  [socket('failed', {closer: 'browser', net_error: -20}), 'blocked', 'Blocked by Shields. The request never reached the server.'],
  [socket('failed', {closer: 'browser', net_error: -20}), null, /^Refused by the browser: .*net::ERR_BLOCKED_BY_CLIENT \(-20\)\.$/],
  [socket('refused', {closer: 'page_policy', refusal: 'content_security_policy'}), null, "Refused in the page: the page's Content Security Policy forbids it. The browser was never asked."],
  [socket('refused', {closer: 'page_policy', refusal: 'mixed_content'}), null, /insecure WebSocket \(mixed content\)/],
]) {
  const text = api.trafficSocketState(value, shields);
  if (expected instanceof RegExp) assert.match(text, expected); else assert.equal(text, expected);
}
// The row: its status and its size, which is what it received.
const rowOf = (value, extra = {}) => ({status: 101, failed: false, shields: null, socket: value, ...extra});
assert.deepEqual({...api.trafficStatusCell(rowOf(socket('closed', {closer: 'page', code: 1000, clean: true})))},
  {text: '101', className: 'status-neutral', title: 'Closed by the page with code 1000 (normal).'});
assert.equal(api.trafficStatusCell(rowOf(socket('refused', {closer: 'page_policy'}), {failed: true})).text, 'Blocked');
assert.equal(api.trafficStatusCell(rowOf(socket('failed', {closer: 'network', net_error: -102}), {failed: true})).text, 'Failed');
assert.equal(api.trafficStatusCell(rowOf(socket('connecting'), {status: 'pending'})).text, 'Pending');
// The record that ends the row was lost; the connection's own says how it ended.
assert.deepEqual([socket('closed', {closer: 'server', code: 1000, clean: true}), socket('failed', {closer: 'network', net_error: -102}), socket('open')]
  .map(value => api.trafficStatusCell(rowOf(value, {status: 'pending'})).text), ['Closed', 'Failed', 'Pending']);
const size = api.trafficSizeCell(rowOf(socket('closed', {closer: 'page', sent: side(1, 1, 0), received: side(3, 2400, 2)})));
assert.equal(size.transfer, '2.4 kB');
assert.equal(size.title, 'Received: 3 messages, 2,400 bytes.\nSent: 1 message, 1 byte.\n2 messages not stored whole.');

// A stand-in for /api/websocket ------------------------------------------------
const encoder = new TextEncoder();
const START = 5_000_000_000n;
const markup = '<img src=x onerror="window.__messageInjected=1">';
// `at(position)` is {direction, number, opcode, bytes, stored, missing} or a run that is not stored.
function backend({total, at, facts, ending = [], incomplete = null}) {
  const held = {total, facts, at, reads: [], etag: 1, refuse: null, gate: null, searchStep: Infinity};
  const item = position => {
    const message = at(position);
    if (message.not_stored) return {position: message.position, not_stored: message.not_stored, missing: message.missing};
    const {direction, number, opcode, bytes, stored = bytes.length, missing = null} = message;
    const shown = bytes.slice(0, Math.min(stored, 160));
    return {position, direction, number, opcode, time_ns: String(START + BigInt(position + 1) * 1_000_000n), end_time_ns: null, length: bytes.length, stored_length: stored,
      wire_length: opcode === 'text' ? bytes.length : null, complete: !missing, missing,
      preview: missing !== 'not_kept' ? {encoding: opcode === 'text' ? 'utf-8' : 'hex', text: opcode === 'text' ? new TextDecoder().decode(shown) : Buffer.from(shown).toString('hex'),
        whole: shown.length === bytes.length} : null};
  };
  // Of a run that is not stored the sent messages come first.
  const sideOf = (message, position) => position - message.position < message.not_stored.sent.count ? 'sent' : 'received';
  // The found places as items: those of one run that is not stored are one.
  const listed = (positions, limit) => {
    const items = [];
    for (let at = 0; at < positions.length && items.length < limit;) {
      const message = at < positions.length && held.at(positions[at]);
      if (!message.not_stored) { items.push(item(positions[at])); at += 1; continue; }
      const run = [], {sent, received} = message.not_stored;
      for (; at < positions.length && held.at(positions[at]).position === message.position && held.at(positions[at]).not_stored; at += 1) run.push(positions[at]);
      const side = (name, {first}, before) => { const own = run.filter(position => sideOf(message, position) === name); return {first: first + Math.max(0, (own[0] ?? 0) - message.position - before), count: own.length}; };
      items.push({position: run[0], not_stored: {sent: side('sent', sent, 0), received: side('received', received, sent.count)}, missing: message.missing});
    }
    return items;
  };
  const matches = (query, position) => {
    const message = at(position);
    if (message.not_stored) return !query.q && !query.opcode && (!query.direction || query.direction === sideOf(message, position));
    return (!query.direction || message.direction === query.direction) && (!query.opcode || message.opcode === query.opcode) &&
      (!query.q || new TextDecoder().decode(message.bytes).includes(query.q));
  };
  const find = query => { for (let position = 0; position < held.total; position += 1) { const message = at(position); if (message.direction === query.direction && String(message.number) === query.number) return message; } return null; };
  held.fetch = async (url, init = {}) => {
    const {pathname, searchParams} = new URL(url, 'http://127.0.0.1');
    const query = Object.fromEntries(searchParams);
    held.reads.push({route: pathname, ...query});
    if (held.gate) await held.gate;
    if (init.signal?.aborted) throw new Error('aborted');
    if (held.refuse) return new Response(JSON.stringify({error: held.refuse}), {status: 503});
    const answer = (value, headers = {}) => new Response(JSON.stringify(value), {status: 200, headers});
    if (pathname === '/api/websocket') {
      const etag = `"${held.etag}"`;
      if (init.headers?.['If-None-Match'] === etag) return new Response(null, {status: 304});
      return answer({incomplete, index: {complete: true}, request: {socket: held.facts}, connection: {
        handshake: {status: 101, extensions: 'permessage-deflate', extensions_cut: false, compressed: true, subprotocols_asked: 2, subprotocol_length: 4},
        ending: {entries: ending, complete: true}, control_frames: 3}}, {ETag: etag});
    }
    if (pathname === '/api/websocket/messages') {
      const offset = Number(query.offset), limit = Number(query.limit), filtered = Boolean(query.q || query.direction || query.opcode);
      const messages = [];
      let matching = held.total, search = null, next = null;
      if (!filtered) {
        for (let position = offset; position < Math.min(held.total, offset + limit);) {
          const found = item(position);
          messages.push(found);
          position = found.not_stored ? found.position + found.not_stored.sent.count + found.not_stored.received.count : position + 1;
          next = position < held.total ? position : null;
        }
      } else {
        held.searched = Math.min(held.total, (held.searched ?? 0) + held.searchStep);
        const found = [];
        for (let position = 0; position < held.searched; position += 1) if (matches(query, position)) found.push(position);
        matching = found.length;
        messages.push(...listed(found.slice(offset), limit));
        search = {complete: held.searched === held.total, searched: held.searched, searched_segments: Math.ceil(held.searched / 100), not_judged: query.q ? held.notJudged ?? 0 : 0};
        const end = offset + messages.reduce((sum, entry) => sum + (entry.not_stored ? entry.not_stored.sent.count + entry.not_stored.received.count : 1), 0);
        next = end < matching || !search.complete ? end : null;
      }
      return answer({incomplete, index: {complete: true}, total: held.total, matching, search, offset, returned: messages.length, next_offset: next, socket: held.facts, messages});
    }
    const message = find(query), from = Number(query.offset);
    const holes = message.holes ?? (message.missing ? [{offset: message.stored, length: message.bytes.length - message.stored, reason: message.missing}] : []);
    const hole = holes.find(entry => entry.offset + entry.length > from);
    if (pathname === '/api/websocket/message/content') {
      const bytes = message.bytes.slice(from, hole ? Math.max(from, hole.offset) : message.bytes.length);
      let sent = 0;
      return new Response(new ReadableStream({async pull(controller) {
        if (held.bodyGate && sent) await held.bodyGate;
        if (sent >= bytes.length) { controller.close(); return; }
        controller.enqueue(bytes.slice(sent, sent += 65536));
      }}), {headers: {'x-message-bytes': String(message.bytes.length)}});
    }
    const after = hole && hole.offset + hole.length < message.bytes.length ? hole.offset + hole.length : null;
    return answer({message: {}, holes, next_offset: after, complete: !holes.length, text: null});
  };
  return held;
}
let serial = 0;
const request = value => ({id: `s${serial += 1}`, type: 'socket', origin: 'live', shields: null, firstTimestamp: START, socket: value,
  indexRow: {root: {session_id: '9', request_id: String(2n ** 48n + BigInt(serial)), process_id: '71'}}});
const panel = document.getElementById('panel');
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
async function until(check, what) {
  for (let turn = 0; turn < 400; turn += 1) { if (check()) return; await wait(5); }
  assert.fail(`${what}: ${text(".traffic-message-state")} | ${text(".traffic-message-count")} | ${text(".traffic-message").slice(0, 400)}`);
}
const all = selector => [...panel.querySelectorAll(selector)];
const text = selector => panel.querySelector(selector)?.textContent ?? '';
const rows = () => all('.traffic-message-rows .traffic-message-row').filter(row => !row.querySelector('.traffic-message-loading'));
const row = index => panel.querySelector(`.traffic-message-rows [data-index="${index}"]`);
const press = (target, key) => { const event = new window.Event('keydown', {bubbles: true, cancelable: true}); Object.assign(event, {key}); target.dispatchEvent(event); return event; };
const control = name => panel.querySelector(`.traffic-message [data-control="${name}"]`);
const shownCode = () => text('.traffic-message .traffic-response-code');
let changes = 0;
const decoded = [];
function view(store, options = {}) {
  panel.replaceChildren();
  const made = {};
  made.messages = api.createTrafficMessages({fetcher: store.fetch, onChange: () => { changes += 1; if (made.request) made.messages.render(panel, made.request); },
    decode: (bytes, description, from) => decoded.push({bytes, description, from}), layouts: api.createSourceLayoutWorker({spawn: null, defer: callback => callback()}), ...options});
  made.show = shown => { made.request = shown; made.messages.render(panel, shown); };
  return made;
}

// A million messages --------------------------------------------------------------
// Position 7 on is a run of three that is not stored; 5 is markup; 6 is binary.
const plain = position => {
  if (position >= 7 && position < 10) return {position: 7, not_stored: {sent: {first: 4, count: 1}, received: {first: 3, count: 2}}, missing: 'disk_reserve'};
  const direction = position % 2 ? 'received' : 'sent', number = Math.floor(position / 2);
  if (position === 5) return {direction, number, opcode: 'text', bytes: encoder.encode(markup)};
  if (position === 6) return {direction, number, opcode: 'binary', bytes: Uint8Array.of(0, 255, 16)};
  if (position === 11) return {direction, number, opcode: 'text', bytes: new Uint8Array(0)};
  return {direction, number, opcode: 'text', bytes: encoder.encode(`{"n":${position},"kind":"tick"}`)};
};
const MILLION = 1_000_000;
const facts = socket('closed', {closer: 'server', code: 1000, clean: true, sent: side(500_000, 14_000_000, 1), received: side(500_000, 14_000_000, 2)});
const store = backend({total: MILLION, at: plain, facts, ending: [{kind: 'server_close', reason: markup}, {kind: 'closed', reason: markup}]});
const screen = view(store);
screen.show(request(facts));
await until(() => rows().length > 10 && text('.traffic-message-state').includes('Reason'), 'the first rows');
assert.equal(text('.traffic-message-state'), `Closed by the server with code 1000 (normal). Reason: ${markup}`, 'one reason, once, as text');
assert.equal(text('.traffic-message-totals'), 'Sent 500,000 messages, 14.0 MB · Received 500,000 messages, 14.0 MB');
assert.match(text('.traffic-message-gap'), /^3 messages not stored whole \(1 sent, 2 received\)/);
assert.equal(text('.traffic-message-count'), '1,000,000 messages');
assert(all('.traffic-message-rows .traffic-message-row').length < 60, 'only the rows near the view are mounted');
assert(store.reads.filter(read => read.route.endsWith('/messages') && read.limit !== '1').every(read => Number(read.limit) <= 500), 'rows are read in blocks');
assert.equal(row(0).getAttribute('aria-setsize'), '1000000');
assert.equal(row(0).dataset.direction, 'sent');
assert.equal(row(0).querySelector('.traffic-message-preview').textContent, '{"n":0,"kind":"tick"}');
assert.equal(row(0).querySelector('.traffic-message-time').textContent, '+1.0 ms');
assert.equal(row(5).querySelector('.traffic-message-preview').textContent, markup, 'captured markup is text');
assert.equal(panel.querySelector('img'), null);
assert.equal(row(6).querySelector('.traffic-message-preview').textContent, '00 ff 10', 'a binary preview is hex');
assert.equal(row(6).querySelector('.traffic-message-type').textContent, 'Binary');
for (const index of [7, 8, 9]) assert.equal(row(index).textContent, '–Not stored: storing it would have left too little free disk', 'each message of a run that is not stored has its row');
assert.equal(row(11).querySelector('.traffic-message-preview').textContent, 'Empty message');

// Keyboard, and one message whole.
const list = panel.querySelector('.traffic-message-rows');
press(list, 'ArrowDown');
await until(() => shownCode().includes('"tick"'), 'the first message');
assert.equal(text('.traffic-message h2'), 'Sent message 0', 'numbered as the API numbers it');
assert.match(text('.traffic-message-facts'), /^text · 21 bytes · \+1\.0 ms$/);
assert.equal(row(0).getAttribute('aria-selected'), 'true');
assert.equal(list.getAttribute('aria-activedescendant'), row(0).id);
assert(all('.traffic-message .traffic-response-line').length > 1, 'JSON opens laid out over its lines');
assert.equal(control('previous').getAttribute('aria-disabled'), 'true');
control('open-in-tools').click();
assert.equal(new TextDecoder().decode(decoded[0].bytes), '{"n":0,"kind":"tick"}', 'Tools gets the exact bytes, not the laid out text');
assert.match(decoded[0].description, /^Sent WebSocket message 0 of request s\d+\.$/);
const before = store.reads.filter(read => read.route.endsWith('/content')).length;
for (let step = 0; step < 6; step += 1) press(list, 'ArrowDown');
await until(() => shownCode().includes('00 ff 10'), 'the binary message as hex');
assert.equal(store.reads.filter(read => read.route.endsWith('/content')).length, before + 1, 'a held key reads only the message it stops at');
assert.equal(text('.traffic-message h2'), 'Sent message 3');
control('next').click();
assert.equal(text('.traffic-message .traffic-body-note'), 'Sent message 4 and received messages 3 to 4 are not stored: storing it would have left too little free disk.');
for (let step = 0; step < 2; step += 1) control('previous').click();
await until(() => shownCode().includes('onerror'), 'the markup message');
assert.equal(panel.querySelector('img'), null, 'a message is text in the code view too');
press(list, 'End');
await until(() => text('.traffic-message h2') === 'Received message 499,999', 'the last message');
assert(store.reads.some(read => read.offset === '999500'), 'End reads the last block alone');
assert(all('.traffic-message-rows .traffic-message-row').length < 60);
const escape = press(panel.querySelector('.traffic-message'), 'Escape');
assert(escape.defaultPrevented, 'Escape closes the message and not the request');
assert.equal(panel.querySelector('.traffic-message').hidden, true);
assert.equal(focused, list);
press(list, 'Home');
await until(() => text('.traffic-message h2') === 'Sent message 0', 'the first message again');

// Filters go on until the whole log is searched, and say how far they are.
store.total = 4000; store.searchStep = 1500; store.notJudged = 3;
const small = view(store);
small.show(request(facts));
await until(() => rows().length > 10, 'the smaller log');
const filter = panel.querySelector('.traffic-message-tools input');
filter.value = '"n":39';
filter.dispatchEvent(new window.Event('input', {bubbles: true}));
await until(() => text('.traffic-message-count').startsWith('111 of 4,000 messages'), 'the whole search');
assert.equal(text('.traffic-message-count'), '111 of 4,000 messages · 3 messages not searched: not stored');
assert(store.reads.filter(read => read.q === '"n":39').length >= 3, 'a search that stopped for its time is asked again');
await until(() => rows().length > 10 && row(0).textContent.includes('"n":39,'), 'the matching rows');
store.searched = 0;
all('.traffic-message-tools [data-direction]').find(button => button.dataset.direction === 'received').click();
await until(() => text('.traffic-message-count').startsWith('56 of 4,000'), 'both filters');
assert(rows().every(entry => entry.dataset.direction === 'received'));
filter.value = 'nothing like this';
store.searched = 0;
filter.dispatchEvent(new window.Event('input', {bubbles: true}));
await until(() => text('.traffic-message-empty') === 'No message matches the filter.', 'no match');
// A search that stands still ends and says so, and Try again asks once more.
store.searched = 1500; store.searchStep = 0;
filter.value = 'nor this';
filter.dispatchEvent(new window.Event('input', {bubbles: true}));
await until(() => text('.traffic-message-error').includes('The messages were not read: the search does not get any further.'), 'a search that stands still');
assert.equal(text('.traffic-message-count'), '0 of 4,000 messages · searched 37% · 3 messages not searched: not stored');
assert(panel.querySelector('.traffic-message-empty').hidden, 'it no longer says it is searching');
const stood = store.reads.length;
await new Promise(resolve => setTimeout(resolve, 50));
assert.equal(store.reads.length, stood, 'nothing asks again by itself');
store.searchStep = 1500;
panel.querySelector('.traffic-message-error button').click();
await until(() => text('.traffic-message-empty') === 'No message matches the filter.', 'the rest of the search');
// What is not stored has a direction too, and stands among its own.
filter.value = '';
store.searched = 0; store.searchStep = Infinity;
filter.dispatchEvent(new window.Event('input', {bubbles: true}));
await until(() => row(3)?.textContent.includes('Not stored'), 'the messages of one direction that are not stored');
assert.deepEqual([0, 1, 2, 3, 4, 5, 6].map(index => row(index).textContent.includes('Not stored')), [false, false, false, true, true, false, false]);
assert(row(5).getAttribute('aria-label').startsWith('Received text message 5,'), row(5).getAttribute('aria-label'));

// An open connection goes on: its totals move and the list grows in place.
const live = socket('open', {sent: side(20, 400), received: side(20, 400)});
const going = backend({total: 40, at: position => ({...plain(position < 7 ? position : position + 13), number: Math.floor(position / 2), direction: position % 2 ? 'received' : 'sent'}), facts: live});
const open = view(going);
const connection = request(live);
open.show(connection);
await until(() => rows().length > 10 && text('.traffic-message-state') === 'Open. No end is recorded.', 'an open connection');
const first = row(0);
going.total = 60; going.etag += 1; going.facts = socket('open', {sent: side(30, 600), received: side(30, 600)});
open.messages.refresh(connection);
await until(() => text('.traffic-message-count') === '60 messages', 'its new messages');
assert.equal(row(0), first, 'a row that stays is not replaced');
const reads = going.reads.length;
open.messages.refresh(connection);
await wait(30);
assert.deepEqual(going.reads.slice(reads).map(read => read.route), ['/api/websocket'], 'a poll without a change reads the connection only');

// What a message lacks, and why ------------------------------------------------------
const cut = encoder.encode('0123456789'.repeat(4));
const parts = [
  {direction: 'sent', number: 0, opcode: 'text', bytes: cut, stored: 12, missing: 'captured_cut'},
  {direction: 'received', number: 0, opcode: 'text', bytes: cut, stored: 25, missing: 'record_missing', holes: [{offset: 10, length: 15, reason: 'record_missing'}]},
  {direction: 'received', number: 1, opcode: 'binary', bytes: new Uint8Array(300_000).fill(7)},
  {direction: 'sent', number: 1, opcode: 'text', bytes: cut, stored: 0, missing: 'not_kept'},
  {direction: 'received', number: 2, opcode: 'text', bytes: cut, missing: 'unfinished'},
  {direction: 'sent', number: 2, opcode: 'binary', bytes: new Uint8Array(0), missing: 'unfinished'},
];
const lacking = backend({total: 6, at: position => parts[position], facts: socket('closed', {closer: 'network', code: 1006, clean: false, net_error: -100, sent: side(3, 80, 1), received: side(3, 300_080, 1)})});
const short = view(lacking);
short.show(request(lacking.facts));
await until(() => rows().length === 6, 'six messages');
assert.equal(row(0).querySelector('.traffic-message-cut').textContent, 'Cut');
assert.match(row(0).querySelector('.traffic-message-preview').title, /^12 bytes of 40 bytes are stored: the capture ended before it was stored whole\.$/);
assert.equal(row(3).querySelector('.traffic-message-preview').textContent, 'Content not recorded');
row(0).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => shownCode().includes('012345678901'), 'the stored start');
assert.equal(text('.traffic-message .traffic-body-note'), 'Bytes 0 to 11 of 40 bytes are shown. The next 28 bytes are not stored: the capture ended before it was stored whole.');
assert.equal(control('part-next'), null, 'nothing follows the cut');
row(1).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => text('.traffic-message .traffic-body-note').startsWith('Bytes 0 to 9'), 'up to the hole');
control('part-next').click();
await until(() => text('.traffic-message .traffic-body-note').startsWith('Bytes 25 to 39 of 40 bytes are shown.'), 'the part after the hole');
control('part-first').click();
await until(() => text('.traffic-message .traffic-body-note').startsWith('Bytes 0 to 9'), 'the first part again');
row(3).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => text('.traffic-message .traffic-body-note') === 'This session records the size and time of each message, not what it held.', 'a session without contents');
// One whose end never came says so, and all that came of it is there.
assert.deepEqual([0, 1, 2, 3, 4, 5].map(index => Boolean(row(index).querySelector('.traffic-message-cut'))), [true, true, false, false, true, true]);
assert.equal(row(4).querySelector('.traffic-message-preview').title, '40 bytes of it came: the connection or the capture ended before the rest of it came.');
assert.equal(row(5).querySelector('.traffic-message-preview').textContent, 'CutNo byte of it came');
row(4).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => shownCode().includes('0123456789'.repeat(4)), 'all that came');
assert.deepEqual([...panel.querySelectorAll('.traffic-message .traffic-body-note')].map(note => note.textContent),
  ['Cut after 40 bytes: the connection or the capture ended before the rest of it came.']);
row(5).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => text('.traffic-message .traffic-body-note').startsWith('Cut after 0 bytes: '), 'a message of which nothing came');
await wait(80);
assert.doesNotMatch(text('.traffic-message'), /The message is empty/);

// A long read says how far it is, stops on Cancel and starts again.
let release;
lacking.bodyGate = new Promise(resolve => { release = resolve; });
row(2).dispatchEvent(new window.Event('click', {bubbles: true}));
await until(() => control('cancel'), 'Cancel');
control('cancel').click();
await until(() => text('.traffic-message .traffic-body-note') === 'Reading the message was cancelled.', 'the cancelled read');
lacking.bodyGate = null;
release();
control('read').click();
await until(() => /Hex shows bytes 0 to [\d,]+ of 300,000 bytes\./.test(text('.traffic-message')), 'the whole message');

// A backend that refuses is said, with a way to read again.
lacking.refuse = 'the session is being cleared';
const refused = view(lacking);
refused.show(request(lacking.facts));
await until(() => text('.traffic-message-error').startsWith('The messages were not read: the session is being cleared.'), 'the refusal');
const asked = lacking.reads.length;
await wait(50);
assert.equal(lacking.reads.length, asked, 'a refused read is not repeated on its own');
lacking.refuse = null;
panel.querySelector('.traffic-message-error button').click();
await until(() => rows().length === 6 && panel.querySelector('.traffic-message-error').hidden, 'the second read');

// Why there is no message.
for (const [value, extra, expected] of [
  [socket('failed', {closer: 'network', net_error: -102}), {}, 'It never opened, so no message was sent or received.'],
  [socket('open'), {}, 'No message is stored yet.'],
  [socket('closed', {closer: 'page', code: 1000, clean: true}), {}, 'It closed without a message.'],
  [socket('closed', {closer: 'page', sent: side(4, 40, 4)}), {}, 'Its messages are not stored.'],
  [null, {incomplete: 'This browser did not record WebSocket connections.'}, 'This browser did not record WebSocket connections.'],
]) {
  const none = backend({total: 0, at: () => null, facts: value, ...extra});
  view(none).show(request(value));
  await until(() => text('.traffic-message-empty') === expected, expected);
}

// General: the same facts as rows, once each, and gone with another kind of request.
const general = document.getElementById('general');
const told = backend({total: 6, at: position => parts[position], facts: lacking.facts, ending: [{kind: 'server_close', reason: 'bye'}, {kind: 'closed', reason: 'bye'}]});
const side2 = view(told);
const shown = request(lacking.facts);
side2.messages.renderFacts(general, shown);
await until(() => { side2.messages.renderFacts(general, shown); return general.textContent.includes('permessage-deflate'); }, 'the handshake');
const lines = Object.fromEntries([...general.querySelectorAll('.traffic-socket .traffic-general-row')].map(line => [line.firstChild.textContent, line.lastChild.textContent]));
assert.deepEqual(Object.keys(lines), ['State', 'Reason', 'Sub-protocol', 'Extensions', 'Sent', 'Received', 'Ping and pong', 'Not stored']);
assert.equal(lines.Reason, 'bye');
assert.equal(lines.Sent, '3 messages, 80 bytes');
assert.equal(lines['Ping and pong'], '3 frames');
side2.messages.renderFacts(general, {...shown, type: 'xhr'});
assert.equal(general.querySelector('.traffic-socket'), null);

// A list taller than an engine can lay out scrolls on compressed: each position
// is reached, and a wheel moves it by its own distance.
{
  let last = null;
  const tall = api.createTrafficMessageList({label: 'Tall', extent: 1_000_000, keyOf: item => item.at, fill: (node, item) => { node.textContent = String(item.at); },
    read: async (from, count) => Array.from({length: count}, (_, index) => ({at: from + index})), onSelect: item => { last = item.at; }});
  tall.reset(5_000_000);
  await wait(20);
  assert.equal(tall.box.querySelector('.traffic-message-canvas').style.height, '1000000px');
  tall.select(4_999_999);
  await until(() => last === 4_999_999, 'the last of five million');
  tall.select(2_500_000);
  await until(() => last === 2_500_000, 'the middle');
  const top = Number([...tall.box.querySelectorAll('[data-index]')][0].dataset.index);
  tall.box.scrollTop += 240;
  tall.box.dispatchEvent(new window.Event('scroll'));
  await wait(20);
  assert.equal(Number([...tall.box.querySelectorAll('[data-index]')][0].dataset.index), top + 10, 'a wheel of ten rows moves ten rows');
  tall.dispose();
}
assert.equal(window.__messageInjected, undefined);
assert(changes > 0);
console.log('PASS traffic messages UI: every end of a connection in words, a million messages with only the rows near the view read and mounted, filters that go on until the whole log is searched, an open connection that grows in place, one message as JSON, hex, in parts, cut and not stored with its reason, Cancel and a second read, keyboard, Tools, and captured markup as text');
