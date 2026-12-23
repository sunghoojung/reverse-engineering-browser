/* Header coverage of the loaded Traffic rows: why a hop has no final header
 * block or cookie list, records a full queue may have dropped, and the
 * footer's count of missing header sets and its breakdown. Counts only; it reads no block. */

// Why a content session's hop has a provisional request block and no
// `network` one ("Missing final blocks" in protocol/native-network-v3.md),
// decided from the row's browser records exactly as get_request_headers does.
const TRAFFIC_MISSING_REASONS = Object.freeze({
  in_progress: 'The request has not ended, so the network stack may still report what it sent.',
  download: 'Downloads load through the browser\'s own factory, which has no DevTools observer at the pinned Chromium.',
  service_worker: 'A service worker answered it, so no request reached the network.',
  from_cache: 'The HTTP cache answered it without sending a request, so there are no sent headers or cookies.',
  failed: 'It failed before the network stack reported the headers it sent.',
  redirect_not_sent: 'Nothing was sent for this redirect hop: it was an internal redirect, such as an HSTS upgrade, or one the HTTP cache answered, while a later hop reported what it sent.',
  record_dropped: 'A full queue dropped records while this request ran, so the headers it sent may have been reported and lost.',
  not_reported: 'The network stack reported no sent headers for this hop: its factory had no DevTools observer, or the block arrived after the capture stopped tracking the request.'
});
// A hop with sent cookies and no response list: the response headers bring it.
const TRAFFIC_MISSING_RECEIVED_REASONS = Object.freeze({
  in_progress: TRAFFIC_MISSING_REASONS.in_progress,
  failed: 'It failed before a response arrived.',
  record_dropped: 'A full queue dropped records while this request ran, so its response cookie list may have been reported and lost.',
  no_raw_response: 'The network stack reported what was sent for this hop but no response headers: no response arrived, or it arrived after the capture stopped tracking the request.'
});
const TRAFFIC_MISSING_LABELS = Object.freeze({download: 'became a download', service_worker: 'answered by a service worker',
  from_cache: 'answered by the HTTP cache', failed: 'failed first', not_reported: 'not reported by the browser',
  record_dropped: 'a record may have been dropped'});

// The records a gap says a full queue dropped, as the backend weighs them
// (event_window.rs): a named reason (an identifier category of at most 32
// bytes and reason of at most 128, payload not truncated) is no loss; any
// other gap counts its decimal payload, or 1. Any category: a renderer's drop
// gap takes the category of the last record drained before it.
function trafficDroppedRecords(event) {
  if (event?.type !== 'gap') return 0;
  const hex = typeof event.payload === 'string' && /^(?:[0-9a-f]{2})*$/i.test(event.payload) ? event.payload : null;
  const text = hex === null ? null : (hex.match(/../g) ?? []).map(byte => String.fromCharCode(Number.parseInt(byte, 16))).join('');
  const identifier = (value, maximum) => typeof value === 'string' && value.length >= 1 && value.length <= maximum &&
    /^[a-z][a-z0-9_]*$/.test(value);
  if (event.payload_truncated !== true && identifier(event.category, 32) && identifier(text, 128)) return 0;
  return text !== null && /^(?:0|[1-9][0-9]*)$/.test(text) && Number(text) > 0 ? Number(text) : 1;
}

// How long after a request's last record a drop of one of its records can
// still be reported: the browser writer reports drops on its next wake.
const TRAFFIC_DROP_REPORT_SLACK_NS = 1000000000n;

// Whether a record of `request` may have been lost: a drop gap of its session
// while it ran or reported just after, or any later one while it is open.
function trafficDroppedDuring(request, events, ended) {
  const session = request?.events?.[0]?.session_id;
  const first = request?.firstTimestamp, last = request?.lastTimestamp;
  if (typeof first !== 'bigint' || typeof last !== 'bigint') return false;
  return (Array.isArray(events) ? events : []).some(event => {
    if ((session && event?.session_id !== session) || !trafficDroppedRecords(event)) return false;
    let time;
    try { time = BigInt(event.monotonic_time_ns); } catch { return false; }
    return time >= first && (!ended || time <= last + TRAFFIC_DROP_REPORT_SLACK_NS);
  });
}

// A reason inferred from an absence is unsure once records may have dropped.
function trafficQualifiedReason(reason, dropped) {
  return dropped && ['redirect_not_sent', 'not_reported', 'no_raw_response'].includes(reason) ? 'record_dropped' : reason;
}

