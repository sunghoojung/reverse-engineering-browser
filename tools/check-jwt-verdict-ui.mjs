#!/usr/bin/env node
// The JWT inspector against the shipped scripts in an offline DOM model with
// the decoder service faked. A verdict belongs to the exact input it was made
// for: any edit of the token, key, claims or algorithm drops it at once and
// the screen says that the token is not verified, and a check that ends after
// an edit is not shown.
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {setTimeout as after} from 'node:timers/promises';

const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
const {window, asyncErrors, release} = loadShippedUi();
const document = window.document;
const $ = id => document.getElementById(id);

const inspection = (status, rest = {}) => ({protocol_version: 1, ok: true, algorithm: 'HS256', signature_status: status,
  header_json: '{"alg":"HS256"}', payload_json: '{"sub":"reader"}', token_bytes: 40, signature_bytes: 32, error: null, duration_us: 5, ...rest});
const posts = [];
let answer = null, held = null;
window.fetch = async (input, options = {}) => {
  const path = new URL(String(input), 'https://fixture.invalid').pathname;
  if (path !== '/api/decoder/actions') return new Response('{}', {status: 503});
  const body = JSON.parse(options.body);
  posts.push(body);
  if (held) await held;
  return new Response(JSON.stringify(answer(body)), {status: 200, headers: {'content-type': 'application/json'}});
};
const settle = () => after(5);
const press = async id => { $(id).dispatchEvent(new window.Event('click', {bubbles: true})); await settle(); };
const submit = async id => { $(id).dispatchEvent(new window.Event('submit', {bubbles: true, cancelable: true})); await settle(); };
const edit = (id, value, type = 'input') => { $(id).value = value; $(id).dispatchEvent(new window.Event(type, {bubbles: true})); };
const said = () => ({badge: $('jwt-result-badge').textContent, message: $('jwt-result-message').textContent, status: $('jwt-status').textContent,
  notice: $('tools-notice').textContent});
const claimsVerified = text => /verified/i.test(text) && !/not verified|not checked/i.test(text) || /signature is valid/.test(text);
const verify = async () => {
  answer = () => inspection('verified');
  edit('jwt-token', 'aaa.bbb.ccc'); edit('jwt-secret', 'key');
  await press('jwt-verify');
  assert.equal(said().badge, 'Signature verified');
  assert.match(said().message, /HMAC signature is valid/);
};
const unverified = what => {
  const now = said();
  for (const [place, text] of Object.entries(now)) assert(!claimsVerified(text), `${what}: ${place} still says "${text}"`);
  assert.equal(now.badge, 'Not verified', what);
  assert.match(now.message, /so this token is not verified/, what);
};

// Every field of the two forms, one at a time.
for (const [id, value, type, keepsDecoding] of [['jwt-token', 'aaa.bbx.ccc', 'input', false], ['jwt-secret', 'other key', 'input', true],
  ['jwt-payload', '{"sub":"admin"}', 'input', true], ['jwt-algorithm', 'HS512', 'change', true], ['jwt-create-secret', 'x', 'input', true], ['jwt-expiry', '60', 'input', true]]) {
  await verify();
  edit(id, value, type);
  unverified(id);
  // The decoded text is the token's own: it goes with the token alone.
  assert.equal($('jwt-payload-output').textContent, keepsDecoding ? '{"sub":"reader"}' : 'No payload decoded.', id);
}
// A verdict that failed is one too.
answer = () => inspection('invalid', {ok: false, error: 'The signature does not match'});
edit('jwt-token', 'aaa.bbb.ccc'); edit('jwt-secret', 'wrong'); await press('jwt-verify');
assert.equal(said().badge, 'Signature invalid');
edit('jwt-secret', 'right');
unverified('a failed check');

// An inspection claims no verdict, so typing the key keeps it as it is.
answer = () => inspection('not_checked');
await submit('jwt-inspect-form');
edit('jwt-secret', 'key');
assert.equal(said().badge, 'Signature not checked');

// An edit while the check runs: its answer is of the earlier text.
await verify();
let answerNow; held = new Promise(resolve => { answerNow = resolve; });
edit('jwt-secret', 'key');
$('jwt-verify').dispatchEvent(new window.Event('click', {bubbles: true}));
edit('jwt-token', 'aaa.bbb.ddd');
answerNow(); held = null; await settle();
unverified('an edit during the check');
assert.match(said().notice, /changed during the check, so its result is not shown/);

// A created token is another token. When its own inspection fails, nothing
// said of the one before stands beside it.
await verify();
answer = body => (body.action === 'jwt_create' ? {protocol_version: 1, ok: true, token: 'new.token.here', error: null, duration_us: 5} : {malformed: true});
await submit('jwt-create-form');
assert.equal($('jwt-token').value, 'new.token.here');
assert.equal(said().badge, 'Not inspected');
assert(!claimsVerified(said().message) && !claimsVerified(said().status), JSON.stringify(said()));

await verify();
await press('jwt-clear');
assert.equal(said().badge, 'Not inspected');
assert.deepEqual(asyncErrors, []);
release();
console.log('PASS a JWT verdict goes with the first edit of its token, key, claims or algorithm, and a check that ends after an edit is not shown (offline DOM model)');
