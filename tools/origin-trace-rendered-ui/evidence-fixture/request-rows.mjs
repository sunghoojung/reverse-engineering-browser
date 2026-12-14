// Traffic rows without bodies: the time-adjacent request, the scrolling
// synthetic requests, rows only the renderer finishes, and a service worker
// request linked to the tab that registered it.
import assert from 'node:assert/strict';
import {FIXTURE_TAB_ID, HOSTILE_URL, MEMORY_CACHE_HOST, MEMORY_CACHE_TARGET, REGISTRANT_HOST, SERVICE_WORKER_FAILED_HOST,
  SERVICE_WORKER_LOST_HOST, SYNTHETIC_REQUEST_COUNT} from './constants.mjs';
import {hex} from './store.mjs';
import {requestTargetPayload} from './network-payloads.mjs';

// A request whose renderer and browser records no initiator edge joined, as on a
// live capture where initiator resolution did not close. The renderer record sits
// 113 us before request_started in its own process, so Flow Lineage reports it as
// a time-adjacent row after the missing-predecessor gap, outside coverage.
export const TIME_ADJACENT_HOST = 'adjacent.trace.test';
function timeAdjacentRequest(template, firstSequence, firstTime) {
  const requestId = '2000', renderer = 41, start = BigInt(firstTime) + 1_000_000n;
  assert.notEqual(template.process_id, renderer, 'the renderer record needs its own process');
  // Sequence numbers are per process. The renderer row keeps its own stream at
  // 1; browser rows continue firstSequence without a hole. Sharing one counter
  // across both processes invented a fingerprint sequence-gap ID on the browser
  // stream and made coverage look partial for an unrelated VM budget check.
  const browser = {initiator_process_id: renderer, initiator_request_id: Number(requestId)};
  const rows = [
    [{process_id: renderer, initiator_process_id: 0, initiator_request_id: 0, sequence_number: '1'},
      'request_initiated', `GET ${TIME_ADJACENT_HOST}`, 0, 0n],
    [{...browser, sequence_number: String(firstSequence)},
      'request_started', `GET ${TIME_ADJACENT_HOST}`, 0, 113_000n],
    [{...browser, sequence_number: String(firstSequence + 1)},
      'response_started', 'application/json', 200, 400_000n],
    [{...browser, sequence_number: String(firstSequence + 2)},
      'request_completed', 'completed', 200, 900_000n],
  ];
  return rows.map(([fields, type, text, status, offset]) => ({...template, ...fields,
    monotonic_time_ns: String(start + offset), request_id: requestId,
    parent_event_id: '0', type, status_code: status, payload_size: Buffer.byteLength(text), payload: hex(text)}));
}

// Enough native network rows to require list scrolling, one with a hostile URL.
// Each completion records the lengths Size shows (syntheticTransferSize).
export const syntheticTransferSize = index => 1000 + index * 10;
function syntheticRequests(template, firstSequence, firstTime) {
  const events = [];
  let sequence = firstSequence, time = BigInt(firstTime);
  for (let index = 0; index < SYNTHETIC_REQUEST_COUNT; index += 1) {
    const requestId = String(1000 + index);
    // Native network payloads carry the method and host only.
    const url = index === 7 ? HOSTILE_URL : `item-${index}.scroll.test`;
    const lengths = {encoded_data_length: String(syntheticTransferSize(index)), decoded_body_length: String(2000 + index)};
    const steps = [['request_initiated', `GET ${url}`, 0], ['request_started', `GET ${url}`, 0],
      ['response_started', 'application/json; protocol=h2', 200], ['request_completed', 'completed', 200, lengths]];
    let parent = '0';
    for (const [type, text, status, extra = {}] of steps) {
      time += 1000n;
      const event = {...template, sequence_number: String(sequence), monotonic_time_ns: String(time), request_id: requestId,
        parent_event_id: parent, type, status_code: status, payload_size: Buffer.byteLength(text), payload: hex(text), ...extra};
      parent = event.sequence_number;
      sequence += 1;
      events.push(event);
    }
  }
  return events;
}

