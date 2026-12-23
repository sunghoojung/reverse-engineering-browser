/* The Evidence screen's observation model: one range of stored records grouped
 * by what they record about the selected request, with their artifact references
 * and decoded fields. evidence_package.js draws it; evidence_records.js reads
 * the records the range does not hold. It loads after the evidence models. */

// Investigation is a read-only projection of one range of stored records: the
// newest window the poll keeps current, or an older range read by byte cursor
// (GET /api/events before= or after=). Keep it separate from package
// selection: highlighting a record never exports it.
const evidenceObservationLimit = 5000;
const evidenceObservationPage = 50;
const evidenceRelationshipGroups = [
  ['request', 'Request records', 'What was recorded for this request itself'],
  ['parent', 'Recorded parent links', 'Explicit parent identifiers; no value-flow claim'],
  ['context', 'Same captured context', 'Correlation only; no recorded request link'],
  ['unlinked', 'Unlinked records', 'No demonstrated relationship to the selected request']
];
function evidenceEventKey(event) {
  const key = evidencePackageKey('event', event);
  return key ? `${key.session_id}:${key.process_id}:${key.sequence_number}` : null;
}
const evidenceArtifactOutcomes = new Set(['artifact_captured', 'artifact_capture_failed']);
const evidenceRequestLinks = new Set(['request_tab_link', 'request_extension_link']);
// The exact record an event names as its parent. A sequence number belongs to
// one process. The browser's outcome of an artifact a renderer sent, and its
// link of a renderer's request, name that renderer's record: they carry no
// request ID of their own and the renderer as initiator_process_id
// (protocol/native-compiled-scripts-v3.md, protocol/native-network-v3.md).
function evidenceParentKey(event) {
  if (!event?.parent_event_id || event.parent_event_id === '0') return null;
  const renderer = event.initiator_process_id > 0 && event.request_id === '0' &&
    (evidenceArtifactOutcomes.has(event.type) || evidenceRequestLinks.has(event.type));
  return `${event.session_id}:${renderer ? event.initiator_process_id : event.process_id}:${event.parent_event_id}`;
}
function evidenceRequestKey(request) {
  if (!request) return null;
  const events = request.events ?? [];
  const root = events.find(event => event.type === 'request_started') ?? events.find(event => event.type === 'request_initiated') ?? events[0];
  return JSON.stringify(['native', request.id, evidenceEventKey(root), root?.request_id ?? null]);
}
function evidenceArtifactReference(event, artifacts, index = null) {
  if (!event.artifact_id || event.artifact_id === '0') return {status: 'none', message: 'No artifact reference was recorded.'};
  const matches = index?.byKey.get(`${event.session_id}:${event.artifact_id}`) ?? (index ? [] : artifacts.filter(value => value.session_id === event.session_id && value.artifact_id === event.artifact_id));
  if (matches.length !== 1) return {status: matches.length ? 'ambiguous' : 'missing', message: matches.length ? 'More than one descriptor has this exact artifact identity.' : 'The referenced artifact is absent from the retained catalog.'};
  const stored = matches[0];
  // Source controllers attach cached text and analyses to descriptors. None of
  // those payloads belong in this metadata projection or its render signatures.
  const artifact = {session_id: stored.session_id, artifact_id: stored.artifact_id, sha256: stored.sha256, byte_size: stored.byte_size,
    kind: artifactKinds.has(stored.kind) ? stored.kind : 'unknown', url: typeof stored.url === 'string' ? stored.url.slice(0, 2048) : '',
    urlTruncated: typeof stored.url === 'string' && stored.url.length > 2048, capture_origin: artifactCaptureOrigins.has(stored.capture_origin) ? stored.capture_origin : 'unknown'};
  const key = evidencePackageKey('artifact', artifact);
  if (!key || !/^[0-9a-f]{64}$/.test(artifact.sha256) || !Number.isSafeInteger(artifact.byte_size) || artifact.byte_size < 0) return {status: 'unknown', message: 'The artifact hash or original byte size is unknown.'};
  const identity = {type: 'captured-artifact', session: key.session_id, artifact: key.artifact_id, sha256: artifact.sha256, bytes: artifact.byte_size};
  const ambiguous = (index?.idCounts.get(event.artifact_id) ?? artifacts.filter(value => value.artifact_id === event.artifact_id).length) !== 1;
  return {status: ambiguous ? 'ambiguous' : 'ready', artifact, identity,
    message: ambiguous ? 'The artifact ID is reused across retained sessions. Sources cannot select it unambiguously.' : 'Exact session and artifact reference. This does not establish which source produced the operation.'};
}
function evidencePayload(event) {
  try {
    const bytes = bytesFromHex(event.payload);
    const text = new TextDecoder('utf-8', {fatal: true}).decode(bytes);
    return /[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(text) ? {text: event.payload, encoding: 'hex'} : {text, encoding: 'UTF-8'};
  } catch { return {text: event.payload ?? '', encoding: 'hex'}; }
}
// The browser adds this to a request's end when nothing asked for the target of its last redirect.
const evidenceRedirectNotFollowed = payload => payload.encoding === 'UTF-8' && payload.text.endsWith('; redirect_not_followed');
function evidenceObservationLabel(event, payload) {
  if (event.type === 'request_failed' && evidenceRedirectNotFollowed(payload)) return 'Redirect not followed';
  if (event.category === 'network' && event.type === 'request_failed' && event.protocol_version >= 3 &&
      event.error_code === -3 && payload.encoding === 'UTF-8' && ['proxy_destroyed', 'redirect_handoff'].includes(payload.text)) {
    return 'Network observation ended';
  }
  const labels = {artifact_captured: 'Artifact retained', vm_finding: 'VM finding recorded', api_call: 'API operation marker',
    request_target: 'Request URL', cookie_list: 'Cookies', wasm_dispatch_observation: 'Wasm dispatch sample', wasm_indirect_observation: 'Wasm indirect call sample',
    websocket_recorder: 'WebSocket recorder', websocket_opened: 'WebSocket handshake', websocket_messages: 'WebSocket log segment',
    websocket_closed: 'WebSocket end'};
  return ['api_call', 'property_read'].includes(event.type) && payload.encoding === 'UTF-8' && payload.text
    ? payload.text.slice(0, 160) : labels[event.type] ?? evidenceWords(event.type);
}
// A field or type name as words: request_body and headerCount read "Request
// body" and "Header count".
function evidenceWords(name) {
  const words = name.replaceAll('_', ' ').replace(/([a-z0-9])([A-Z])/g, (_, left, right) => `${left} ${right.toLowerCase()}`)
    .replace(/\b(?:csp|dom|js|vm|id)\b/g, word => word.toUpperCase()).replace(/\bsha256\b/, 'SHA-256');
  return `${words[0].toUpperCase()}${words.slice(1)}`;
}
// Fixed-layout payloads the evidence models already decode, as text beside the
// raw hex. A record its decoder refuses has no decoded fields.
const evidenceDecoders = {
  request_target: event => decodeRequestTargetRecord(event), request_body: event => decodeRequestBodyRecord(event),
  response_body: event => decodeResponseBodyRecord(event), request_headers: event => decodeHeaderBlockRecord(event),
  response_headers: event => decodeHeaderBlockRecord(event), cookie_list: event => decodeCookieListRecord(event),
  script_cookie: event => decodeScriptCookieRecord(event), memory_cache_reuse: event => decodeMemoryCacheReuse(event),
  wasm_dispatch_observation: event => decodeNativeWasmObservation(event),
  wasm_indirect_observation: event => decodeNativeWasmIndirectObservation(event),
  wasm_dispatch_overflow: event => decodeWasmOverflow(event), wasm_indirect_overflow: event => decodeWasmOverflow(event),
  websocket_recorder: event => evidenceWebSocketFields(event), websocket_opened: event => evidenceWebSocketFields(event),
  websocket_messages: event => evidenceWebSocketFields(event), websocket_closed: event => evidenceWebSocketFields(event)
};
// Each direction's counts under their own names: sent.messages reads "Sent messages".
function evidenceWebSocketFields(event) {
  const record = decodeWebSocketRecord(event);
  return record && Object.fromEntries(Object.entries(record).flatMap(([name, value]) => value && typeof value === 'object'
    ? Object.entries(value).map(([key, count]) => [`${name}${key[0].toUpperCase()}${key.slice(1)}`, count]) : [[name, value]]));
}
// Identities stay in Provenance, under their own names.
const evidenceIdentityFields = new Set(['artifactId', 'sequenceNumber', 'parentEventId', 'sessionId', 'processId', 'monotonicTimeNs', 'version']);
const evidenceCodeFields = new Set(['kind', 'source', 'state', 'direction', 'retention', 'js_invocation_state', 'closer']);
const evidenceWasmResolutions = ['resolved', 'null', 'out of bounds', 'foreign', 'unresolved'];
// Only shown and searched rows are decoded, once per record.
const evidenceDecodedRecords = new WeakMap();
function evidenceDecodedFields(event) {
  if (!evidenceDecodedRecords.has(event)) evidenceDecodedRecords.set(event, evidenceDecode(event));
  return evidenceDecodedRecords.get(event);
}
function evidenceDecode(event) {
  const decoded = Object.hasOwn(evidenceDecoders, event.type) ? evidenceDecoders[event.type](event) : null;
  if (typeof decoded === 'string') return [['Decoded', decoded]];
  return Object.entries(decoded ?? {}).flatMap(([name, value]) => {
    if (evidenceIdentityFields.has(name) || value === null || value === undefined || value === false || value === '') return [];
    if (Array.isArray(value)) return value.length ? [[evidenceWords(name), value.join(', ')]] : [];
    if (typeof value === 'object') return [];
    if (name === 'resolution') return [['Resolution', evidenceWasmResolutions[value] ?? String(value)]];
    return [[evidenceWords(name), value === true ? 'Yes' : evidenceCodeFields.has(name) ? String(value).replaceAll('_', ' ') : String(value)]];
  });
}
function evidenceObservationOutcome(event) {
  if (event.type === 'api_call' || event.type === 'property_read') return 'Outcome not recorded';
  if (event.category === 'network' && event.type === 'request_failed' && event.protocol_version >= 3 && event.error_code === -3) {
    const payload = evidencePayload(event);
    if (payload.encoding === 'UTF-8' && ['proxy_destroyed', 'redirect_handoff'].includes(payload.text)) {
      return `Observation ended · ${payload.text === 'redirect_handoff' ? 'redirect handoff' : 'proxy destroyed'}; final network outcome unavailable`;
    }
  }
  if (event.type === 'request_failed' && evidenceRedirectNotFollowed(evidencePayload(event))) {
    return `Nothing asked for where the last redirect went · error ${event.error_code}`;
  }
  if (event.type === 'request_failed') return `Failure recorded · error ${event.error_code}`;
  if (event.type === 'request_completed' || event.type === 'response_completed') return `Completion record${event.status_code > 0 ? ` · HTTP ${event.status_code}` : ''}`;
  if (event.type === 'artifact_captured') {
    const how = {completion_unobserved: 'its request reported no end', aborted: 'the answer broke off', cancelled: 'the load was stopped'}[evidencePayload(event).text];
    return `Receiver acknowledgment recorded${how ? `; ${how}, so the text may be cut short` : ''}`;
  }
  if (event.type === 'artifact_capture_failed') {
    return evidencePayload(event).text === 'capture_ended_before_acknowledgment'
      ? 'Capture ended before the receiver answered; the artifact store says whether it is there' : 'Capture failure recorded';
  }
  return 'This observation does not establish completion';
}
// The selected request's first lifecycle record, the zero of "after request start".
function evidenceRequestStart(request) {
  let start = null;
  for (const event of request?.events ?? []) {
    if (!['request_initiated', 'request_started'].includes(event?.type) || typeof event.monotonic_time_ns !== 'string' || !/^[0-9]{1,20}$/.test(event.monotonic_time_ns)) continue;
    const time = BigInt(event.monotonic_time_ns);
    if (start === null || time < start) start = time;
  }
  return start;
}
function evidenceSequenceObservations(events) {
  const streams = new Map();
  let arrivalDiscontinuities = 0, outOfOrderArrivals = 0, holes = 0n;
  for (const event of events) {
    const key = `${event.session_id}:${event.process_id}`, sequence = BigInt(event.sequence_number);
    const stream = streams.get(key) ?? {ids: new Set(), high: null};
    if (stream.high !== null && sequence > stream.high + 1n) arrivalDiscontinuities += 1;
    if (stream.high !== null && sequence < stream.high) outOfOrderArrivals += 1;
    stream.high = stream.high === null || sequence > stream.high ? sequence : stream.high;
    stream.ids.add(sequence); streams.set(key, stream);
  }
  // Arrival order can be out of sequence. Only sorted unique retained identities
  // establish numeric holes, and even these are not proof of capture loss.
  for (const stream of streams.values()) {
    const ids = [...stream.ids].sort((left, right) => left < right ? -1 : left > right ? 1 : 0);
    for (let index = 1; index < ids.length; index += 1) holes += ids[index] - ids[index - 1] - 1n;
  }
  return {holes: String(holes), arrivalDiscontinuities, outOfOrderArrivals};
}

// The catalog can hold hundreds of thousands of descriptors and every poll
// rebuilds the model, so its lookup is built once per catalog array. The app
// replaces the array when the catalog changes; a length check covers appends.
const evidenceArtifactIndexes = new WeakMap();
function evidenceArtifactIndex(artifacts) {
  const cached = evidenceArtifactIndexes.get(artifacts);
  if (cached?.length === artifacts.length) return cached.index;
  const index = {byKey: new Map(), idCounts: new Map()};
  for (const artifact of artifacts) {
    const key = `${artifact.session_id}:${artifact.artifact_id}`;
    const matches = index.byKey.get(key) ?? []; matches.push(artifact); index.byKey.set(key, matches);
    index.idCounts.set(artifact.artifact_id, (index.idCounts.get(artifact.artifact_id) ?? 0) + 1);
  }
  evidenceArtifactIndexes.set(artifacts, {length: artifacts.length, index});
  return index;
}
const evidenceRecordFields = ['protocol_version', 'session_id', 'sequence_number', 'monotonic_time_ns', 'navigation_id', 'frame_id', 'artifact_id', 'parent_event_id', 'request_id', 'process_id', 'thread_id', 'browser_context_id_high', 'browser_context_id_low', 'tab_id', 'status_code', 'error_code', 'category', 'type', 'payload', 'payload_truncated'];
const evidenceRecord = event => Object.fromEntries(evidenceRecordFields.filter(field => Object.hasOwn(event, field)).map(field => [field, event[field]]));

function evidenceObservationModel(context) {
  const window = (context.events ?? []).slice(-evidenceObservationLimit);
  const artifacts = context.artifacts ?? [];
  const artifactIndex = evidenceArtifactIndex(artifacts), artifactReferences = new Map();
  const records = new Map(), sources = new Map(), duplicates = new Set();
  let omitted = 0, queueMarkers = 0, namedMarkers = 0, refusalRecords = 0;
  for (const event of window) {
    if (!isBrokerEvent(event) || ![2, 3].includes(event.protocol_version)) { omitted += 1; continue; }
    // A named reason is a capture limit in its own category, not a queue drop.
    if (event.type === 'gap') { if (namedGapOf(event)) namedMarkers += 1; else queueMarkers += 1; continue; }
    const key = evidenceEventKey(event);
    if (!key) { omitted += 1; continue; }
    if (records.has(key)) { duplicates.add(key); continue; }
    sources.set(key, event);
    records.set(key, evidenceRecord(event));
    // A record in place of one the broker refused stays a row, and is counted.
    if (event.type === 'broker_refusal') refusalRecords += 1;
  }
  // Sequence observations describe the range in view, not records joined from elsewhere.
  const inView = [...records.values()], inRange = new Set(records.keys());
  const request = context.request;
  const join = (key, event) => {
    if (records.has(key)) return true;
    if (!isBrokerEvent(event) || ![2, 3].includes(event.protocol_version)) return false;
    sources.set(key, event); records.set(key, evidenceRecord(event));
    return true;
  };
  // The selected request's lifecycle and detail records are read by ID from the
  // request index, so they are part of the view whichever range of the store it
  // shows. Other records join them only by the parent they recorded.
  const requestKeys = new Set(), linked = new Set(), children = new Map(), outside = new Map();
  for (const event of ['live', 'demo'].includes(request?.origin) ? [...(request.events ?? []), ...(request.details ?? [])] : []) {
    if (event?.category !== 'network' || !(networkLifecycleTypes.has(event.type) || networkRequestDetailTypes.has(event.type))) continue;
    const key = evidenceEventKey(event);
    if (key && join(key, event)) requestKeys.add(key);
  }
  const addChild = (key, event) => {
    const parent = evidenceParentKey(event);
    if (!parent) return;
    if (children.has(parent)) children.get(parent).push(key); else children.set(parent, [key]);
  };
  if (requestKeys.size) {
    for (const [key, event] of sources) addChild(key, event);
    for (const event of context.outsideEvents ?? []) {
      const key = event?.type === 'gap' ? null : evidenceEventKey(event);
      if (key && !records.has(key) && !outside.has(key)) {outside.set(key, event); addChild(key, event);}
    }
  }
  const retained = key => records.has(key) && !duplicates.has(key);
  const walk = [...requestKeys].filter(retained);
  for (const key of walk) {
    for (const child of children.get(key) ?? []) {
      if (requestKeys.has(child) || linked.has(child) || duplicates.has(child) || !join(child, outside.get(child))) continue;
      const event = sources.get(child), parent = sources.get(key);
      // A detail record or an artifact outcome under the request's own ID is
      // the request's; any other child, such as a script its stack names, is
      // linked by that recorded parent alone.
      const own = requestKeys.has(key) && event.process_id === parent.process_id && event.request_id === parent.request_id &&
        (networkRequestDetailTypes.has(event.type) || evidenceArtifactOutcomes.has(event.type));
      (own ? requestKeys : linked).add(child);
      walk.push(child);
    }
  }
  const retainedRequest = new Set([...requestKeys].filter(retained));
  const parents = new Set(), missing = new Set();
  let parentCycle = false;
  // Only inspect ancestors of attached native request records. A chain ends at
  // a root, a record not in view or a repeated identity, so it reads every link.
  for (const start of retainedRequest) {
    let key = start; const seen = new Set([key]);
    while (true) {
      const parent = evidenceParentKey(sources.get(key));
      if (!parent) break;
      if (seen.has(parent)) { parentCycle = true; break; }
      if (duplicates.has(parent) || !(records.has(parent) || (outside.has(parent) && join(parent, outside.get(parent))))) { missing.add(parent); break; }
      // A chain already walked from another request record ends as that one did.
      if (parents.has(parent)) break;
      seen.add(parent); parents.add(parent); key = parent;
    }
  }
  const contexts = new Set([...retainedRequest].map(key => records.get(key)).filter(event => event.navigation_id !== '0' && event.frame_id !== '0')
    .map(event => `${event.session_id}:${event.process_id}:${event.navigation_id}:${event.frame_id}`));
  let rows = [...records].map(([key, event]) => {
    const group = duplicates.has(key) ? 'unlinked' : retainedRequest.has(key) ? 'request' : parents.has(key) || linked.has(key) ? 'parent'
      : event.navigation_id !== '0' && event.frame_id !== '0' && contexts.has(`${event.session_id}:${event.process_id}:${event.navigation_id}:${event.frame_id}`) ? 'context' : 'unlinked';
    const artifactKey = `${event.session_id}:${event.artifact_id}`;
    if (!artifactReferences.has(artifactKey)) artifactReferences.set(artifactKey, evidenceArtifactReference(event, artifacts, artifactIndex));
    const payload = evidencePayload(event), artifact = artifactReferences.get(artifactKey);
    return {key, event, group, payload, artifact, duplicate: duplicates.has(key), title: evidenceObservationLabel(event, payload), outcome: evidenceObservationOutcome(event),
      inRange: inRange.has(key), parentKey: evidenceParentKey(sources.get(key)), child: linked.has(key)};
  });
  // Linked records are listed in the order they happened, wherever each was read from.
  const order = (left, right) => left < right ? -1 : left > right ? 1 : 0;
  for (const group of ['request', 'parent']) {
    const timed = rows.filter(row => row.group === group).sort((left, right) =>
      order(BigInt(left.event.monotonic_time_ns), BigInt(right.event.monotonic_time_ns)) || left.event.process_id - right.event.process_id ||
      order(BigInt(left.event.sequence_number), BigInt(right.event.sequence_number)));
    let next = 0;
    rows = rows.map(row => row.group === group ? timed[next++] : row);
  }
  const related = rows.filter(row => row.group !== 'unlinked');
  const recorded = related.filter(row => row.group !== 'context');
  return {request: request ? {id: request.id, origin: request.origin, method: request.method, path: String(request.path ?? '').slice(0, 2048), hostOnly: request.hostOnly} : null,
    requestKey: evidenceRequestKey(request), rows, related, linkedRecords: recorded.length, omitted, queueMarkers, namedMarkers, refusalRecords, sources,
    missingParents: missing.size, duplicates: duplicates.size, parentCycle,
    limited: Boolean(context.eventsLimited || (context.events?.length ?? 0) > evidenceObservationLimit),
    sequence: evidenceSequenceObservations(inView),
    // Same-context records are a correlation, so their artifacts are not this request's.
    linkedArtifacts: new Set(recorded.filter(row => row.artifact.status === 'ready').map(row => JSON.stringify(row.artifact.identity))).size};
}

// A binary record's URL or first decoded fields, in place of its hex, for a row.
function evidenceDecodedSummary(row, event) {
  if (row.payload.encoding !== 'hex') return '';
  const fields = evidenceDecodedFields(event);
  return fields.find(([name]) => name === 'Target')?.[1] ?? fields.slice(0, 4).map(([name, value]) => `${name}: ${value}`).join(' · ');
}
// What the Evidence filter matches: the words a row or its details show, and its identifiers.
const evidenceSearchText = (row, event) => [row.title, row.event.type, row.event.category, row.payload.text, row.artifact.artifact?.url ?? '',
  ...evidenceDecodedFields(event).map(field => field.join(': ')), `event ${row.event.sequence_number}`, `process ${row.event.process_id}`,
  row.event.request_id === '0' ? '' : `request ${row.event.request_id}`, row.event.artifact_id === '0' ? '' : `artifact ${row.event.artifact_id}`].join('\n').toLowerCase();
function evidenceLinkedCounts(model) {
  const counted = (value, noun) => `${value.toLocaleString()} ${noun}${value === 1 ? '' : 's'}`;
  const context = model.related.length - model.linkedRecords;
  // A record elsewhere in the session can name one of these as its parent.
  return `${counted(model.linkedRecords, 'linked record')}${model.limited ? ' in view' : ''} · ${counted(model.linkedArtifacts, 'exact artifact reference')}${context ? ` · ${context.toLocaleString()} more in the same context` : ''}`;
}