function trafficRequestLifecycle(request) {
  const life = {ended: false, failed: false, responded: false, fromCache: false, fromServiceWorker: false, download: false};
  for (const event of request?.events ?? []) {
    // Renderer records of the row are not the browser loader's.
    if (event?.category !== 'network' || ((event.browser_context_id_high ?? '0') === '0' &&
        (event.browser_context_id_low ?? '0') === '0')) continue;
    if (event.type === 'request_started') life.download ||= event.loader_kind === 2;
    else if (event.type === 'response_started') {
      life.responded = true;
      life.fromCache ||= (event.flags & 2) !== 0;
      life.fromServiceWorker ||= (event.flags & 4) !== 0;
    } else if (['request_completed', 'response_completed'].includes(event.type)) life.ended = true;
    else if (event.type === 'request_failed') Object.assign(life, {ended: true, failed: true});
  }
  return life;
}

// `laterReported`: a later hop of the request has a network block, so its
// factory observes it and an earlier hop without one sent nothing.
function trafficMissingReason(life, last, laterReported = false) {
  if (last && !life.ended) return 'in_progress';
  if (life.download) return 'download';
  if (!last && laterReported) return 'redirect_not_sent';
  if (last && life.fromServiceWorker) return 'service_worker';
  if (last && life.fromCache) return 'from_cache';
  if (last && life.failed && !life.responded) return 'failed';
  return 'not_reported';
}

// A sent cookie list without a received one: Chromium reports both with the
// raw notifications, the received list with the response headers.
function trafficMissingReceivedReason(life, last) {
  if (last && !life.ended) return 'in_progress';
  if (last && life.failed && !life.responded) return 'failed';
  return 'no_raw_response';
}

// Each hop of a row with a provisional block and whether the network
// reported it; the last such hop is the one its response belongs to.
function trafficFinalBlocks(request, events = typeof state === 'object' ? state.events : []) {
  const hops = new Map();
  for (const block of request?.headerBlocks ?? []) {
    if (block.malformed || block.kind !== 'request') continue;
    const hop = hops.get(block.hop) ?? {provisional: false, network: false};
    if (block.source === 'browser') hop.provisional = true;
    if (block.source === 'network') hop.network = true;
    hops.set(block.hop, hop);
  }
  const provisional = [...hops].filter(([, hop]) => hop.provisional).map(([hop]) => hop);
  const last = provisional.length ? Math.max(...provisional) : null;
  const laterReported = hop => [...hops].some(([other, blocks]) => other > hop && blocks.network);
  const life = trafficRequestLifecycle(request);
  return {hops, last, laterReported, life, dropped: trafficDroppedDuring(request, events, life.ended)};
}

// What the loaded rows did not retain or could not join: header blocks and
// cookie lists in states 4 to 8, late network blocks, and requests that ended
// without a final block, each by reason. Counts only; it reads no block.
function trafficHeaderCoverage(requests, events = typeof state === 'object' ? state.events : []) {
  const notRetained = new Map(), missing = new Map();
  let unattributedBlocks = 0, unattributedLists = 0;
  const count = (map, key) => map.set(key, (map.get(key) ?? 0) + 1);
  for (const request of Array.isArray(requests) ? requests : []) {
    for (const block of request.headerBlocks ?? []) {
      if (block.malformed) continue;
      if (/^not_captured_/.test(block.state ?? '')) count(notRetained, `headers:${block.state}`);
      unattributedBlocks = Math.max(unattributedBlocks, block.unattributedBlocks ?? 0);
    }
    for (const list of request.cookieLists ?? []) {
      if (list.malformed) continue;
      if (/^not_captured_/.test(list.state ?? '')) count(notRetained, `cookies:${list.state}`);
      unattributedLists = Math.max(unattributedLists, list.unattributedLists ?? 0);
    }
    const {hops, last, life, dropped} = trafficFinalBlocks(request, events);
    if (last === null || hops.get(last).network) continue;
    const reason = trafficQualifiedReason(trafficMissingReason(life, true), dropped);
    if (reason !== 'in_progress') count(missing, reason);
  }
  return {notRetained, missing, unattributedBlocks, unattributedLists};
}

const TRAFFIC_NOT_RETAINED_LABELS = Object.freeze({not_captured_block_limit: 'too large',
  not_captured_artifact_unavailable: 'file storage was off', not_captured_transfer_refused: 'the queue was full',
  not_captured_session_budget: 'past the limit of an older browser', not_captured_url: 'no followed hop or no HTTP(S) address'});

// What the index says the capture lost of one row's headers and cookies.
const TRAFFIC_LOST_PARTS = Object.freeze({request_headers: 'request headers', response_headers: 'response headers',
  sent_cookies: 'sent cookies', received_cookies: 'received cookies'});
