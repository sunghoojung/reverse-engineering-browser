// Requests whose headers, cookies and bodies the fixture retains: the content
// and metadata-only sessions, budget and disk-reserve refusals, and the body
// cases the proxy never sees.
import {createHash} from 'node:crypto';
import {BODY_CASE_PROCESS, BUDGET_HOST, BUDGET_TARGET, CACHED_HEADERS_HOST, COOKIE_VALUE_MARKER, DISK_RESERVE_HOST, FIXTURE_TAB_ID,
  HEADER_VALUE_MARKER, HEX_BODY_BYTES, HEX_BODY_HOST, METADATA_BODY_HOST, PARTIAL_HOST, REQUEST_BODY_HOST, REQUEST_BODY_MARKER,
  REQUEST_BODY_TARGET, RESPONSE_BODY_HOST, RESPONSE_BODY_MARKER, REUSED_HOST, REUSED_MARKER, REUSED_TARGET,
  WORKER_ANSWER_HOST} from './constants.mjs';
import {artifact, hex} from './store.mjs';
import {budgetResponsePayload, cookieListBytes, cookieListPayload, diskReserveRequestBodyPayload, diskReserveResponsePayload,
  headerBlockPayload, requestBodyPayload, requestTargetPayload, requestTargetPayloadV2, responseBodyPayload, responseBodyRecord,
  scriptCookiePayload} from './network-payloads.mjs';

