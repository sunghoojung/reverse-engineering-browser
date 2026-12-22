/* Exact reads of stored records (GET /api/events, protocol/http-api.md) for the
 * Evidence screen, the investigation notebook and links from other panes. The
 * newest window holds 5,000 records; these reach the rest of the session by
 * identity. They select, render and store nothing. */
const EVIDENCE_READ_DEADLINE_MS = 10000;
const EVIDENCE_RANGE_LIMIT = 5000;

// A canonical byte offset of a record boundary, or null at an end of the store.
const evidenceCursor = value => value === null || (typeof value === 'string' && /^(0|[1-9][0-9]{0,19})$/.test(value));
function evidenceRangeAnswer(body) {
  return Boolean(body && Array.isArray(body.events) && body.query && evidenceCursor(body.query.next_before) &&
    evidenceCursor(body.query.next_after) && body.query.next_after !== null && evidenceCursor(body.query.store_end) && body.query.store_end !== null &&
    evidenceCursor(body.event_window?.scan_start ?? null) && body.event_window?.scan_start != null);
}
// Byte position within the store, so a range says where in the session it lies.
function evidenceStoreShare(offset, end) {
  if (end <= 0n || offset <= 0n) return '0%';
  if (offset >= end) return '100%';
  const tenths = offset * 1000n / end;
  return tenths === 0n ? '<0.1%' : `${tenths / 10n}${tenths % 10n ? `.${tenths % 10n}` : ''}%`;
}
// The records in view after a move, with the byte range they cover.
const evidenceRangeOf = body => ({events: body.events, start: BigInt(body.event_window.scan_start), end: BigInt(body.query.next_after),
  nextBefore: body.query.next_before, storeEnd: BigInt(body.query.store_end)});

async function evidenceEventPage(parameters, {fetcher, signal}) {
  // WebKit rejects a timed-out fetch with AbortError, so the deadline itself says whether it was reached.
  const deadline = AbortSignal.timeout(EVIDENCE_READ_DEADLINE_MS);
  let response, body;
  try {
    response = await fetcher(`/api/events?${new URLSearchParams(parameters)}`, {cache: 'no-store', signal: signal ? AbortSignal.any([signal, deadline]) : deadline});
    body = await response.json().catch(error => { if (deadline.aborted || signal?.aborted) throw error; return null; });
  } catch (error) {
    if (deadline.aborted && !signal?.aborted) throw new Error(`the backend did not answer a page within ${EVIDENCE_READ_DEADLINE_MS / 1000} seconds`);
    throw error;
  }
  if (!response.ok) throw new Error(body?.error ?? `the backend returned ${response.status}`);
  if (!evidenceRangeAnswer(body)) throw new Error('the backend returned a malformed page');
  return body;
}

// Filtered pages read forward to the end of the store, or until `visit`
// returns true. A page stops at its scan budget with or without a match, so an
// empty page is not an end. Returns how many damaged lines were skipped.
async function evidenceScan(filters, {limit, after = '0', visit, ...options}) {
  let unreadable = 0;
  for (;;) {
    const body = await evidenceEventPage({...filters, after, limit: String(limit)}, options);
    unreadable += body.query.malformed_lines > 0 ? body.query.malformed_lines : 0;
    if (visit(body) || !(body.query.limited || body.query.budget_exhausted)) return unreadable;
    // A cursor that does not move would read the same page forever.
    if (BigInt(body.query.next_after) <= BigInt(after)) throw new Error('the event store cursor did not move');
    after = body.query.next_after;
  }
}