// A memory-cache reuse with its content target, and a page request its service
// worker ended without a response, in a renderer stream of their own.
function rendererAnsweredRequests(template, events) {
  const processId = 4343;
  assert(!events.some(event => event.session_id === template.session_id && event.process_id === processId), 'renderer stream must be its own');
  let sequence = 0, time = BigInt(events.at(-1).monotonic_time_ns);
  const row = (type, payload, extra) => {
    sequence += 1;
    time += 1000n;
    const event = {...template, process_id: processId, thread_id: processId, sequence_number: String(sequence),
      monotonic_time_ns: String(time), tab_id: FIXTURE_TAB_ID, type, navigation_id: '0', artifact_id: '0',
      parent_event_id: '0', status_code: 0, error_code: 0, encoded_data_length: '0', decoded_body_length: '0',
      resource_type: 0, flags: 0, browser_context_id_high: '0', browser_context_id_low: '0', initiator_request_id: 0,
      initiator_process_id: 0, payload_truncated: false, payload_size: payload.length / 2, payload, ...extra};
    delete event.scheme_class;
    delete event.loader_kind;
    return Object.assign(event, extra);
  };
  const reusePayload = Buffer.alloc(128);
  reusePayload.writeUInt16LE(1, 0);
  reusePayload.writeUInt16LE(128, 2);
  reusePayload[4] = 1;
  reusePayload[6] = MEMORY_CACHE_HOST.length;
  reusePayload.write(MEMORY_CACHE_HOST, 8, 'ascii');
  const reused = row('memory_cache_reuse', reusePayload.toString('hex'),
    {request_id: '5000', scheme_class: 2, loader_kind: 16, status_code: 200, decoded_body_length: '2048'});
  const target = row('request_target', requestTargetPayload(MEMORY_CACHE_TARGET), {request_id: '5000', parent_event_id: reused.sequence_number});
  const start = row('request_initiated', hex(`GET ${SERVICE_WORKER_FAILED_HOST}`), {request_id: '5001', scheme_class: 2, loader_kind: 16});
  const startTarget = row('request_target', requestTargetPayload('/api?id=7'), {request_id: '5001', parent_event_id: start.sequence_number});
  const failed = row('request_failed', hex('failed'), {request_id: '5001', scheme_class: 2, error_code: -2, flags: 4});
  const lostStart = row('request_initiated', hex(`GET ${SERVICE_WORKER_LOST_HOST}`), {request_id: '5002', scheme_class: 2, loader_kind: 16});
  const lostTarget = row('request_target', requestTargetPayload('/lost?id=9'), {request_id: '5002', parent_event_id: lostStart.sequence_number});
  // The gap has no request ID of its own, so the store read of the row lacks it.
  const lost = row('gap', hex('service_worker_end_lost'), {request_id: '0', frame_id: '0',
    initiator_process_id: processId, initiator_request_id: 5002});
  return [reused, target, start, startTarget, failed, lostStart, lostTarget, lost];
}

// A renderer-only service-worker request linked to the fixture tab as its
// registrant (request_tab_link kind 5), and two requests of a service worker no
// page used, counted as class 68 (protocol/native-network-v3.md).
function serviceWorkerRegistrantRequest(template, firstSequence, firstTime) {
  const renderer = 5161, fold = '4660';
  let sequence = firstSequence, time = BigInt(firstTime);
  const base = {...template, navigation_id: '0', artifact_id: '0', parent_event_id: '0', status_code: 0, error_code: 0,
    encoded_data_length: '0', decoded_body_length: '0', resource_type: 0, flags: 0, payload_truncated: false};
  const at = (fields, payload) => {
    time += 1000n;
    return {...base, monotonic_time_ns: String(time), ...fields, payload_size: payload.length / 2, payload};
  };
  const workerRecord = {process_id: renderer, thread_id: renderer, request_id: '61', frame_id: fold, tab_id: 0, scheme_class: 2};
  const start = at({...workerRecord, sequence_number: '1', type: 'request_initiated', loader_kind: 19}, hex(`GET ${REGISTRANT_HOST}`));
  const done = at({...workerRecord, sequence_number: '2', type: 'request_completed', status_code: 200}, hex('completed'));
  const browser = (fields, bytes) => at({sequence_number: String(sequence++), request_id: '0', ...fields}, bytes.toString('hex'));
  const set = Buffer.alloc(128);
  set.writeUInt16LE(1, 0); set.writeUInt16LE(128, 2); set[4] = 19; set.writeBigUInt64LE(1n, 8);
  set.writeUInt32LE(1, 16); set.writeUInt16LE(1, 20); set.writeUInt32LE(FIXTURE_TAB_ID, 24);
  const link = Buffer.alloc(24);
  link.writeUInt16LE(1, 0); link.writeUInt16LE(24, 2); link[4] = 5; link.writeBigUInt64LE(1n, 8); link.writeUInt32LE(1, 16);
  const counted = Buffer.alloc(16);
  counted.writeUInt16LE(1, 0); counted.writeUInt16LE(16, 2); counted[4] = 68; counted.writeBigUInt64LE(2n, 8);
  return [start, done,
    browser({type: 'tab_set', tab_id: FIXTURE_TAB_ID, frame_id: fold}, set),
    browser({type: 'request_tab_link', tab_id: FIXTURE_TAB_ID, frame_id: fold, parent_event_id: start.sequence_number,
      initiator_process_id: renderer, initiator_request_id: 61}, link),
    browser({type: 'capture_exclusion', tab_id: 0, frame_id: '0', initiator_process_id: 0, initiator_request_id: 0}, counted)];
}

export {timeAdjacentRequest, syntheticRequests, rendererAnsweredRequests, serviceWorkerRegistrantRequest};
