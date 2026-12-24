/* Native Traffic rows carry method, host, status, type and lifecycle timing.
 * Content capture sessions add the URL path and query, a bounded request body
 * (protocol/native-network-v2.md) shown by traffic_payload.js, and header blocks
 * shown by traffic_headers.js (v3); every session records the body's length,
 * type and digest. Response bodies have their own tabs (traffic_response.js),
 * and search never reads headers. */
// The last path segment plus the query, as DevTools names a request.
function trafficShortName(target) {
  const at = target.indexOf('?');
  const path = at < 0 ? target : target.slice(0, at), query = at < 0 ? '' : target.slice(at);
  const trimmed = path.endsWith('/') ? path.slice(0, -1) : path;
  return `${trimmed ? path.slice(trimmed.lastIndexOf('/') + 1) : ''}${query}`;
}

// The host is a sublabel only beside a captured path; a root path is named by its host.
function trafficTargetParts(request) {
  const target = String(request?.path ?? '').trim();
  if (request?.hostOnly) return {name: target || 'Unknown host', host: ''};
  const more = request?.urlTruncated ? '…' : '';
  const named = (pathAndQuery, host) => {
    const name = trafficShortName(pathAndQuery);
    return name ? {name: `${name}${more}`, host} : {name: `${host || pathAndQuery}${more}`, host: ''};
  };
  // A native target is shown exactly as captured; reparsing would re-escape it.
  if (typeof request?.target === 'string') return named(request.target, request.host ?? '');
  if (request?.targetKind === 'path') {
    const slash = target.indexOf('/');
    return slash > 0 ? named(target.slice(slash), target.slice(0, slash)) : {name: target, host: ''};
  }
  try {
    const url = new URL(target);
    if (!['http:', 'https:', 'ws:', 'wss:'].includes(url.protocol)) throw new TypeError('Not a network URL');
    return named(`${url.pathname || '/'}${url.search}`, url.host);
  } catch {
    return {name: target || 'Unidentified request', host: ''};
  }
}