// Two POSTs from the browser stream: one retained by a content session with its
// target, body record, body artifact and receiver acknowledgment as exact
// children, and one from a metadata-only session with only its body summary.
async function requestBodyRequests(template, firstSequence, firstTime, artifactsRoot) {
  const body = Buffer.from(JSON.stringify({sitekey: 'site-key', note: REQUEST_BODY_MARKER, motionData: 'm'.repeat(600)}));
  const metadataBody = Buffer.from('v=1&answers=redacted-by-session');
  let sequence = firstSequence, time = BigInt(firstTime);
  const events = [];
  const row = (fields, type, payload, extra = {}) => {
    time += 1000n;
    // Browser network records carry no navigation, transfer sizes or error.
    const event = {...template, ...fields, sequence_number: String(sequence), monotonic_time_ns: String(time),
      type, navigation_id: '0', artifact_id: '0', parent_event_id: '0', status_code: 0, error_code: 0,
      encoded_data_length: '0', decoded_body_length: '0', resource_type: 0, flags: 0, payload_truncated: false,
      payload_size: payload.length / 2, payload, ...extra};
    sequence += 1;
    events.push(event);
    return event;
  };
  const retained = {request_id: '3000'};
  const start = row(retained, 'request_started', hex(`POST ${REQUEST_BODY_HOST}`), {resource_type: 13});
  row(retained, 'request_target', requestTargetPayload(REQUEST_BODY_TARGET), {parent_event_id: start.sequence_number});
  const record = row(retained, 'request_body', requestBodyPayload({state: 4, content: true, bytes: body, captured: body.length}),
    {parent_event_id: start.sequence_number, artifact_id: '320'});
  const sentBlock = Buffer.from(`:method: POST\r\n:path: /getcaptcha/site-key\r\ncookie: sid=fixture\r\nx-note: ${HEADER_VALUE_MARKER}\r\n`);
  // What the network stack received, and the browser's copy, which Chromium sends without Set-Cookie.
  const receivedBlock = Buffer.from('content-type: application/json\r\nset-cookie: hc=1; Secure; HttpOnly\r\n');
  const deliveredBlock = Buffer.from('content-type: application/json\r\n');
  const sent = row(retained, 'request_headers', headerBlockPayload({source: 2, block: sentBlock}),
    {parent_event_id: start.sequence_number, artifact_id: '321'});
  const sentCookies = cookieListBytes(1, [{strings: ['sid', 'fixture', 'api.body.test', '/', '', '']},
    {strings: ['pref', 'dark', 'api.body.test', '/settings', '', ''], exclusions: 1n << 5n, flags: 0x01, sameSite: 4}]);
  const sentList = row(retained, 'cookie_list', cookieListPayload(1, sentCookies, 2, 1),
    {parent_event_id: start.sequence_number, artifact_id: '323'});
  const received = row(retained, 'response_headers', headerBlockPayload({source: 2, block: receivedBlock, status: 200}),
    {parent_event_id: start.sequence_number, artifact_id: '322'});
  const response = row(retained, 'response_started', hex('application/json'), {status_code: 200});
  const delivered = row(retained, 'response_headers', headerBlockPayload({source: 1, block: deliveredBlock, status: 200}),
    {parent_event_id: response.sequence_number, artifact_id: '326'});
  const receivedCookies = cookieListBytes(2, [{strings: ['hc', '1', 'api.body.test', '/', '', 'hc=1; Secure; HttpOnly']},
    {strings: ['track', COOKIE_VALUE_MARKER, 'api.body.test', '/', '', `track=${COOKIE_VALUE_MARKER}; SameSite=None`],
      exclusions: 1n << 8n, flags: 0x01, sameSite: 2}]);
  const receivedList = row(retained, 'cookie_list', cookieListPayload(2, receivedCookies, 2, 1),
    {parent_event_id: start.sequence_number, artifact_id: '324'});
  row({request_id: '0'}, 'script_cookie', scriptCookiePayload('sid', 'fixture'));
  row(retained, 'request_completed', hex('completed'), {status_code: 200});
  row({...retained, category: 'artifact'}, 'artifact_captured', hex('accepted'),
    {artifact_id: '320', parent_event_id: record.sequence_number});
  const metadata = {request_id: '3001'};
  const metadataStart = row(metadata, 'request_started', hex(`POST ${METADATA_BODY_HOST}`), {resource_type: 13});
  row(metadata, 'request_body', requestBodyPayload({state: 3, content: false, bytes: metadataBody,
    contentType: 'application/x-www-form-urlencoded'}), {parent_event_id: metadataStart.sequence_number});
  row(metadata, 'response_started', hex('application/json'), {status_code: 200});
  row(metadata, 'request_completed', hex('completed'), {status_code: 200});
  const bodyArtifact = await artifact(artifactsRoot, {artifact_id: '320', session_id: template.session_id, navigation_id: '0',
    frame_id: template.frame_id, creator_event_id: record.sequence_number, execution_context_id: '0',
    capture_origin: 'network_request', kind: 'request_body', mime_type: 'application/json', sensitive: true,
    url: `https://${REQUEST_BODY_HOST}${REQUEST_BODY_TARGET}`}, body);
  const headerArtifacts = [];
  for (const [id, kind, creator, bytes] of [['321', 'request_headers', sent, sentBlock], ['322', 'response_headers', received, receivedBlock],
    ['323', 'cookie_list', sentList, sentCookies], ['324', 'cookie_list', receivedList, receivedCookies],
    ['326', 'response_headers', delivered, deliveredBlock]]) {
    headerArtifacts.push(await artifact(artifactsRoot, {artifact_id: id, session_id: template.session_id, navigation_id: '0',
      frame_id: template.frame_id, creator_event_id: creator.sequence_number, execution_context_id: '0',
      capture_origin: 'network_request', kind, mime_type: kind === 'cookie_list' ? 'application/x-reb-cookie-list' : 'text/plain',
      sensitive: true, url: `https://${REQUEST_BODY_HOST}${REQUEST_BODY_TARGET}`}, bytes));
  }
  // The response body artifact is created by response_started, its record's parent.
  const answer = Buffer.from(JSON.stringify({challenge: 'c1', tasks: [{id: 1, note: RESPONSE_BODY_MARKER}], pass: false}));
  const responding = {request_id: '3002'};
  row(responding, 'request_started', hex(`GET ${RESPONSE_BODY_HOST}`), {resource_type: 13});
  const responded = row(responding, 'response_started', hex('application/json'), {status_code: 200});
  row(responding, 'response_body', responseBodyPayload(answer), {parent_event_id: responded.sequence_number, artifact_id: '325'});
  row(responding, 'request_completed', hex('completed'), {status_code: 200});
  row({...responding, category: 'artifact'}, 'artifact_captured', hex('accepted'),
    {artifact_id: '325', parent_event_id: responded.sequence_number});
  // Answered by the HTTP cache: its provisional block, refused by the session
  // budget, is all there is, and the Headers tab and footer say why.
  const browserContext = template.browser_context_id_high !== '0' || template.browser_context_id_low !== '0'
    ? {} : {browser_context_id_high: '5', browser_context_id_low: '6'};
  const cached = {request_id: '3003', ...browserContext};
  const cachedStart = row(cached, 'request_started', hex(`GET ${CACHED_HEADERS_HOST}`), {resource_type: 2});
  row(cached, 'request_headers', headerBlockPayload({source: 1, block: Buffer.from('accept: text/css\r\n'), policy: 2, state: 7}),
    {parent_event_id: cachedStart.sequence_number});
  row(cached, 'response_started', hex('text/css'), {status_code: 200, flags: 2});
  row(cached, 'request_completed', hex('completed'), {status_code: 200});
  const refused = {request_id: '3004'};
  const refusedStart = row(refused, 'request_started', hex(`POST ${BUDGET_HOST}`), {resource_type: 13});
  row(refused, 'request_target', requestTargetPayloadV2(BUDGET_TARGET, 4), {parent_event_id: refusedStart.sequence_number});
  row(refused, 'request_body', requestBodyPayload({state: 10, content: true, bytes: Buffer.from('{"events":[1,2,3]}')}),
    {parent_event_id: refusedStart.sequence_number});
  const refusedResponse = row(refused, 'response_started', hex('application/json'), {status_code: 200});
  row(refused, 'response_body', budgetResponsePayload(2048), {parent_event_id: refusedResponse.sequence_number});
  row(refused, 'request_completed', hex('completed'), {status_code: 200});
  const reserved = {request_id: '3005'};
  const reservedStart = row(reserved, 'request_started', hex(`POST ${DISK_RESERVE_HOST}`), {resource_type: 13});
  row(reserved, 'request_body', diskReserveRequestBodyPayload(18), {parent_event_id: reservedStart.sequence_number});
  const reservedResponse = row(reserved, 'response_started', hex('application/json'), {status_code: 200});
  row(reserved, 'response_body', diskReserveResponsePayload(4096), {parent_event_id: reservedResponse.sequence_number});
  row(reserved, 'request_completed', hex('completed'), {status_code: 200});
  const responseArtifact = await artifact(artifactsRoot, {artifact_id: '325', session_id: template.session_id, navigation_id: '0',
    frame_id: template.frame_id, creator_event_id: responded.sequence_number, execution_context_id: '0',
    capture_origin: 'network_response', kind: 'response_body', mime_type: 'application/json', sensitive: true,
    url: `https://${RESPONSE_BODY_HOST}/challenge`}, answer);
  return {events, artifacts: [bodyArtifact, ...headerArtifacts, responseArtifact]};
}

