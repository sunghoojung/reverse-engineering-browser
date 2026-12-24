/* What a debugger sidebar record or answer says, a part of the Sources
 * debugger sidebar (debugger_sidebar.js): counts, sizes and times as text, a
 * record's identity, category, words and own frame, and the checks that
 * keep a malformed record or answer out. No DOM. */

// A loss or gap count in the locale grouping the status bar and its chips use.
function debuggerCount(value) {
  return globalThis.RebEvidenceChips?.formatCount(value) ?? String(value);
}

// The recorded monotonic time, exact to the microsecond.
function debuggerTime(ns) {
  try {
    const micros = BigInt(ns) / 1000n;
    return `${(micros / 1000000n).toString()}.${(micros % 1000000n).toString().padStart(6, '0')} s`;
  } catch {
    return 'time not recorded';
  }
}

// The first record time of a record's session (get_native_debugger's
// time_origins), or null while the event index has not folded that session.
function debuggerOrigin(answer, record) {
  const origins = Array.isArray(answer?.time_origins) ? answer.time_origins : [];
  return origins.find(origin => origin?.session_id === record.session_id)?.monotonic_time_ns ?? null;
}

// A monotonic time as minutes and seconds since `origin`, its session's first
// record; the exact value stays in the row's tooltip and details. Without an
// origin the exact value is all there is.
function debuggerRelativeTime(ns, origin) {
  try {
    if (origin === null || origin === undefined) return debuggerTime(ns);
    const delta = BigInt(ns) - BigInt(origin), sign = delta < 0n ? '-' : '+';
    const ms = (delta < 0n ? -delta : delta) / 1000000n;
    const pad = (value, width) => value.toString().padStart(width, '0');
    const [hours, minutes, seconds] = [ms / 3600000n, ms / 60000n % 60n, ms / 1000n % 60n];
    const clock = hours ? `${hours}:${pad(minutes, 2)}` : `${minutes}`;
    return `${sign}${clock}:${pad(seconds, 2)}.${pad(ms % 1000n, 3)}`;
  } catch {
    return 'time not recorded';
  }
}

function debuggerRecordKey(record) {
  return `${record.session_id}:${record.process_id}:${record.sequence_number}`;
}

function debuggerCategory(type) {
  return type === 'request_watch_match' ? 'network' : 'runtime';
}

// What happened, in the words of the record's decoded detail.
function debuggerObservationText(record) {
  const detail = record.detail ?? {};
  switch (record.type) {
    case 'request_watch_match':
      return `Request rule ${Number(detail.rule) + 1} matched${detail.method_matched ? ', method too' : ''}`;
    case 'listener_dispatch':
      return `${detail.event_type} listener on ${detail.target}${detail.listener ? '' : ' (object or native listener)'}`;
    case 'timer_observation':
      return `${detail.kind === 'interval' ? 'setInterval' : 'setTimeout'} ${detail.phase}, timer ${detail.timer_id}` +
        `${detail.delay_ms ? `, ${detail.delay_ms} ms` : ''}${detail.string_callback ? ', string callback' : ''}`;
    case 'csp_violation':
      return `${detail.directive} ${detail.disposition === 'enforce' ? 'blocked' : 'reported'} ${detail.blocked_host || '(host not recorded)'}`;
    case 'exception_observation':
      return {uncaught: 'Uncaught exception', caught: 'Caught exception', unhandled_rejection: 'Unhandled rejection'}[detail.kind] ?? 'Exception';
    case 'dom_mutation':
      return detail.kind === 'attribute' ? `Attribute ${detail.attribute} changed on element ${Number(detail.node_slot) + 1}`
        : detail.kind === 'subtree' ? `Subtree changed under element ${Number(detail.node_slot) + 1}`
          : `Element ${Number(detail.node_slot) + 1} or a child removed`;
    default:
      return record.type;
  }
}

// The record's own frame: a listener, a timer callback or a throw site.
function debuggerSite(record) {
  const detail = record.detail ?? {};
  return detail.listener ?? detail.callback ?? detail.site ?? null;
}

function debuggerValidObservation(record) {
  return Boolean(record && Object.hasOwn(DEBUGGER_OBSERVATION_KINDS, record.type) &&
    ['session_id', 'frame_id', 'sequence_number', 'parent_event_id', 'request_id', 'monotonic_time_ns'].every(field => DEBUGGER_ID.test(String(record[field]))) &&
    Number.isSafeInteger(record.process_id) && record.stack && typeof record.stack === 'object' && record.detail && typeof record.detail === 'object');
}

// The shape this sidebar reads; anything else is malformed and not used.
function debuggerDocumentProblem(answer) {
  if (!answer || typeof answer !== 'object') return 'the answer is not an object';
  if (answer.contract_version !== 1) return 'an unknown contract version';
  if (!['unsupported', 'available'].includes(answer.availability)) return 'an unknown availability';
  const threads = answer.threads;
  if (!threads || !Array.isArray(threads.frames) || !Array.isArray(threads.workers) || !Array.isArray(threads.observed)) return 'the thread listing is missing';
  if (!answer.watch || !['none', 'armed', 'unknown', 'busy'].includes(answer.watch.state)) return 'the watch state is missing';
  if (!Array.isArray(answer.observations) || !Number.isSafeInteger(answer.observations_malformed)) return 'the observations are missing';
  if (!answer.observations_query || !Array.isArray(answer.observation_budget_gaps)) return 'the observation read is missing';
  return null;
}

// Records newest first, each once.
function debuggerUnique(records) {
  const seen = new Set();
  return records.filter(record => {
    const key = debuggerRecordKey(record);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

function debuggerSentence(text) {
  return /[.!?]$/.test(text) ? text : `${text}.`;
}

function debuggerBytes(value) {
  const bytes = Number(value);
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KiB`;
  return `${bytes} ${bytes === 1 ? 'byte' : 'bytes'}`;
}