const TRAFFIC_LOST_REASONS = Object.freeze({...TRAFFIC_NOT_RETAINED_LABELS, no_record: 'no record of them arrived',
  download: 'the browser does not report those of a download'});

function trafficHeadersLostLabel(request) {
  return request.headersLost.some(lost => lost.part.endsWith('_headers')) ? 'Headers lost' : 'Cookies lost';
}

// One sentence, its parts grouped by reason, or '' for a row that lost none.
function trafficHeadersLostText(request) {
  const reasons = new Map();
  for (const lost of request?.headersLost ?? []) {
    reasons.set(lost.reason, [...reasons.get(lost.reason) ?? [], TRAFFIC_LOST_PARTS[lost.part] ?? lost.part]);
  }
  const named = [...reasons].map(([reason, parts]) => `${parts.join(', ')} (${TRAFFIC_LOST_REASONS[reason] ?? reason.replaceAll('_', ' ')})`);
  return named.length ? `Not recorded: ${named.join('; ')}.` : '';
}

// "reason" for one reason, else "n reason, m reason".
function trafficReasonList(reasons, labels) {
  const label = reason => labels[reason] ?? reason.replaceAll('_', ' ');
  return reasons.length === 1 ? label(reasons[0][0])
    : reasons.map(([reason, value]) => `${value} ${label(reason)}`).join(', ');
}

// What was not kept or joined, and why: one line each for the footer's
// breakdown, as {text, raw}, `raw` the recorded reason names for its tooltip.
function trafficHeaderCoverageParts(coverage) {
  if (!coverage) return [];
  const parts = [];
  const add = (text, reasons) => parts.push({text, raw: reasons.map(([reason, value]) => `${reason} ×${value}`).join(', ')});
  for (const [kind, noun] of [['headers', 'header set'], ['cookies', 'cookie list']]) {
    const reasons = [...coverage.notRetained].filter(([key]) => key.startsWith(`${kind}:`))
      .map(([key, total]) => [key.slice(kind.length + 1), total]);
    const total = reasons.reduce((sum, [, value]) => sum + value, 0);
    if (!total) continue;
    add(`${countText(total, noun)} not kept: ${trafficReasonList(reasons, TRAFFIC_NOT_RETAINED_LABELS)}`, reasons);
  }
  // Network blocks and lists that arrived after their request ended: on no row.
  const late = [['unattributed_header_blocks', coverage.unattributedBlocks], ['unattributed_cookie_lists', coverage.unattributedLists]].filter(([, value]) => value);
  const lateTotal = late.reduce((sum, [, value]) => sum + value, 0);
  if (lateTotal) add(`${countText(lateTotal, 'header set')} arrived too late to belong to a request`, late);
  const missing = [...coverage.missing];
  const total = missing.reduce((sum, [, value]) => sum + value, 0);
  if (total) {
    add(`${countText(total, 'request')} without the headers that were sent: ${trafficReasonList(missing, TRAFFIC_MISSING_LABELS)}`, missing);
  }
  return parts;
}

function trafficHeaderCoverageNotice(coverage) {
  return trafficHeaderCoverageParts(coverage).map(({text}) => text).join(' · ');
}

// Every block and list not retained, late record and request without final
// headers: the one count the footer shows.
function trafficHeaderGapCount(coverage) {
  if (!coverage) return 0;
  const sum = values => [...values].reduce((total, value) => total + value, 0);
  return sum(coverage.notRetained.values()) + coverage.unattributedBlocks + coverage.unattributedLists +
    sum(coverage.missing.values());
}

// The footer keeps one item, "N header sets missing", a button that opens its
// breakdown below it, so the footer stays the size it was however many
// reasons there are; the breakdown is text only.
function renderTrafficHeaderGaps(button, detail, coverage) {
  if (!button || !detail) return;
  const count = trafficHeaderGapCount(coverage);
  const label = `${countText(count, 'header set')} missing`;
  button.hidden = count === 0;
  if (button.textContent !== label) button.textContent = label;
  if (count === 0) setTrafficHeaderGapsOpen(button, detail, false);
  const parts = trafficHeaderCoverageParts(coverage);
  const key = JSON.stringify(parts);
  if (detail.dataset.renderKey === key) return;
  detail.dataset.renderKey = key;
  const list = trafficNode('ul', 'request-header-gaps-list');
  list.append(...parts.map(({text, raw}) => {
    const item = trafficNode('li', '', text);
    item.title = raw;
    return item;
  }));
  detail.replaceChildren(list);
}

function setTrafficHeaderGapsOpen(button, detail, open) {
  button.setAttribute('aria-expanded', String(open));
  detail.hidden = !open;
}