// The host a row is grouped and filtered by; the request index applies the same rule.
function trafficRequestDomain(request) {
  if (!request) return 'unknown';
  if (request.origin === 'sample') return 'checkout.acme.test';
  const target = String(request.path ?? '').trim();
  if (!target || target === 'Unidentified network event') return 'unknown';
  try {
    return new URL(target).host || 'unknown';
  } catch {
    return target.replace(/^\/\//, '').split('/')[0] || 'unknown';
  }
}

const TRAFFIC_BODY_KIND_LABELS = Object.freeze({none: 'None', bytes: 'In-memory bytes', file: 'File upload',
  data_pipe: 'Blob or data pipe', chunked_data_pipe: 'Streaming upload', mixed: 'Mixed parts',
  unknown: 'Unrecognized part'});

function trafficByteCount(value) {
  const count = BigInt(value);
  return `${count.toLocaleString('en-US')} ${count === 1n ? 'byte' : 'bytes'}`;
}

// Why a request body or full target recorded by an older browser was not
// kept: that browser's session budget. Current capture has none.
const TRAFFIC_OLDER_BUDGET = 'the request content budget was used, a limit of the browser that recorded this session. Current capture keeps every body and target whole';

// What happened to the bytes, in the record's own terms.
function trafficBodyCapture(body) {
  if (body === null || body === undefined) {
    return 'No body record for this request. The capture may predate request body recording, or the record left the retained window.';
  }
  if (body.malformed) return 'The body record is malformed and was not interpreted.';
  const kind = TRAFFIC_BODY_KIND_LABELS[body.kind] ?? 'Unrecognized part';
  return {
    no_body: 'No request body.',
    empty: 'Empty body (0 bytes).',
    metadata_only: 'Not retained: content capture was off for this session. Length, type and digest are recorded.',
    captured: 'Retained in full.',
    captured_truncated: `Retained prefix: ${trafficByteCount(body.capturedLength)} of ${trafficByteCount(body.bodyLength)}, truncated at a limit of the browser that recorded this session. Current capture keeps every body whole.`,
    not_captured_body_kind: `Not captured: the ${kind.toLowerCase()} parts were described, not read.`,
    not_captured_artifact_unavailable: 'Not captured: the artifact channel was unavailable.',
    not_captured_transfer_refused: 'Not captured: the bounded in-flight memory or artifact transfer queue refused it.',
    not_captured_url: 'Not captured: the URL is not valid. Older captures also used this for a URL that is not HTTP(S) or is longer than 8 KiB.',
    not_captured_session_budget: `Not captured: ${TRAFFIC_OLDER_BUDGET}.`,
    not_captured_credential_form: 'Not captured: password form submission. Bytes and digest are withheld.',
    not_captured_read_incomplete: 'Not captured: a file, blob or stream part was not read whole. It changed or failed, the upload was cancelled, or capture ended first.',
    not_captured_disk_reserve: 'Not captured: storing it would have left less free disk than the artifact receiver\'s reserve. Free disk space to keep later bodies.'
  }[body.state] ?? 'Unknown capture state.';
}

function trafficBodyRows(body, artifact = null) {
  if (!body || body.malformed) return [];
  // The manifest digest covers the retained bytes when the record carries none (over its 4 MiB bound).
  const stored = body.sha256 ? null : artifact?.sha256 ?? null;
  const digest = body.sha256 ?? stored ?? (body.state === 'no_body' ? 'No body'
    : body.state === 'not_captured_credential_form' ? 'Withheld for a password form'
      : body.digestSizeLimit ? `Not computed: the body exceeds the ${body.read ? '16' : '4'} MiB digest bound of the browser that recorded this session`
        : body.state === 'not_captured_disk_reserve' ? 'Not computed: the receiver refused the body to keep its disk reserve free'
          : body.read ? 'Not computed: the read did not finish'
          : 'Not computed: file, blob or stream parts were not read');
  return [
    ['Content type', body.contentType ?? (body.contentTypeOmitted ? 'Sent, but not a bounded media type; not recorded' : 'Not sent'),
      body.contentType ? 'value' : 'prose'],
    ['Body length', body.state === 'no_body' ? 'No body'
      : `${trafficByteCount(body.bodyLength)}${!body.lengthPartial ? '' : body.read ? ' read before the read stopped' : ' in memory; file, blob and stream parts are not counted'}`,
    body.state === 'no_body' ? 'prose' : 'value'],
    ['SHA-256', digest, body.sha256 || stored ? 'value' : 'prose'],
    ...(stored ? [['Digest source', `Artifact manifest, over the ${trafficByteCount(artifact.byte_size)} retained; the request record carries no digest.`, 'prose']] : []),
    ['Body kind', `${TRAFFIC_BODY_KIND_LABELS[body.kind] ?? 'Unrecognized part'} · ${body.elementCount} ${body.elementCount === 1 ? 'part' : 'parts'}`, 'value']
  ];
}

// Reads one retained artifact whole, in one request of any size; the backend
// hashes the whole file for any range. This page checks the size and, where
// it can hash, the SHA-256 again. `onBytes` hears the count read so far and
// `onVerify` that hashing began. Bytes that are not the retained ones fail
// with `integrity`; there is no deadline, and `signal` cancels the read.
async function trafficReadArtifact(artifact, {signal, onBytes = null, onVerify = null} = {}) {
  const mismatch = message => Object.assign(new Error(message), {integrity: true});
  const size = Number(artifact.byte_size);
  const response = await fetch(`/api/artifacts/${encodeURIComponent(artifact.artifact_id)}/content?offset=0&limit=${Math.max(1, size)}`,
    {cache: 'no-store', signal});
  if (!response.ok) {
    if (response.status === 500 && (await Promise.resolve(response.json?.()).catch(() => null))?.code === 'artifact_integrity') throw mismatch('its bytes do not match the retained SHA-256');
    response.body?.cancel().catch(() => {});
    throw new Error(`the artifact store returned ${response.status}`);
  }
  const bytes = await sourceFactsReadBytes(response, size, signal, onBytes);
  if (bytes.length !== size) throw mismatch('its retained byte size changed');
  if (!globalThis.crypto?.subtle) return {bytes, verified: false};
  onVerify?.();
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
  if (digest !== artifact.sha256) throw mismatch('its bytes do not match the retained SHA-256');
  return {bytes, verified: true};
}

// What a read in progress has done: bytes so far, then the digest check.
function trafficReadProgress(view) {
  if (!Number.isSafeInteger(Number(view?.total))) return 'Loading the retained body…';
  return view.verifying ? `Verifying ${trafficByteCount(view.total)} against the retained SHA-256…`
    : `Reading the retained body: ${trafficByteCount(view.received ?? 0)} of ${trafficByteCount(view.total)}…`;
}

// The retained bytes, when there are any. Captured text is only ever assigned
// to textContent, never parsed as markup.
function trafficBodyContent(body, view) {
  if (!body || body.malformed || !['captured', 'captured_truncated'].includes(body.state)) return null;
  if (!view || view.status === 'loading') return {note: trafficReadProgress(view)};
  if (view.status === 'cancelled') return {note: 'Reading the retained body was cancelled.'};
  if (view.status === 'refused') {
    return {note: view.reason === 'sensitive_capture_disabled'
      ? 'The artifact receiver refused it: the session receiver was not started for sensitive capture.'
      : `The artifact receiver did not retain it (${view.reason || 'unknown reason'}).`};
  }
  if (view.status === 'missing') {
    return {note: view.unknown ? 'The body artifact is not in the scanned range of the artifact manifest, so whether it was retained is unknown.'
      : 'The body artifact is not in the artifact manifest: its acknowledgment is pending.'};
  }
  if (view.status === 'unavailable') return {note: 'Retained bodies are read from the local backend, which this view does not have.'};
  if (view.status === 'error') {
    return {note: `The retained body could not be read: ${view.error}.${view.retryable ? ' It is read again on the next refresh.' : ''}`};
  }
  const notes = [];
  if (body.state === 'captured_truncated') notes.push(`Prefix only: ${trafficByteCount(body.capturedLength)} of ${trafficByteCount(body.bodyLength)}.`);
  if (view.lossy) notes.push('Not valid UTF-8; shown with replacement characters.');
  if (!view.verified) notes.push('The retained digest could not be rechecked in this view.');
  return {text: view.text, note: notes.join(' '), url: view.url};
}

// Request artifacts are read by ID (get_artifacts filters), not from the first 50,000
// catalog records. A read that stopped at its scan budget is unknown, not absent.
// Whether an event says the artifact receiver refused this artifact. A capture
// that ends also names each transfer the receiver has not answered yet, and the
// artifact store, not that record, says whether it is there (protocol/README.md).
function trafficArtifactRefused(event, record) {
  return event.type === 'artifact_capture_failed' && event.artifact_id === record.artifactId && event.session_id === record.sessionId &&
    !(typeof decodePayload === 'function' && decodePayload(event) === 'capture_ended_before_acknowledgment');
}
const TRAFFIC_ARTIFACT_LOOKUP_RETRY_MS = 5000;
const TRAFFIC_ARTIFACT_LOOKUP_ENTRIES = 256;
const TRAFFIC_ARTIFACT_LOOKUP_PAGES = 8;
function createTrafficArtifactLookup({fetcher = (input, init) => fetch(input, init), onChange = () => {}, valid = () => true,
  refusalText = () => ''} = {}) {
  const entries = new Map();
  const signal = () => AbortSignal.timeout(10000);
  async function read(record, after) {
    const {sessionId: session_id, artifactId: artifact_id} = record;
    let cursor = '0', complete = false;
    for (let page = 0; page < TRAFFIC_ARTIFACT_LOOKUP_PAGES && !complete; page += 1) {
      const response = await fetcher(`/api/artifacts?${new URLSearchParams({artifact_id, session_id, after: cursor, limit: '1'})}`, {cache: 'no-store', signal: signal()});
      if (!response.ok) throw new Error(`the artifact store returned ${response.status}`);
      const body = await response.json();
      if (!valid(body) || !body.query) throw new Error('the artifact store answer is malformed');
      if (body.artifacts.length) return {status: 'found', artifact: body.artifacts[0]};
      if (body.query.budget_exhausted) cursor = String(body.query.next_after);
      else complete = true;
    }
    // A receiver refusal arrives soon after its creator record, so one page from the request's first record is enough.
    const refusals = await fetcher(`/api/events?${new URLSearchParams({type: 'artifact_capture_failed', artifact_id, session_id, after, limit: '1'})}`, {cache: 'no-store', signal: signal()});
    if (!refusals.ok) throw new Error(`the event store returned ${refusals.status}`);
    const body = await refusals.json();
    if (!Array.isArray(body?.events) || !body.query) throw new Error('the event store answer is malformed');
    if (body.events.length) return {status: 'refused', reason: refusalText(body.events[0])};
    return {status: complete && !body.query.budget_exhausted ? 'absent' : 'unknown'};
  }
  return {
    // The manifest record for a record's artifact ID, read once per retry interval.
    lookup(record, after = '0') {
      const key = `${record.sessionId}:${record.artifactId}`;
      const known = entries.get(key);
      const retry = known && ['absent', 'unknown'].includes(known.status) && Date.now() >= known.retryAt;
      if (known && !retry) return known.status === 'loading' && known.previous ? known.previous : known;
      const entry = {status: 'loading', previous: known};
      entries.delete(key);
      entries.set(key, entry);
      while (entries.size > TRAFFIC_ARTIFACT_LOOKUP_ENTRIES) entries.delete(entries.keys().next().value);
      read(record, after).then(result => Object.assign(entry, result), error => Object.assign(entry, {status: 'unknown', error: String(error?.message ?? error)}))
        .finally(() => {
          entry.retryAt = Date.now() + TRAFFIC_ARTIFACT_LOOKUP_RETRY_MS;
          onChange();
        });
      return known ?? entry;
    },
    clear: () => entries.clear()
  };
}

// The Request URL row: the full target once retained bytes are loaded, else
// the captured prefix and what happened to the rest.
const TRAFFIC_TARGET_RETENTION = Object.freeze({
  not_retained_artifact_unavailable: 'the artifact channel was unavailable',
  not_retained_transfer_refused: 'the bounded in-flight memory or artifact transfer queue refused it',
  not_retained_url: 'the URL is past the 2 MiB URL limit'
});
function trafficRequestUrl(request, view) {
  if (request.hostOnly) return `${request.path} (${request.schemeOnly ? 'path' : 'host only; path and query'} not captured)`;
  if (!request.urlTruncated) return request.path;
  if (view?.status === 'ready' && view.complete) return `${view.url}${view.text}`;
  const prefix = `${request.path}… (truncated; the original path and query are ${countText(request.targetLength, 'byte')}`;
  const retention = request.fullTarget?.retention;
  if (retention === 'retained') {
    return `${prefix}; ${!view || view.status === 'loading' ? 'loading the retained full target'
      : view.status === 'refused' ? `the artifact receiver did not retain the full target (${view.reason || 'unknown reason'})`
        : view.status === 'missing' ? `the full target artifact is ${view.unknown ? 'not in the scanned range of the artifact manifest' : 'not in the artifact manifest'}`
          : view.status === 'error' ? `the full target could not be read: ${view.error}` : 'the full target is not readable here'})`;
  }
  if (retention === 'not_retained_session_budget') {
    return `${prefix}; the full target was not retained: ${TRAFFIC_OLDER_BUDGET})`;
  }
  // A URL with no server, such as data:, keeps its start on purpose.
  if (retention === 'not_retained_url' && request.fullTarget.scheme === null) {
    return `${prefix}; of a URL with no server the capture keeps the first 116 bytes)`;
  }
  return TRAFFIC_TARGET_RETENTION[retention] ? `${prefix}; the full target was not retained: ${TRAFFIC_TARGET_RETENTION[retention]})` : `${prefix})`;
}

const TRAFFIC_TYPE_LABELS = Object.freeze({xhr: 'Fetch/XHR', doc: 'Document', css: 'CSS', js: 'Script',
  font: 'Font', img: 'Image', media: 'Media', socket: 'WebSocket', wasm: 'Wasm', other: 'Other'});
function trafficTypeLabel(type) {
  return Object.hasOwn(TRAFFIC_TYPE_LABELS, type) ? TRAFFIC_TYPE_LABELS[type] : 'Other';
}

// The verb's color class: requests that carry a body or change state stand
// out from the reads around them.
function trafficMethodClass(method) {
  const verb = String(method ?? '').toUpperCase();
  return verb === 'DELETE' ? 'delete' : ['POST', 'PUT', 'PATCH'].includes(verb) ? 'mutating' : 'safe';
}

// Keep table labels compact; filters and tooltips retain the full type names.
const TRAFFIC_TABLE_TYPE_LABELS = Object.freeze({xhr: 'XHR/F', doc: 'Doc', css: 'CSS', js: 'JS',
  font: 'Font', img: 'Img', media: 'Media', socket: 'WS', wasm: 'Wasm'});
function trafficTableTypeLabel(type) {
  return Object.hasOwn(TRAFFIC_TABLE_TYPE_LABELS, type) ? TRAFFIC_TABLE_TYPE_LABELS[type] : 'Other';
}

// A captured row carries its exact duration as "N.NNN ms" text; the label is
// compact like a number's, so a long request fits the column.
function trafficTimeLabel(time) {
  if (typeof time === 'string') time = trafficTimeValue({time}) ?? time;
  if (typeof time !== 'number' || !Number.isFinite(time)) return time === 'pending' ? '—' : String(time ?? '—');
  if (time < 1) return `${time.toFixed(2)} ms`;
  if (time < 100) return `${time.toFixed(1)} ms`;
  if (time < 1000) return `${Math.round(time)} ms`;
  return `${(time / 1000).toFixed(2)} s`;
}

// DevTools-style decimal units; tooltips keep the exact byte count.
function trafficBytesLabel(bytes) {
  if (bytes < 1000) return `${bytes} B`;
  const [value, unit] = bytes < 1e6 ? [bytes / 1e3, 'kB'] : bytes < 1e9 ? [bytes / 1e6, 'MB'] : [bytes / 1e9, 'GB'];
  return `${value < 100 ? value.toFixed(1) : Math.round(value)} ${unit}`;
}

// Transferred is the terminal record's encoded_data_length, resource its
// decoded_body_length. A request stopped after its response began has no
// transferred length, and as its resource what had arrived (requestSizes).
function trafficSizeCell(request) {
  const exact = value => `${value.toLocaleString('en-US')} ${value === 1 ? 'byte' : 'bytes'}`;
  const transfer = Number.isSafeInteger(request?.transferSize) ? request.transferSize : null;
  const resource = Number.isSafeInteger(request?.resourceSize) ? request.resourceSize : null;
  if (request?.socket) {
    const {sent, received} = request.socket, lost = sent.lost + received.lost;
    const line = (name, side) => `${name}: ${countText(side.messages, 'message')}, ${exact(side.bytes)}.`;
    return {transfer: trafficBytesLabel(received.bytes), served: false, resource: '',
      title: [line('Received', received), line('Sent', sent), lost ? `${countText(lost, 'message')} not stored whole.` : ''].filter(Boolean).join('\n')};
  }
  const stopped = transfer === null && Boolean(request?.failed || request?.interrupted);
  const served = request?.memoryCache ? '(memory cache)' : request?.fromServiceWorker ? '(service worker)'
    : request?.fromCache ? '(disk cache)' : null;
  const notes = {'(memory cache)': request?.staticData
    ? 'Decoded in the renderer from a data: URL or an MHTML archive, so no request was made.'
    : 'Served from the memory cache: Blink reused a resource it held, so no request was made.',
  '(service worker)': 'Served by a service worker.', '(disk cache)': 'Served from the HTTP cache.'};
  const lines = [served ? notes[served] : '',
    stopped ? 'Transferred: not recorded, because the request ended early.'
      : transfer === null ? 'Transferred: no completion record.' : `Transferred: ${exact(transfer)}.`,
    resource === null ? 'Resource: not recorded.'
      : stopped ? `Resource: ${exact(resource)} arrived before it did.` : `Resource: ${exact(resource)}.`].filter(Boolean);
  return {transfer: served ?? (transfer === null ? '—' : trafficBytesLabel(transfer)), served: Boolean(served),
    resource: resource === null ? '' : trafficBytesLabel(resource), title: lines.join('\n')};
}

const TRAFFIC_INITIATOR_LABELS = Object.freeze({preflight: 'Preflight', script: 'Script', script_not_held: 'Script, stack gone', parser: 'Parser', style: 'CSS', module_import: 'Module import',
  not_known: 'Not known', renderer: 'Renderer', worker: 'Service worker', browser: 'Browser', worker_script: 'Worker script', worker_loader: 'Worker loader', worker_unwalked: 'Worker, not walked'});
const TRAFFIC_INITIATOR_TITLES = Object.freeze({
  preflight: 'A CORS preflight: the browser asked the server whether the page may send a cross-origin request. The Initiator tab names that request.',
  script: 'JavaScript or WebAssembly asked for this request. The Initiator tab shows its call stack.',
  script_not_held: 'A script asked for this request earlier. When the request started, newer calls had taken the place of its call stack.',
  parser: 'The HTML or XML parser asked for this request while it read the document.',
  style: 'A style sheet or a style attribute asked for this request.',
  module_import: 'An import statement of a module script asked for this request.',
  not_known: 'No script was running when this request started, and the recording does not say what asked for it.',
  renderer: 'A renderer started this request. Parser and script starts are not told apart without an initiator stack.',
  worker: 'A service worker started this request.',
  worker_script: 'JavaScript or WebAssembly was running in a dedicated, shared or service worker when it started this request. The Initiator tab shows its call stack.',
  worker_loader: 'A dedicated, shared or service worker started this request with no script on its stack: its script or module loader, or a deferred start.',
  worker_unwalked: 'A dedicated, shared or service worker started this request, but no stack was walked: the browser that recorded this capture gave stack tables to at most 32 workers per renderer. Current builds walk every worker.',
  browser: 'The browser process started this request, such as a navigation; no renderer record names it.'});
function trafficInitiatorLabel(request) {
  return Object.hasOwn(TRAFFIC_INITIATOR_LABELS, request?.initiator ?? '') ? TRAFFIC_INITIATOR_LABELS[request.initiator] : null;
}
// A script start's resolved innermost frame (protocol/request-index-v2.md), named file:line as DevTools does.
function trafficInitiatorFrame(request) {
  const frame = request?.initiatorFrame;
  if (frame?.status !== 'resolved') return null;
  const file = typeof requestStackFile === 'function' ? requestStackFile(frame.url) : String(frame.url ?? '');
  const line = frame.line ? `:${frame.line}` : '';
  return {label: `${file}${line}`, title: `${frame.url}${line}${frame.column ? `:${frame.column}` : ''}` +
    `${frame.function_name ? ` in ${frame.function_name}` : ''}. The Initiator tab shows the call stack.`};
}

// What the usual net errors mean. Any other reads as its own name in words.
const TRAFFIC_NET_ERROR_WORDS = Object.freeze({'-2': 'the network stack gave no specific reason', '-3': 'the request was cancelled',
  '-6': 'the file was not found', '-7': 'the operation timed out', '-10': 'access was denied',
  '-20': 'the browser or an extension blocked it', '-21': 'the network changed', '-22': 'an administrator policy blocked it',
  '-27': 'a response header, such as Cross-Origin-Resource-Policy or X-Frame-Options, blocked it',
  '-30': 'Content Security Policy blocked it', '-32': 'Opaque Response Blocking blocked it',
  '-100': 'the server closed the connection', '-101': 'the connection was reset', '-102': 'the server refused the connection',
  '-103': 'the connection was aborted', '-104': 'the connection attempt failed', '-105': 'the host name could not be resolved',
  '-106': 'there was no internet connection', '-107': 'a TLS protocol error occurred', '-109': 'the address was unreachable',
  '-118': 'the connection attempt timed out', '-122': 'the connection negotiated no protocol this request can use, such as HTTP/2',
  '-137': 'resolving the host name failed', '-200': 'the certificate names another host',
  '-201': 'the certificate has expired or is not yet valid', '-202': 'the certificate authority is not trusted',
  '-206': 'the certificate was revoked', '-300': 'the URL is not valid', '-301': 'the URL scheme is not allowed',
  '-302': 'the URL scheme is not known', '-310': 'there were too many redirects', '-311': 'the redirect was not safe',
  '-312': 'the browser blocks this port', '-320': 'the response was not valid', '-324': 'the server sent no data',
  '-330': 'the response body could not be decoded', '-337': 'an HTTP/2 protocol error occurred',
  '-354': 'the body ended before its declared Content-Length', '-355': 'the connection closed before the chunked body was complete',
  '-356': 'a QUIC protocol error occurred', '-400': 'only a cached answer was allowed and none was stored',
  '-501': 'the response was not secure'});
function trafficNetError(code) {
  const key = String(code), name = chromiumNames.net_errors[key];
  if (!name) return `net error ${key}`;
  const words = Object.hasOwn(TRAFFIC_NET_ERROR_WORDS, key) ? TRAFFIC_NET_ERROR_WORDS[key] : name.toLowerCase().replaceAll('_', ' ');
  return `${words} · net::ERR_${name} (${key})`;
}
// Why Blink refused a request before it was sent (protocol/native-network-v3.md).
const TRAFFIC_BLOCKED_REASONS = Object.freeze({csp: 'the page\'s Content Security Policy does not allow it',
  mixed_content: 'a secure page may not load it over an insecure connection',
  same_origin_mode: 'it asked another origin with the mode same-origin',
  no_cors_redirect_mode: 'the mode no-cors allows only the redirect mode follow',
  unsupported_scheme: 'fetch does not load URLs of this scheme',
  integrity_policy: 'the page requires integrity metadata that it does not have',
  subresource_filter: 'Chromium\'s ad filter matched it', inspector: 'DevTools was told to block it',
  url_credentials: 'its address holds a user name or a password',
  svg_image: 'an SVG image may load only data: addresses',
  svg_use_data_url: 'an SVG use element may not load a data: address',
  too_many_sockets: 'the page or its site had too many WebSockets open',
  other: 'a check of the browser did not allow it'});
function trafficFailureText(request) {
  if (request.shields === 'blocked') return 'Blocked by Shields';
  if (request.blockedReason) {
    return `Blocked before it was sent: ${TRAFFIC_BLOCKED_REASONS[request.blockedReason] ?? TRAFFIC_BLOCKED_REASONS.other}`;
  }
  return request.errorCode ? `Failed: ${trafficNetError(request.errorCode)}` : 'Failed · no error code was recorded';
}

// What became of the redirect a request's chain stopped at. The network service
// names no target for one it refused itself.
function trafficRedirectText(request) {
  const {path, urlTruncated} = request.unfollowedRedirect;
  const redirect = path ? `redirect to ${path}${urlTruncated ? '…' : ''}` : 'redirect';
  if (request.shields === 'blocked') return `Shields blocked its ${redirect}`;
  return request.failed ? `its ${redirect} was refused: ${trafficNetError(request.errorCode)}` : `its ${redirect} was not followed`;
}

// What to call a connection whose own record says that it ended, when the
// record that ends its row was lost and the row reads pending; else null.
function trafficSocketEnd(request) {
  return request.status === 'pending' ? {closed: 'Closed', failed: 'Failed'}[request.socket?.state] ?? null : null;
}

// Pending, Failed and a renderer-only row read differently; 3xx, 4xx and 5xx have their own colors.
function trafficStatusCell(request) {
  const code = Number(request.status);
  if (request.socket && request.shields !== 'blocked') {
    const title = trafficSocketState(request.socket, request.shields);
    if (request.socket.state === 'refused') return {text: 'Blocked', className: 'status-error', title};
    if (!request.failed && request.socket.state !== 'failed') {
      return {text: trafficSocketEnd(request) ?? String(request.status === 'pending' ? 'Pending' : request.status), className: 'status-neutral', title};
    }
    return {text: 'Failed', className: 'status-error', title};
  }
  if (request.unfollowedRedirect) {
    return {text: String(request.status), className: request.failed ? 'status-error' : 'status-redirect',
      title: `HTTP ${request.status}; ${trafficRedirectText(request)}.`};
  }
  if (request.shields === 'blocked') {
    return {text: 'Blocked', className: 'status-error', title: 'Blocked by Shields. The request never reached the server.'};
  }
  if (request.shields === 'replaced') {
    return {text: 'Replaced', className: 'status-redirect',
      title: `Shields answered this request with a stand-in${Number.isInteger(code) ? ` (HTTP ${code})` : ''}. The server did not send it.`};
  }
  if (request.blockedReason) {
    return {text: 'Blocked', className: 'status-error', title: `${trafficFailureText(request)}. It never reached the network.`};
  }
  if (request.failed) {
    return {text: 'Failed', className: 'status-error', title: trafficFailureText(request)};
  }
  if (request.interrupted) {
    return {text: String(request.status), className: 'status-neutral', title: 'Native proxy observation ended; final network outcome is unavailable.'};
  }
  if (request.endLost) {
    return {text: 'End lost', className: 'status-neutral status-unobserved',
      title: 'A service worker ended this request without a response, but the renderer had already reused the slot that held its start, so its outcome was not recorded.'};
  }
  if (request.status === 'finished') {
    return {text: 'Finished', className: 'status-neutral', title: request.staticData
      ? 'No HTTP status: archive resource. Blink decoded this MHTML archive resource itself and the load finished; an archive resource carries no HTTP status.'
      : 'No HTTP status: Blink reused a resource whose response carried none, and the load finished.'};
  }
  if (request.status === 'pending' && request.loaderObserved === false) {
    return {text: 'No loader', className: 'status-neutral status-unobserved',
      title: 'Browser loader not observed: only the renderer recorded this request, so its status, size and completion are unknown.'};
  }
  if (request.status === 'pending') {
    return {text: 'Pending', className: 'status-neutral', title: Number.isInteger(request.provisionalStatus)
      ? `Still pending. Response extra info reported HTTP ${request.provisionalStatus}; that is not a finished response.`
      : 'No terminal lifecycle event has been captured.'};
  }
  const className = !Number.isInteger(code) || code < 100 ? 'status-neutral' : code >= 500 ? 'status-error status-server'
    : code >= 400 ? 'status-error status-client' : code >= 300 ? 'status-redirect' : code >= 200 ? 'status-ok' : 'status-neutral';
  // Headers arrived; the code stands while the body is still in flight, and Time reads a dash.
  return {text: String(request.status), className,
    title: `HTTP status ${request.status}${request.time === 'pending' ? '. No terminal record yet.' : ''}`};
}

// Bar geometry in percent of the scale, from recorded timestamps only. A
// pending request runs to the end of the scale.
function trafficWaterfall(request, scale) {
  const first = request?.firstTimestamp, last = request?.lastTimestamp;
  if (!scale || typeof first !== 'bigint' || typeof last !== 'bigint' || scale.end <= scale.start) return null;
  const pending = request.time === 'pending';
  const end = pending && scale.end > last ? scale.end : last;
  const span = Number(scale.end - scale.start);
  const at = value => Math.max(0, Math.min(100, Number(value - scale.start) * 100 / span));
  const response = request.responseTimestamp;
  const split = typeof response === 'bigint' && response >= first && response <= end ? response : null;
  const left = at(first), right = at(end);
  return {left, width: right - left, wait: (split === null ? right : at(split)) - left, pending,
    outside: last < scale.start || first > scale.end, split};
}

function trafficWaterfallTitle(request, scale) {
  const geometry = trafficWaterfall(request, scale);
  if (!geometry) return 'No timestamps to place on the waterfall.';
  const ms = nanoseconds => trafficTimeLabel(Number(nanoseconds) / 1e6);
  const first = request.firstTimestamp, origin = scale.origin ?? scale.start;
  const parts = [`Started ${first >= origin ? ms(first - origin) : `-${ms(origin - first)}`} after the first request`];
  if (geometry.split !== null) parts.push(`to response start ${ms(geometry.split - first)}`, `response ${ms(request.lastTimestamp - geometry.split)}`);
  parts.push(geometry.pending ? 'still pending' : `total ${ms(request.lastTimestamp - first)}`);
  return `${parts.join(' · ')}${geometry.outside ? ' · outside the selected time range' : ''}`;
}

function trafficNode(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

// Previous and next hex windows of a body (codeViewHexWindow); `go(start)`
// shows the window that starts at that byte.
function trafficHexPager(range, go) {
  const bar = trafficNode('div', 'traffic-hex-pager');
  bar.setAttribute('role', 'group');
  bar.setAttribute('aria-label', 'Hex range');
  for (const [control, label, step, disabled] of [
    ['hex-previous', 'Previous 256 KiB', -1, range.start === 0],
    ['hex-next', 'Next 256 KiB', 1, range.end >= range.total]]) {
    const button = trafficNode('button', 'secondary-button', label);
    button.type = 'button';
    button.dataset.control = control;
    // Not `disabled`, so keyboard focus stays when a step reaches either end.
    button.setAttribute('aria-disabled', String(disabled));
    button.addEventListener('click', () => {
      if (!disabled) go(Math.max(0, range.start + step * CODE_VIEW_HEX_BYTES));
    });
    bar.append(button);
  }
  return bar;
}

// Copies captured text and reports the outcome in a status region.
async function trafficCopyText(text, status, copied = 'Copied.') {
  try {
    await navigator.clipboard.writeText(text);
    status.textContent = copied;
  } catch {
    status.textContent = 'Copy failed.';
  }
}

function trafficOriginLabel(request) {
  return request?.origin === 'demo' ? 'Demo evidence'
    : request?.origin === 'live' ? 'Native capture' : 'Local evidence';
}

// Make capture coverage explicit instead of rendering panes that stay empty.
// `unchecked`: no request index answer has held this row yet. The newest
// window keeps no gap records, so its Pending cannot yet rule out End lost.
function renderTrafficDetails(container, request, notice = '', targetView = null, unchecked = false) {
  const key = JSON.stringify([request?.origin, request?.id, notice]);
  if (container.dataset.selection !== key) {
    container.dataset.selection = key;
    container.replaceChildren();
    if (!request) {
      container.append(trafficNode('div', 'exchange-no-selection', notice || 'Select a request to inspect captured details.'));
      return;
    }
    const general = trafficNode('section', 'traffic-general');
    general.append(trafficNode('h2', '', 'General'));
    for (const label of ['Request URL', 'Document URL', 'Request method', 'Status', 'Source', 'Request ID', 'Browser tab', 'Capture coverage']) {
      const row = trafficNode('div', 'traffic-general-row');
      row.append(trafficNode('span', '', label), trafficNode('span', 'traffic-general-value'));
      general.append(row);
    }
    container.append(general);
  }
  if (!request) return;
  const fullTarget = request.urlTruncated && targetView?.status === 'ready' && targetView.complete;
  const values = [trafficRequestUrl(request, targetView),
    request.documentUrl ?? 'Not captured', request.method, request.unfollowedRedirect ? `${request.status}; ${trafficRedirectText(request)}`
      : request.shields === 'replaced' ? 'Answered by Shields with a stand-in'
      : request.failed ? trafficFailureText(request) : request.endLost ? 'End lost'
      : request.status === 'finished' ? `Finished · no HTTP status${request.staticData ? ' (archive resource)' : ''}`
      : trafficSocketEnd(request) ? trafficSocketEnd(request)
      : request.status === 'pending'
      ? `${Number.isInteger(request.provisionalStatus) ? `Pending · provisional HTTP ${request.provisionalStatus}` : 'Pending'}${
        unchecked ? ' · not yet checked against the request index' : ''}`
      : request.status, trafficOriginLabel(request), request.id,
    trafficTabText(request),
    `${request.endLost ? 'A service worker ended this request without a response, but the renderer had already reused the slot that held its start, so its outcome was not recorded. ' : ''}${request.raceNetwork ? 'This request took a service worker race route, so the worker and the network both handled it: the status is what the page received, which the worker or the network may have answered (the records do not say which), and the browser records are the network attempt, whose status and timing may differ. ' : ''}${request.memoryCache ? `${request.staticData
      ? 'Blink decoded this data: URL or MHTML archive resource in the renderer and made no request, so no headers, request body or response body exist for it.'
      : 'Blink answered this load from a resource it already held (the memory cache) and made no request, so no headers, request body or response body exist for it.'}${
        request.hostOnly ? ' Its URL path and query are recorded only in content capture sessions.' : ''}`
      : request.socket && request.targetKind === 'unknown'
      ? 'The records of how this connection started were lost, so its address is not known. The Messages tab shows what was sent and received.'
      : request.socket ? request.hostOnly
      ? 'Native capture recorded method, host, status and timing, and the size and time of each message (Messages tab). URL path, query, headers and what the messages said are recorded only in content capture sessions.'
      : 'Native capture recorded method, URL, status and timing. The Headers tab shows the handshake, the Messages tab what was sent and received.'
      : `${request.hostOnly
      ? 'Native capture recorded method, host, status and lifecycle timing. URL path, query, headers and body bytes are recorded only in content capture sessions.'
      : 'Native capture recorded method, URL path and query, status and lifecycle timing; the Headers tab shows retained headers.'} The request body is on the Payload tab. Response bodies are on the Response tab.`}${trafficHeadersLostText(request) ? ` ${trafficHeadersLostText(request)}` : ''}${request.targetMalformed ? ' The URL target record is malformed and was not interpreted.' : ''}${request.urlTruncated && !fullTarget ? ' Request URL truncated.' : ''}${request.documentUrlTruncated ? ' Document URL truncated.' : ''}${request.methodTruncated ? ' Method truncated.' : ''}`];
  // Captured values stay mono; coverage notes read as prose; Source is provenance.
  const kinds = ['value', request.documentUrl ? 'value' : 'prose', 'value', /^\d+$/.test(String(values[3])) ? 'value' : 'prose',
    'provenance', 'value', trafficTabs(request).length ? 'value' : 'prose', 'prose'];
  container.querySelector('.traffic-general').querySelectorAll('.traffic-general-value').forEach((node, index) => {
    if (node.textContent !== String(values[index])) node.textContent = String(values[index]);
    node.dataset.kind = kinds[index];
    if (kinds[index] === 'provenance') node.dataset.origin = request.origin ?? 'local';
  });
  renderTrafficWatch(container, request.watch ?? null);
}

// A request a watch rule matched: the rule, and its request_watch_match record
// in the Sources debugger sidebar's Observations. A poll can add the mark to a
// selection already shown, so this section follows each render.
function renderTrafficWatch(container, watch) {
  let section = container.querySelector('.traffic-watch');
  if (!watch) { section?.remove(); return; }
  const key = JSON.stringify(watch);
  if (section?.dataset.watch === key) return;
  section?.remove();
  section = trafficNode('section', 'traffic-general traffic-watch');
  section.dataset.watch = key;
  section.setAttribute('aria-label', 'Debugger watch');
  section.append(trafficNode('h2', '', 'Debugger watch'));
  const row = (label, value) => {
    const node = trafficNode('div', 'traffic-general-row');
    node.append(trafficNode('span', '', label), value);
    section.append(node);
  };
  const rule = trafficNode('span', 'traffic-general-value', `${trafficWatchText(watch)}. The record names the rule's place in the set armed then; the debugger's Watch rules show the set armed now.`);
  rule.dataset.kind = 'prose';
  row('Rule', rule);
  const where = trafficNode('span', 'traffic-general-value traffic-watch-record', `request_watch_match #${watch.sequenceNumber} · renderer ${watch.processId} · frame ${watch.frameId}`);
  row('Observation', where);
  const status = trafficNode('p', 'traffic-watch-status');
  status.setAttribute('role', 'status');
  const open = trafficNode('button', 'secondary-button traffic-watch-open', 'Show in debugger');
  open.type = 'button';
  open.title = 'Opens Sources with the debugger sidebar on this observation and its stack.';
  open.addEventListener('click', () => {
    const record = {type: 'request_watch_match', session_id: watch.sessionId, process_id: watch.processId,
      sequence_number: watch.sequenceNumber, frame_id: watch.frameId};
    if (typeof showScreen === 'function') showScreen('sources');
    status.textContent = globalThis.RebDebuggerSidebar?.showObservation?.(record) ? '' : 'The Sources debugger is not available in this window.';
  });
  const actions = trafficNode('div', 'traffic-watch-actions');
  actions.append(open, status);
  section.append(actions);
  container.querySelector('.traffic-general')?.after(section);
}

function trafficTabs(request) {
  return globalThis.RebRequestTabs?.rowTabs(request) ?? (request.tabId && request.tabId !== '0' ? [request.tabId] : []);
}

function trafficTabText(request) {
  const tabs = trafficTabs(request);
  if (!tabs.length) return request.origin === 'live' ? 'No tab linked. This is a capture error.' : 'Not applicable';
  const names = tabs.map(tab => tab.startsWith('extension:') ? `Extension ${tab.slice(10)}` : tab);
  return `${names.join(', ')}${request.tabLinkLabel ? ` (${request.tabLinkLabel})` : ''}`;
}

// Saved-capture record export for the offline generators. Native Traffic rows
// carry no captureRecord. Redaction transforms a copy, never capture state.
function trafficCaptureDocument(request, mode = 'raw') {
  if (!request?.captureRecord) throw new TypeError('A saved capture record is required.');
  if (!['raw', 'redacted_copy'].includes(mode)) throw new TypeError('Unknown capture export mode.');
  const record = JSON.parse(JSON.stringify(request.captureRecord));
  if (mode === 'redacted_copy') {
    const redactUrl = value => {
      if (!value) return value;
      try {
        const url = new URL(value);
        if (!['http:', 'https:', 'ws:', 'wss:'].includes(url.protocol)) return '<redacted>';
        url.username = ''; url.password = ''; url.search = ''; url.hash = '';
        return url.href;
      } catch { return '<redacted>'; }
    };
    record.url = redactUrl(record.url);
    record.document_url = redactUrl(record.document_url);
    record.target_title = '<redacted>';
    if (record.error_text) record.error_text = '<redacted>';
    for (const site of record.initiator?.sites ?? []) {
      site.source = redactUrl(site.source);
    }
    for (const side of [record.request, record.response]) {
      side.headers = side.headers.map(([name]) => [name, '<redacted>']);
      if (side.body.state === 'available') side.body.state = 'redacted';
      side.body.text = ''; side.body.base64 = '';
      side.body.reason = 'Body content omitted from this explicitly redacted copy.';
    }
  }
  return {
    format: 'reb-traffic-capture-v1', mode,
    representation: 'Retained CDP strings/base64, not original HTTP wire bytes.',
    warning: mode === 'raw'
      ? 'Raw local capture may contain credentials and personal data. Review before sharing.'
      : 'Best-effort redacted copy. Paths, header names and other metadata may contain secrets. Review before sharing.',
    coverage: {
      scope: 'One selected record from the ephemeral CDP Traffic window; not a durable session archive.',
      headers: 'Primary CDP event headers only; extra-info headers, original casing/order and duplicate wire lines are not guaranteed.',
      storage: 'Reconnect, target change, process exit or retention eviction can discard the live record.',
      dropped: request.captureDropped ?? 0,
      limits: JSON.parse(JSON.stringify(request.captureLimits ?? {}))
    },
    record
  };
}

// A list with no inspector below it needs this much for its filters, notices,
// timing strip, footer and two rows. The Console can leave it less, down to
// 244 px, and it then takes the compact list too.
const TRAFFIC_SHORT_LIST_HEIGHT = 300;
// Beside an open request the list is narrower: its filters and its footer wrap
// to more lines, so it needs more height for the same rows.
const TRAFFIC_SHORT_BESIDE_HEIGHT = 400;
// A split shorter than this, with the inspector stacked below the list, leaves
// the list's filters, notices and footer most of its half. traffic_ledger.css
// keys the compact list, and a larger share for it, to data-short-split, whatever
// stacked the split: a narrow window or the Agent or Cross-references dock.
// The height is the split's, never the list's, so compacting the list cannot
// change the answer.
const TRAFFIC_SHORT_SPLIT_HEIGHT = 800;
// In a short split the tab and domain filters share the filter's line only
// where they fit whole beside it (data-scope-inline): the filter at its
// 130 px floor, the strip at its need (data-need, the selected tab beside the
// "+N tabs" menu, from fitTabChips in traffic_list.js), the Domain filter at
// its own width, and the 8 px margins and gaps around the three. A docked
// workspace can leave the list 540 px, too narrow for that line.
const TRAFFIC_SCOPE_INLINE_SPACE = 130 + 4 * 8;
function watchTrafficSplit(grid) {
  const list = grid?.querySelector('.request-pane'), detail = grid?.querySelector('.detail-pane');
  const tabs = list?.querySelector('.request-tab-row'), domain = list?.querySelector('.request-domain-filter');
  if (!list || !detail || !tabs || !domain || typeof ResizeObserver !== 'function') return;
  const update = () => {
    // A hidden screen has no layout to judge; it keeps the last answer.
    const height = grid.getBoundingClientRect().height;
    if (!height) return;
    const open = !detail.hidden;
    const stacked = open && detail.getBoundingClientRect().top >= list.getBoundingClientRect().bottom - 1;
    const short = height < (stacked ? TRAFFIC_SHORT_SPLIT_HEIGHT : open ? TRAFFIC_SHORT_BESIDE_HEIGHT : TRAFFIC_SHORT_LIST_HEIGHT);
    // Widths only, none of which the fold changes, so folding cannot change
    // the answer. A strip not yet fitted has no need and stays on its line.
    const need = tabs.dataset.need ? Number(tabs.dataset.need) : NaN;
    const inline = short && need >= 0 &&
      list.clientWidth >= TRAFFIC_SCOPE_INLINE_SPACE + need + domain.getBoundingClientRect().width;
    if (inline) grid.style.setProperty('--traffic-tab-need', `${need}px`);
    if (grid.dataset.shortSplit !== String(short)) grid.dataset.shortSplit = String(short);
    if (grid.dataset.detailStacked !== String(stacked)) grid.dataset.detailStacked = String(stacked);
    if (grid.dataset.scopeInline !== String(inline)) grid.dataset.scopeInline = String(inline);
  };
  const observer = new ResizeObserver(update);
  for (const node of [grid, list, detail, domain]) observer.observe(node);
  new MutationObserver(update).observe(tabs, {attributes: true, attributeFilter: ['data-need']});
  update();
}

// Reuse the explicit export-copy policy from the offline client-project command.
if (typeof module === 'object' && module?.exports && typeof require === 'function') module.exports = {trafficCaptureDocument};