// Artifact IDs 370 to 373; every other fixture ID is distinct from them.
async function bodyCaseRequests(template, firstSequence, firstTime, artifactsRoot) {
  const renderer = BODY_CASE_PROCESS, workerRenderer = BODY_CASE_PROCESS + 1;
  let browserSequence = firstSequence, rendererSequence = 0, time = BigInt(firstTime);
  const events = [], artifacts = [];
  const base = {...template, navigation_id: '0', artifact_id: '0', parent_event_id: '0', status_code: 0, error_code: 0,
    encoded_data_length: '0', decoded_body_length: '0', resource_type: 0, flags: 0, payload_truncated: false, tab_id: FIXTURE_TAB_ID};
  const record = (fields, type, payload, extra = {}) => {
    time += 1000n;
    const event = {...base, ...fields, monotonic_time_ns: String(time), type, payload_size: payload.length / 2, payload, ...extra};
    events.push(event);
    return event;
  };
  const browser = (request, type, payload, extra = {}) => record({sequence_number: String(browserSequence++), request_id: request,
    browser_context_id_high: '5', browser_context_id_low: '6'}, type, payload, extra);
  const rendered = (request, type, payload, extra = {}) => {
    rendererSequence += 1;
    const event = record({process_id: renderer, thread_id: renderer, sequence_number: String(rendererSequence), request_id: request,
      browser_context_id_high: '0', browser_context_id_low: '0', initiator_process_id: 0, initiator_request_id: 0}, type, payload, extra);
    delete event.scheme_class;
    delete event.loader_kind;
    return Object.assign(event, extra);
  };
  const retain = async (id, creator, bytes, mime, url) => {
    const stored = await artifact(artifactsRoot, {artifact_id: id, session_id: template.session_id, navigation_id: '0',
      frame_id: template.frame_id, creator_event_id: creator.sequence_number, execution_context_id: '0',
      capture_origin: 'network_response', kind: 'response_body', mime_type: mime, sensitive: true, url}, bytes);
    artifacts.push(stored);
    return createHash('sha256').update(bytes).digest();
  };
  // A body a later reuse names, then the reuse (payload version 2, bit 2).
  const sprite = Buffer.from(JSON.stringify({sprite: 'cache', note: REUSED_MARKER}));
  const owner = {initiator_process_id: renderer, initiator_request_id: 61};
  rendered('61', 'request_initiated', hex(`GET ${REUSED_HOST}`), {scheme_class: 2, loader_kind: 16});
  browser('3100', 'request_started', hex(`GET ${REUSED_HOST}`), {...owner, resource_type: 13});
  const loaded = browser('3100', 'response_started', hex('application/json'), {...owner, status_code: 200});
  const spriteDigest = await retain('370', loaded, sprite, 'application/json', `https://${REUSED_HOST}/sprite.json`);
  browser('3100', 'response_body', responseBodyRecord(1, sprite.length, sprite.length, spriteDigest),
    {...owner, parent_event_id: loaded.sequence_number, artifact_id: '370'});
  browser('3100', 'request_completed', hex('completed'), {...owner, status_code: 200, decoded_body_length: String(sprite.length)});
  const reuse = Buffer.alloc(128);
  reuse.writeUInt16LE(2, 0);
  reuse.writeUInt16LE(128, 2);
  reuse[4] = 5;
  reuse[5] = 4;
  reuse[6] = REUSED_HOST.length;
  reuse.write(REUSED_HOST, 8, 'ascii');
  const reused = rendered('62', 'memory_cache_reuse', reuse.toString('hex'), {scheme_class: 2, loader_kind: 16, status_code: 200,
    decoded_body_length: String(sprite.length), initiator_process_id: renderer, initiator_request_id: 61});
  rendered('62', 'request_target', requestTargetPayload(REUSED_TARGET), {parent_event_id: reused.sequence_number});
  // The page's request its service worker answered, and the worker's own fetch
  // of the same URL while the page's request was open.
  const page = rendered('63', 'request_initiated', hex(`GET ${WORKER_ANSWER_HOST}`), {scheme_class: 2, loader_kind: 16});
  rendered('63', 'request_target', requestTargetPayload('/feed?x=1'), {parent_event_id: page.sequence_number});
  // The worker controls the fixture tab's page, so its fetch has that tab.
  const worker = {initiator_process_id: workerRenderer, initiator_request_id: 7, tab_id: FIXTURE_TAB_ID};
  const fetched = browser('3101', 'request_started', hex(`GET ${WORKER_ANSWER_HOST}`), {...worker, flags: 4, resource_type: 13});
  browser('3101', 'request_target', requestTargetPayload('/feed?x=1'), {...worker, parent_event_id: fetched.sequence_number});
  const feed = Buffer.from('{"feed":[1,2,3]}');
  const feedStarted = browser('3101', 'response_started', hex('application/json'), {...worker, status_code: 200});
  const feedDigest = await retain('371', feedStarted, feed, 'application/json', `https://${WORKER_ANSWER_HOST}/feed?x=1`);
  browser('3101', 'response_body', responseBodyRecord(1, feed.length, feed.length, feedDigest),
    {...worker, parent_event_id: feedStarted.sequence_number, artifact_id: '371'});
  browser('3101', 'request_completed', hex('completed'), {...worker, status_code: 200});
  rendered('63', 'request_completed', hex('completed'), {scheme_class: 2, status_code: 200, flags: 4,
    decoded_body_length: String(feed.length)});
  // An event stream still open: its second snapshot.
  const stream = Buffer.from('data: one\n\n'.repeat(100));
  browser('3102', 'request_started', hex(`GET ${PARTIAL_HOST}`), {resource_type: 13});
  const opened = browser('3102', 'response_started', hex('text/event-stream'), {status_code: 200});
  const streamDigest = await retain('372', opened, stream, 'text/event-stream', `https://${PARTIAL_HOST}/events`);
  browser('3102', 'response_body', responseBodyRecord(3, stream.length, stream.length, streamDigest, 2, 'text/event-stream'),
    {parent_event_id: opened.sequence_number, artifact_id: '372'});
  // A binary body longer than one 256 KiB hex window.
  const blob = Buffer.alloc(HEX_BODY_BYTES);
  for (let offset = 0; offset < blob.length; offset += 1) blob[offset] = (offset * 13 + 1) & 0xff;
  browser('3103', 'request_started', hex(`GET ${HEX_BODY_HOST}`), {resource_type: 13});
  const binary = browser('3103', 'response_started', hex('application/octet-stream'), {status_code: 200});
  const blobDigest = await retain('373', binary, blob, 'application/octet-stream', `https://${HEX_BODY_HOST}/blob.bin`);
  browser('3103', 'response_body', responseBodyRecord(1, blob.length, blob.length, blobDigest, 0, 'application/octet-stream'),
    {parent_event_id: binary.sequence_number, artifact_id: '373'});
  browser('3103', 'request_completed', hex('completed'), {status_code: 200, decoded_body_length: String(blob.length)});
  return {events, artifacts};
}

export {requestBodyRequests, bodyCaseRequests};
