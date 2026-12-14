// The C++ core verdict on every valid and malformed request_body,
// request_target and response_body record (tests/network_request_test.cpp --golden) must match
// the Python evidence validator and the shipped Traffic decoders. Then the
// shipped row model joins children to their exact lifecycle parents.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import fs from 'node:fs';
import {evidenceModelsSource} from './evidence-models-source.mjs';

const root = new URL('../', import.meta.url);
const exe = process.env.REB_NETWORK_REQUEST_TEST ?? new URL('build/tests/network-request-test', root).pathname;
assert(fs.existsSync(exe), `missing ${exe}; build it with make build/tests/network-request-test`);
const source = evidenceModelsSource(root);
const model = new Function(`${source}
return {decodeRequestBodyRecord, decodeRequestTargetRecord, decodeResponseBodyRecord, decodeHeaderBlockRecord,
  decodeCookieListRecord, decodeScriptCookieRecord, requestsFromEvents, isBrokerEvent, isBrokerResponse};`)();

// Each child normally finishes in well under a second. A bounded wait turns a
// hang into a failure with the child's stacks instead of a stalled CI job.
const deadline = 60_000;
const cases = JSON.parse(execFileSync(exe, ['--golden'], {encoding: 'utf8', timeout: deadline}));
assert(cases.length > 40 && cases.some(item => item.valid) && cases.some(item => !item.valid));
const python = `import importlib.util,json,sys
s=importlib.util.spec_from_file_location('validator',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
for event in json.load(sys.stdin):
  try: m.validate_event(event,1);print('true')
  except ValueError: print('false')`;
// SIGABRT at the deadline makes faulthandler print every Python thread's stack,
// even one still starting up. Inherited stderr keeps those stacks: a timed-out
// child's piped stderr is discarded.
const verdicts = execFileSync('python3', ['-X', 'faulthandler', '-c', python, new URL('tools/validate-evidence-store.py', root).pathname],
  {input: JSON.stringify(cases.map(item => item.event)), encoding: 'utf8', timeout: deadline, killSignal: 'SIGABRT',
    stdio: ['pipe', 'pipe', 'inherit']})
  .trim().split('\n').map(value => value === 'true');
cases.forEach((item, index) => {
  const decode = {request_target: model.decodeRequestTargetRecord, response_body: model.decodeResponseBodyRecord,
    request_headers: model.decodeHeaderBlockRecord, response_headers: model.decodeHeaderBlockRecord,
    cookie_list: model.decodeCookieListRecord, script_cookie: model.decodeScriptCookieRecord}[item.event.type] ??
    model.decodeRequestBodyRecord;
  assert.equal(decode(item.event) !== null, item.valid, `UI decoder: ${item.name}`);
  assert.equal(verdicts[index], item.valid, `Python validator: ${item.name}`);
  // The generic envelope stays acceptable so a malformed child cannot fail a poll.
  if (item.event.category === 'network' && item.event.flags === 0) assert(model.isBrokerEvent(item.event), item.name);
});

const golden = name => structuredClone(cases.find(item => item.name === name).event);
const hex = text => Buffer.from(text).toString('hex');
// Byte 8 of a target payload is its scheme code; 2 is https.
const https = event => Object.assign(event, {payload: `${event.payload.slice(0, 16)}02${event.payload.slice(18)}`});
const start = Object.assign(golden('captured body'), {
  type: 'request_started', sequence_number: '11', parent_event_id: '0', artifact_id: '0', resource_type: 13,
  payload: hex('POST api.hcaptcha.test'), payload_size: 22
});
const body = golden('captured body');
const target = https(Object.assign(golden('short target'), {sequence_number: '13', parent_event_id: '11'}));
let [row] = model.requestsFromEvents([start, target, body], 'live');
assert.equal(row.path, 'https://api.hcaptcha.test/ab');
assert.equal(row.hostOnly, false);
assert.equal(row.targetKind, 'url');
assert.equal(row.method, 'POST');
assert.equal(row.body.state, 'captured');
assert.equal(row.body.artifactId, '901');
assert.equal(row.body.contentType, 'application/json');
assert.equal(row.body.bodyLength, '816');
assert.equal(row.urlTruncated, false);
assert.equal(row.target, '/ab');
assert.equal(row.host, 'api.hcaptcha.test');
assert(model.isBrokerResponse({count: 3, events: [start, target, body], network_events: [start, target, body]}),
  'the backend network window may carry request children');