// Every stored record with this exact identity (`whole`) or the first one, each
// with the byte offset that ends it. A gap marker repeats the last record's
// sequence number and never stands for it.
async function readEvidenceRecord(identity, {whole = false, ...options}) {
  const key = evidenceEventKey(identity), found = [];
  if (!key) throw new Error('the record has no exact identity');
  const [session_id, process_id, sequence_number] = key.split(':');
  const unreadable = await evidenceScan({session_id, process_id, sequence_number}, {...options, limit: 1, visit(body) {
    for (const event of body.events) {
      if (event?.type === 'gap') continue;
      if (evidenceEventKey(event) !== key) throw new Error('the backend answered with another record');
      found.push({event, end: BigInt(body.query.next_after)});
    }
    return !whole && found.length > 0;
  }});
  return {found, unreadable};
}

// The first stored record that names an artifact, or null. An artifact ID is unique in its session.
async function readArtifactRecord(artifact_id, options) {
  let first = null;
  await evidenceScan({artifact_id}, {...options, limit: 1, visit(body) {
    first = body.events.find(event => event?.type !== 'gap' && evidenceEventKey(event)) ?? null;
    return first !== null;
  }});
  return first;
}

// One page of records with the record that ends at `end` near its middle.
async function readEvidenceRangeAt(end, options) {
  const later = await evidenceEventPage({after: String(end), limit: String(EVIDENCE_RANGE_LIMIT / 2)}, options);
  return evidenceRangeOf(await evidenceEventPage({before: later.query.next_after, limit: String(EVIDENCE_RANGE_LIMIT)}, options));
}

// The process and request IDs a request's own records carry.
function evidenceRequestMembers(request) {
  const members = new Map();
  for (const event of [...(request?.events ?? []), ...(request?.details ?? [])]) {
    if (!evidenceEventKey(event) || !event.request_id || event.request_id === '0') continue;
    members.set(`${event.session_id}:${event.process_id}:${event.request_id}`,
      {session_id: event.session_id, process_id: String(event.process_id), request_id: event.request_id});
  }
  return [...members.values()];
}

// Traffic keeps a request's network records only. The receiver's outcome of
// each artifact is a record of its own under the same request ID, and it leaves
// the newest window with the request, so it is read once for the selected
// request. While the window holds every record of the request it holds their
// outcomes too, which are always stored later, and nothing is read.
function createEvidenceRequestReader({fetcher, onChange}) {
  const idle = {status: 'idle', events: [], error: '', unreadable: 0};
  let key = null, reading = null, controller = null, answer = idle;
  function needed(request, newest) {
    if (!['live', 'demo'].includes(request?.origin) || !evidenceRequestMembers(request).length) return null;
    const own = [...(request.events ?? []), ...(request.details ?? [])].map(evidenceEventKey).filter(Boolean);
    const held = new Set((newest ?? []).map(evidenceEventKey));
    return own.every(value => held.has(value)) ? null : JSON.stringify([request.id, own.length, own.at(-1)]);
  }
  async function read(request, owner) {
    const events = [];
    let unreadable = 0;
    try {
      for (const member of evidenceRequestMembers(request)) {
        unreadable += await evidenceScan(member, {fetcher, signal: owner.signal, limit: EVIDENCE_RANGE_LIMIT, after: request.firstOffset ?? '0',
          visit: body => {events.push(...body.events); return false;}});
      }
      if (controller !== owner) return;
      answer = {status: 'ready', events, error: '', unreadable};
    } catch (error) {
      if (controller !== owner) return;
      answer = {status: 'failed', events, error: String(error?.message ?? error), unreadable};
    }
    controller = null;
    onChange();
  }
  return {
    want(request, newest) {
      const next = needed(request, newest);
      if (next === key) return answer;
      controller?.abort(); controller = null; key = next;
      if (next === null) {answer = idle; return answer;}
      // A request that grew keeps what it had until its records are read again.
      answer = {...idle, status: 'reading', events: reading === request.id ? answer.events : []};
      reading = request.id; controller = new AbortController();
      void read(request, controller);
      return answer;
    },
    // Leaving the screen stops a read, and a read that failed or stopped starts again on return.
    stop() {
      if (answer.status === 'ready') return;
      controller?.abort(); controller = null; key = null; answer = idle;
    }
  };
}