// A long target keeps its original length and is marked truncated.
const long = Object.assign(golden('truncated target'), {sequence_number: '13', parent_event_id: '11'});
[row] = model.requestsFromEvents([start, long, body], 'live');
assert(row.urlTruncated && row.targetLength > 116 && row.path.startsWith('https://api.hcaptcha.test/checksiteconfig?'));

// Metadata-only sessions stay host-only; a body summary is still shown.
const metadata = golden('metadata-only JSON body');
[row] = model.requestsFromEvents([start, metadata], 'live');
assert.equal(row.hostOnly, true);
assert.equal(row.path, 'api.hcaptcha.test');
assert.equal(row.body.state, 'metadata_only');
assert.equal(row.body.contentCapture, false);
assert.match(row.body.sha256, /^(ab){32}$/);

// Malformed and missing children are distinct, explicit states.
[row] = model.requestsFromEvents([start, golden('captured without content flag'), target], 'live');
assert.deepEqual(row.body, {malformed: true});
[row] = model.requestsFromEvents([start, Object.assign(golden('NUL inside prefix'), {sequence_number: '13', parent_event_id: '11'})], 'live');
assert.equal(row.targetMalformed, true);
assert.equal(row.hostOnly, true);
[row] = model.requestsFromEvents([start], 'live');
assert.equal(row.body, null);

// A scheme the record does not name is shown as host plus path, not a guessed URL.
[row] = model.requestsFromEvents([start, Object.assign(golden('short target'), {sequence_number: '13', parent_event_id: '11'})], 'live');
assert.equal(row.path, 'api.hcaptcha.test/ab');
assert.equal(row.targetKind, 'path');

// Children join only their exact parent, never another record of the request.
const stray = Object.assign(golden('short target'), {sequence_number: '14', parent_event_id: '5'});
[row] = model.requestsFromEvents([start, stray, body], 'live');
assert.equal(row.hostOnly, true);

// After a redirect the row shows the redirect's own target.
const redirect = Object.assign(structuredClone(start), {type: 'request_redirected', sequence_number: '20', status_code: 307,
  resource_type: 0, payload: hex('GET accounts.hcaptcha.test'), payload_size: 26});
const redirectTarget = https(Object.assign(golden('short target'), {sequence_number: '21', parent_event_id: '20'}));
[row] = model.requestsFromEvents([start, target, body, redirect, redirectTarget], 'live');
assert.equal(row.path, 'https://accounts.hcaptcha.test/ab');
assert.equal(row.body.state, 'captured', 'the body stays the start record child');

// A response body joins the final response_started; its newest record wins.
const response = Object.assign(structuredClone(start), {type: 'response_started', sequence_number: '30', status_code: 200,
  resource_type: 0, payload: hex('application/json'), payload_size: 16});
const partial = Object.assign(golden('response partial'), {sequence_number: '31', parent_event_id: '30'});
const ended = Object.assign(golden('response captured'), {sequence_number: '32', parent_event_id: '30'});
const hopBody = Object.assign(golden('response redirected'), {sequence_number: '22', parent_event_id: '20'});
[row] = model.requestsFromEvents([start, redirect, hopBody, response, ended, partial], 'live');
assert.equal(row.responseBody.state, 'captured', 'the ended body supersedes its earlier partial snapshot');
assert.equal(row.responseBody.artifactId, '911');
assert.equal(row.responseBody.parentEventId, '30');
assert.equal(row.responseBody.contentType, 'application/json');
assert.equal(row.responseStarted.sequenceNumber, '30');
assert.equal(row.redirectedBody, true);
[row] = model.requestsFromEvents([start, response, partial], 'live');
assert.equal(row.responseBody.state, 'partial');
assert.equal(row.responseBody.partialIndex, 1);
const encoded = model.decodeResponseBodyRecord(golden('response captured still encoded'));
assert.deepEqual([encoded.codings, encoded.stillEncoded, encoded.serviceWorker], [['gzip', 'br'], true, true]);
[row] = model.requestsFromEvents([start, response, Object.assign(golden('response five codings'),
  {sequence_number: '33', parent_event_id: '30'})], 'live');
assert.deepEqual(row.responseBody, {malformed: true});
[row] = model.requestsFromEvents([start, response, Object.assign(golden('response captured'),
  {sequence_number: '34', parent_event_id: '11'})], 'live');
assert.equal(row.responseBody, null, 'a body record of another parent is not this response');
[row] = model.requestsFromEvents([start, redirect, hopBody], 'live');
assert.deepEqual([row.responseStarted, row.responseBody, row.redirectedBody], [null, null, true]);

// Header blocks (native-network-v3.md) join exact lifecycle parents per hop.
{
const provisional = Object.assign(golden('request headers browser state 1'), {sequence_number: '15', parent_event_id: '11'});
const answered = Object.assign(golden('response headers browser state 1'), {sequence_number: '22', parent_event_id: '20'});
const orphan = Object.assign(golden('response headers browser state 2'), {sequence_number: '23', parent_event_id: '9'});
const broken = Object.assign(golden('header missing digest'), {sequence_number: '24', parent_event_id: '20'});
[row] = model.requestsFromEvents([start, target, body, provisional, redirect, answered, orphan, broken], 'live');
assert.equal(row.headerBlocks.length, 3, 'a block without its exact parent is not attached');
const [request, response, malformed] = row.headerBlocks;
assert.equal(request.source, 'browser');
assert.equal(request.referrerPolicy, 'unsafe-url');
assert.equal(request.state, 'captured');
assert.equal(response.kind, 'response');
assert.equal(response.statusCode, 302);
assert.equal(response.remoteAddress, '[2020:2020:2020:2020:2020:2020:2020:2020]');
assert.equal(response.remotePort, 443);
assert.equal(response.hop, 1);
assert.deepEqual(malformed, {malformed: true, kind: 'request', sequenceNumber: '24'});
assert(model.isBrokerEvent(broken), 'a malformed header child cannot fail the poll');

// Cookie lists join the hop start record; script records decode on their own.
const sentList = Object.assign(golden('cookie list sent state 1'), {sequence_number: '16', parent_event_id: '11'});
const receivedList = Object.assign(golden('cookie list received state 2'), {sequence_number: '25', parent_event_id: '20'});
const strayList = Object.assign(golden('cookie list sent state 3'), {sequence_number: '26', parent_event_id: '8'});
[row] = model.requestsFromEvents([start, target, body, sentList, redirect, receivedList, strayList], 'live');
assert.equal(row.cookieLists.length, 2, 'a list without its exact parent is not attached');
assert.equal(row.cookieLists[0].direction, 'sent');
assert.equal(row.cookieLists[0].blockedCount, 1);
assert.equal(row.cookieLists[1].direction, 'received');
assert.equal(row.cookieLists[1].state, 'captured_shared');
assert.equal(row.cookieLists[1].hop, 2);
const write = model.decodeScriptCookieRecord(golden('script cookie api 1'));
assert.equal(write.api, 'document.cookie set');
assert.equal(write.namePrefix, 'sid');
assert.equal(write.frame.scriptId, 77);
assert.equal(write.frame.position, 1234);
assert.equal(write.valueSha256, '5a'.repeat(32));
const longName = model.decodeScriptCookieRecord(golden('script cookie long name'));
assert.equal(longName.nameTruncated, true);
assert.equal(longName.namePrefix, 'n'.repeat(24));
// Version 3 reads: one nameless read record with its unrecorded names, and a
// record per cookie name; a version 2 read is the whole jar.
const readRecord = model.decodeScriptCookieRecord(golden('script cookie read record'));
assert.deepEqual([readRecord.readRecord, readRecord.unrecordedNames, readRecord.valueLength, readRecord.namePrefix],
  [true, 7, 0, '']);
const nameRead = model.decodeScriptCookieRecord(golden('script cookie api 2'));
assert.deepEqual([nameRead.readRecord, nameRead.namePrefix, nameRead.count], [false, 'sid', 4]);
assert.equal(model.decodeScriptCookieRecord(golden('script cookie version 2 read')).readRecord, true);
}

console.log(`PASS network request wire: ${cases.length} C++ golden records agree with Python and the UI decoders; ` +
  'rows join exact target/body/response-body/header/cookie children, truncated, metadata-only, malformed, missing, partial and redirect cases; script cookie records decode');
