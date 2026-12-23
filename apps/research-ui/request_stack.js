/* Initiator tab: the native request call stack (protocol/native-network-v3.md)
 * and the request initiator chain. Frames come from get_request_stack;
 * captured names and URLs are inserted as text only. */
const REQUEST_STACK_STATES = Object.freeze({1: 'captured', 2: 'no_script', 3: 'unsupported_thread',
  4: 'not_retained_artifact_unavailable', 5: 'not_retained_budget', 6: 'not_walked_thread_limit'});

// not_retained_budget and not_walked_thread_limit come only from captures
// recorded by a browser that still capped stacks per thread and workers per
// renderer; current builds record every stack on every worker.
const REQUEST_STACK_NOTES = Object.freeze({
  unsupported_thread: 'Stacks are recorded on the document main thread and in dedicated, shared and service workers. This request started on another thread: a worklet, or a loader thread that runs no script.',
  not_retained_artifact_unavailable: 'The stack was walked but its frames were not retained: the Artifact category was off.',
  not_retained_budget: 'The stack was walked but its frames were not retained: the browser that recorded this capture sent at most 1,024 stacks per thread. Current builds retain every stack.',
  not_walked_thread_limit: 'No stack was walked: the browser that recorded this capture gave stack tables to at most 32 workers per renderer. Current builds walk every worker.'
});

const REQUEST_STACK_REASONS = Object.freeze({
  script_identity_missing: 'no script identity record',
  script_identity_outside_scan: 'not in the scanned range',
  source_unavailable: 'source unavailable',
  source_not_retained: 'source not retained',
  source_backlog: 'source not sent: the renderer had too much waiting to transfer',
  source_artifact_missing: 'source artifact missing',
  source_artifact_unreadable: 'source artifact unreadable',
  source_not_utf8: 'source is not UTF-8',
  position_outside_source: 'position outside the retained source'
});

function requestStackBytes(event) {
  const hex = typeof event?.payload === 'string' ? event.payload : '';
  if (hex.length !== 256 || !/^[0-9a-f]+$/.test(hex)) return null;
  return Uint8Array.from(hex.match(/../g), byte => Number.parseInt(byte, 16));
}

const REQUEST_STACK_THREADS = Object.freeze({1: 'document', 2: 'dedicated_worker', 3: 'shared_worker', 4: 'service_worker'});
const REQUEST_STACK_THREAD_NAMES = Object.freeze({document: 'the document main thread',
  dedicated_worker: 'a dedicated worker', shared_worker: 'a shared worker', service_worker: 'a service worker'});

/* The 16-byte stack scope at `at`: its thread kind, or null when malformed. */
function requestStackScope(bytes, at) {
  const view = new DataView(bytes.buffer, bytes.byteOffset + at, 16);
  const thread = REQUEST_STACK_THREADS[bytes[at]];
  const key = view.getBigUint64(8, true);
  if (!thread || bytes.subarray(at + 1, at + 8).some(Boolean) || (thread === 'document') !== (key === 0n)) return null;
  return thread;
}

function requestStackFrameValid(bytes, at, isAsync) {
  const view = new DataView(bytes.buffer, bytes.byteOffset + at, 16);
  const [kind, flags, combinator, script, detail] =
    [view.getUint8(0), view.getUint8(1), view.getUint16(2, true), view.getUint32(4, true), view.getUint32(12, true)];
  if (kind === 1) return !isAsync && script !== 0 && combinator === 0 && (flags & ~3) === 0;
  if (kind === 2) return !isAsync && script !== 0 && combinator === 0 && flags === 0;
  if (kind === 3) return isAsync && script !== 0 && combinator === 0 && (flags & ~2) === 0;
  if (kind === 4) return isAsync && script === 0 && combinator >= 1 && combinator <= 3 && flags === 0 && detail === 0;
  return false;
}

// What asked for a request that no script started: byte 96 of version 4.
const REQUEST_STACK_STARTERS = Object.freeze(['not_known', 'parser', 'style', 'module_import', 'script_not_held']);
const REQUEST_STACK_STARTER_ROWS = Object.freeze({
  parser: ['Parser', 'The HTML or XML parser asked for this request while it read the document. No JavaScript was running.'],
  style: ['CSS', 'A style sheet or a style attribute asked for this request. No JavaScript was running.'],
  module_import: ['Module import', 'An import statement of a module script asked for this request. No JavaScript was running.'],
  script_not_held: ['Script, stack gone', 'A script asked for this request earlier. When the request started, newer calls had taken the place of that script’s call stack.'],
  not_known: ['Not known', 'No JavaScript was running when this request started, and the browser could not tell what asked for it.']
});
const REQUEST_STACK_STARTER_UNRECORDED = 'No JavaScript was running when this request started. The browser that recorded this capture did not say what asked for it: the parser, a style sheet, or a script whose request started later.';

/* The request_initiator_stack payload rules of include/reb/request_stack.hpp,
 * or null for a malformed record. Version 2 adds the task chain, version 3
 * the scope: the thread whose isolate the frames' script IDs belong to,
 * version 4 what asked for a request that started later or without a script. */
function decodeRequestStackRecord(event) {
  const bytes = requestStackBytes(event);
  if (!bytes || event.category !== 'network' || event.type !== 'request_initiator_stack' ||
      event.flags !== 0 || event.artifact_id !== '0' || event.request_id === '0' ||
      event.initiator_request_id !== 0 || event.initiator_process_id !== 0 ||
      BigInt(event.parent_event_id) === 0n || BigInt(event.parent_event_id) >= BigInt(event.sequence_number)) return null;
  const view = new DataView(bytes.buffer);
  const version = view.getUint16(0, true);
  const starters = version === 4;
  const scoped = version === 3 || starters;
  const tasks = version === 2 || scoped;
  const taskSegments = view.getUint16(6, true);
  const state = REQUEST_STACK_STATES[bytes[4]];
  if ((version !== 1 && !tasks) || view.getUint16(2, true) !== 128 || (!tasks && taskSegments !== 0) ||
      bytes.subarray(starters ? 97 : scoped ? 96 : 80).some(Boolean)) return null;
  // A thread with no worker or document isolate (state 3) names no scope;
  // only versions 3 and 4 have the thread limit (state 6), which names its worker.
  if (state === 'not_walked_thread_limit' && !scoped) return null;
  const thread = scoped && state !== 'unsupported_thread' ? requestStackScope(bytes, 80) : null;
  if (scoped && (state === 'unsupported_thread' ? bytes.subarray(80, 96).some(Boolean) : !thread)) return null;
  const flags = bytes[5];
  const [total, recorded, omitted] = [8, 12, 16].map(at => view.getUint32(at, true));
  const [asyncFrames, segments] = [view.getUint16(20, true), view.getUint16(22, true)];
  const [wasm, scripts] = [view.getUint32(24, true), view.getUint32(28, true)];
  if (!state || (flags & ~(starters ? 0x3f : tasks ? 0x1f : 0x0f)) !== 0) return null;
  const starter = starters && bytes[96] <= (state === 'no_script' ? 4 : 0) ? REQUEST_STACK_STARTERS[bytes[96]] : null;
  if (starters && !starter) return null;
  const askedEarlier = Boolean(flags & 32);
  const record = {state, thread, total, recorded, omitted, asyncFrames, segments, wasm, taskSegments, askedEarlier,
    starter: state === 'no_script' ? starter : null,
    framesOmitted: Boolean(flags & 2), asyncTruncated: Boolean(flags & 4),
    chainCut: tasks && Boolean(flags & 8), chainTruncated: Boolean(flags & 16)};
  if (state === 'no_script' || state === 'unsupported_thread' || state === 'not_walked_thread_limit') {
    return (flags & ~(tasks ? 0 : 8)) === 0 && taskSegments === 0 && !bytes.subarray(8, 80).some(Boolean) ? record : null;
  }
  // The page asked in an earlier task: the task chain is all there is, and the
  // innermost frame is the script's that asked.
  if (askedEarlier) {
    return (state === 'captured' || state === 'not_retained_artifact_unavailable') && !bytes.subarray(8, 22).some(Boolean) &&
      !bytes.subarray(24, 32).some(Boolean) && !(flags & 6) && (!(flags & 1) || state === 'captured') &&
      taskSegments >= 1 && taskSegments <= 32 && segments === taskSegments &&
      (!record.chainTruncated || taskSegments === 32) && bytes.subarray(32, 64).some(Boolean) &&
      requestStackFrameValid(bytes, 64, false) ? record : null;
  }
  const frames = recorded + asyncFrames;
  const chain = tasks
    ? taskSegments <= 32 && segments === asyncFrames + taskSegments && (!record.chainTruncated || taskSegments === 32)
    : segments <= asyncFrames;
  const valid = recorded >= 1 && recorded <= 1024 && recorded + omitted === total &&
    (omitted !== 0) === record.framesOmitted && (omitted === 0 || recorded === 1024) &&
    asyncFrames <= 32 && chain && (!record.asyncTruncated || asyncFrames === 32) &&
    (!(flags & 1) || state === 'captured') && wasm <= frames && scripts <= frames &&
    bytes.subarray(32, 64).some(Boolean) && requestStackFrameValid(bytes, 64, false);
  return valid ? record : null;
}

/* The renderer and sequence a navigation_initiator_link names, or null. */
function decodeNavigationLink(event) {
  const bytes = requestStackBytes(event);
  if (!bytes || event.category !== 'network' || event.type !== 'navigation_initiator_link' ||
      event.flags !== 0 || event.artifact_id !== '0' || event.request_id === '0' ||
      BigInt(event.parent_event_id) === 0n) return null;
  const view = new DataView(bytes.buffer);
  const processId = view.getUint32(4, true);
  const sequence = view.getBigUint64(8, true);
  if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== 128 || processId === 0 || sequence === 0n ||
      bytes.subarray(16).some(Boolean)) return null;
  return {processId, sequence: sequence.toString()};
}

function requestStackFile(url) {
  const text = String(url ?? '');
  try {
    const parsed = new URL(text);
    return parsed.pathname.split('/').filter(Boolean).pop() || parsed.host || text;
  } catch {
    return text;
  }
}

function requestStackFrameText(frame) {
  const resolution = frame.resolution ?? {};
  if (frame.kind === 'wasm') {
    const name = resolution.function_name ?? `wasm-function[${frame.function_index}]`;
    const at = `0x${Number(frame.module_offset).toString(16)}`;
    return resolution.status === 'resolved'
      ? `${name} @ ${requestStackFile(resolution.url)}:${at}`
      : `wasm-function[${frame.function_index}] @ script ${frame.script_id}:${at} · ${REQUEST_STACK_REASONS[resolution.reason] ?? 'unresolved'}`;
  }
  if (resolution.status !== 'resolved') {
    return `(script ${frame.script_id}) @ offset ${frame.position} · ${REQUEST_STACK_REASONS[resolution.reason] ?? 'unresolved'}`;
  }
  const name = resolution.function_name ?? '(anonymous)';
  const file = frame.eval ? `VM${frame.script_id}` : requestStackFile(resolution.url);
  return `${name} @ ${file}:${resolution.line}:${resolution.column}`;
}

const REQUEST_STACK_SEPARATORS = Object.freeze({await: 'await', promise_all: 'Promise.all',
  promise_all_settled: 'Promise.allSettled', promise_any: 'Promise.any'});

const REQUEST_STACK_TASKS = Object.freeze({set_timeout: 'setTimeout', set_interval: 'setInterval',
  request_animation_frame: 'requestAnimationFrame', request_idle_callback: 'requestIdleCallback',
  post_message: 'postMessage', xhr_send: 'XMLHttpRequest.send', post_task: 'scheduler.postTask',
  event: 'Event or observer', microtask: 'Microtask', message_port: 'MessagePort.postMessage',
  broadcast_channel: 'BroadcastChannel.postMessage', worker_message: 'Worker postMessage'});

// A microtask whose registering call was recorded reads as that call.
const REQUEST_STACK_REGISTRATIONS = Object.freeze({then: 'Promise.then', catch: 'Promise.catch',
  finally: 'Promise.finally', await: 'await'});

const REQUEST_STACK_TASK_NOTES = Object.freeze({
  not_recorded: 'the call that registered it is not recorded: promise registration stacks were off (Promise stacks, under Advanced options in New Live Session…, records them)',
  not_recorded_promise_stacks_on: 'the call that registered it is not recorded: promise registration stacks were on, but this thread remembered no registration for it (a builtin such as Promise.all registered it, capture was off when it was registered, or 2,048 later registrations replaced it)',
  no_script: 'scheduled while no script ran (the browser, the parser or a native callback); the chain ends here',
  origin_rejected: 'its task origin did not validate (forged, damaged or longer than 1,544 bytes), so the sender is not known; the chain ends here',
  not_retained_artifact_unavailable: 'frames not retained: the Artifact category was off',
  not_retained_budget: 'frames not retained: the browser that recorded this capture sent at most 1,024 scheduling stacks per thread; current builds send every one',
  not_retained_budget_registration: 'frames not retained: the browser that recorded this capture sent at most 1,024 promise registration stacks per thread; current builds send every one',
  artifact_missing: 'frames artifact missing'
});

/* The note for a task segment without retained frames, or null. */
function requestStackTaskNote(segment) {
  if (segment.state === 'captured') return segment.frames_retained ? null : REQUEST_STACK_TASK_NOTES.artifact_missing;
  if (segment.state === 'not_recorded' && segment.promise_stacks_on) return REQUEST_STACK_TASK_NOTES.not_recorded_promise_stacks_on;
  if (segment.state === 'not_retained_budget' && segment.kind === 'microtask') return REQUEST_STACK_TASK_NOTES.not_retained_budget_registration;
  return REQUEST_STACK_TASK_NOTES[segment.state] ?? null;
}

const REQUEST_STACK_NAVIGATIONS = Object.freeze({location: 'a location assignment', form_submission: 'a form submission',
  window_open: 'window.open', other_script: 'script'});

const REQUEST_STACK_RETRY_MS = 2000;
const REQUEST_STACK_CACHE = 32;

function createRequestStackPanel({open, refresh, load = null, openRequest = null}) {
  const cache = new Map();
  const fetchStack = load ?? (async parameters => {
    const response = await fetch(`/api/request-stack?${new URLSearchParams(parameters)}`, {cache: 'no-store', signal: AbortSignal.timeout(10000)});
    if (!response.ok) throw new Error(`Request stack store returned ${response.status}`);
    return response.json();
  });

  function heading(text) {
    const node = document.createElement('div');
    node.className = 'request-stack-heading';
    node.setAttribute('role', 'heading');
    node.setAttribute('aria-level', '3');
    node.textContent = text;
    return node;
  }
  function note(text) {
    const node = document.createElement('div');
    node.className = 'field-empty';
    node.textContent = text;
    return node;
  }
  const counted = (count, noun) => `${Number(count).toLocaleString('en-US')} ${noun}${Number(count) === 1 ? '' : 's'}`;

  function row(text, className) {
    const item = document.createElement('li');
    item.className = className;
    item.textContent = text;
    return item;
  }

  function frameItem(frame) {
    const item = document.createElement('li');
    item.className = 'request-stack-frame';
    const text = requestStackFrameText(frame);
    if (frame.resolution?.status === 'resolved' && frame.resolution.artifact_id) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'request-stack-open';
      button.textContent = text;
      button.title = `Open in Sources: ${frame.resolution.url ?? ''}`;
      button.addEventListener('click', () => open(frame));
      item.append(button);
    } else {
      item.textContent = text;
    }
    // A researcher name for a Wasm frame's function, beside the captured one.
    const analyst = frame.kind === 'wasm' ? globalThis.RebWasmFunctionNames?.nameOf(frame.module_sha256, frame.function_index) : null;
    if (analyst) item.append(' ', globalThis.RebWasmFunctionNames.nameNode(analyst, 'request-stack-analyst-name'));
    return item;
  }

  function frameList(stack) {
    const list = document.createElement('ol');
    list.className = 'request-stack-frames';
    list.setAttribute('aria-label', 'Request call stack frames, innermost first');
    for (const frame of stack.frames ?? []) {
      const separator = REQUEST_STACK_SEPARATORS[frame.kind];
      if (separator) list.append(row(separator, 'request-stack-separator'));
      if (frame.kind.startsWith('promise_')) continue;
      list.append(frameItem(frame));
      if (stack.omitted_after_index === frame.index) {
        list.append(row(`${counted(stack.omitted, 'frame')} omitted`, 'request-stack-separator'));
      }
    }
    // Each async task that led here, nearest first, with the stack that scheduled it.
    for (const segment of stack.task_segments ?? []) {
      const asked = stack.asked_earlier && segment.index === 0 && segment.kind === 'event';
      const label = asked ? 'Asked for this load'
        : REQUEST_STACK_REGISTRATIONS[segment.registration] ?? REQUEST_STACK_TASKS[segment.kind] ?? 'Async task';
      // A segment a message carried names the thread or process that posted it.
      const where = segment.scope && segment.scope.elsewhere
        ? ` · on ${REQUEST_STACK_THREAD_NAMES[segment.scope.thread] ?? 'another thread'}${segment.scope.other_process ? ` in process ${segment.scope.process_id}` : ''}`
        : '';
      list.append(row(`${label}${where}`, 'request-stack-separator'));
      const frames = segment.frames ?? [];
      const reason = requestStackTaskNote(segment);
      if (reason && (!frames.length || !segment.frames_retained)) list.append(row(reason, 'request-stack-note'));
      for (const frame of frames) list.append(frameItem(frame));
      if (segment.bounded) {
        list.append(row(`stopped at ${segment.kind === 'microtask' ? 32 : 256} frames`, 'request-stack-separator'));
      }
    }
    if (stack.task_chain_cut) list.append(row('Earlier async callers were not recorded', 'request-stack-separator'));
    return list;
  }

  // Reads a stack from get_request_stack once, then again after a transient failure.
  function resolved(key, parameters, sequence) {
    let entry = cache.get(key);
    const retry = entry?.retryable && Date.now() - entry.failedAt >= REQUEST_STACK_RETRY_MS;
    if ((!entry || retry) && typeof location !== 'undefined' && location.protocol !== 'file:') {
      const next = {status: 'loading'};
      cache.delete(key);
      cache.set(key, next);
      while (cache.size > REQUEST_STACK_CACHE) cache.delete(cache.keys().next().value);
      fetchStack(parameters)
        .then(body => {
          next.status = body?.status === 'recorded' && body.request?.sequence_number === sequence ? 'ready' : 'error';
          next.document = body;
          if (body?.status === 'outside_scan') {
            // Unknown, not absent. Only an index still catching up can change the answer;
            // otherwise another read would scan the same bytes to the same result.
            Object.assign(next, {error: 'This stack is not in the scanned range of the event store, so it is unknown rather than missing.',
              retryable: body.index_behind === true, failedAt: Date.now()});
            return;
          }
          next.error = next.status === 'error' ? 'The stored stack no longer matches this request record.' : null;
        }, error => {
          Object.assign(next, {status: 'error', retryable: true, failedAt: Date.now(),
            error: error?.name === 'TimeoutError' ? 'The request stack store did not answer within 10 seconds.' : error.message});
        })
        .finally(() => refresh());
      entry ??= next;
    }
    return entry;
  }

  function stackNodes(stack, record) {
    const nodes = [];
    if (!stack.frames_retained && stack.state === 'captured') {
      nodes.push(note('The frames artifact is not retained; only the innermost frame is shown.'));
    }
    if (stack.asked_earlier) nodes.push(note('The browser started this request in a later task. These are the calls that asked for it.'));
    nodes.push(frameList(stack));
    if (record?.asyncTruncated || stack.async_truncated) nodes.push(note('The await chain continues past 32 frames.'));
    if (stack.task_chain_truncated) nodes.push(note('The task chain continues past 32 segments.'));
    if (stack.async_callers_not_shown?.length) {
      // Items can hold commas and colons of their own, so semicolons part them.
      nodes.push(note(`Async callers not shown: ${stack.async_callers_not_shown.join('; ')}.`));
    }
    return nodes;
  }

  // A browser navigation row: the stack its navigation_initiator_link names.
  function navigationSection(request, linkEvent, link) {
    const key = [linkEvent.session_id, link.processId, 'navigation', link.sequence].join(':');
    const entry = resolved(key, {process_id: String(link.processId), navigation_sequence: link.sequence,
      session_id: linkEvent.session_id}, link.sequence);
    if (!entry || entry.status === 'loading') return [note('Script started this navigation. Resolving frames from retained sources.')];
    if (entry.status === 'error') return [note(entry.error || 'The navigation stack is unavailable.')];
    const stack = entry.document;
    const nodes = [note(`Started by ${REQUEST_STACK_NAVIGATIONS[stack.navigation?.kind] ?? 'script'}.`)];
    if (REQUEST_STACK_NOTES[stack.state]) nodes.push(note(REQUEST_STACK_NOTES[stack.state]));
    return [...nodes, ...stackNodes(stack, null)];
  }

  // A request named by another row, opened when this view can.
  function requestItem({id, method, path, status}) {
    const text = `${method} ${path}${status === 'pending' ? '' : ` · ${status}`}`;
    if (!openRequest) return row(text, 'request-stack-frame');
    const item = document.createElement('li');
    item.className = 'request-stack-frame';
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'request-stack-open';
    button.textContent = text;
    button.title = `Show this request in Traffic: ${id}`;
    button.addEventListener('click', () => openRequest(id));
    item.append(button);
    return item;
  }
  function requestList(label, requests) {
    const list = document.createElement('ol');
    list.className = 'request-stack-frames';
    list.setAttribute('aria-label', label);
    list.append(...requests.map(requestItem));
    return list;
  }

  // A CORS preflight has no caller of its own: it names the request it was sent for.
  function preflightSection(request) {
    return [heading('Sent for'), request.preflightFor
      ? requestList('The request this preflight was sent for', [request.preflightFor])
      : note('The request it was sent for is not in the retained records.'),
    note('The browser sent this CORS preflight itself, to ask the server whether the page may send that request. The code that asked is on that request.')];
  }

  function stackSection(request) {
    if (request?.initiator === 'preflight') return preflightSection(request);
    const nodes = [heading('Request call stack')];
    const initiated = request?.events?.find(event => event.type === 'request_initiated') ?? null;
    const stackEvent = initiated ? (request.details ?? []).find(event => event.type === 'request_initiator_stack' &&
      event.parent_event_id === initiated.sequence_number && event.process_id === initiated.process_id &&
      event.session_id === initiated.session_id) ?? null : null;
    if (!stackEvent) {
      const linkEvent = initiated ? null : (request?.details ?? []).find(event => event.type === 'navigation_initiator_link') ?? null;
      const link = linkEvent ? decodeNavigationLink(linkEvent) : null;
      if (link) return [...nodes, ...navigationSection(request, linkEvent, link)];
      nodes.push(note(linkEvent
        ? 'The navigation initiator link is malformed.'
        : initiated
          ? 'No request call stack record. Request stacks were off for this session (Advanced options in New Live Session…), its browser predates them, or the record left the retained window.'
          : 'No renderer request record, and no script navigation stack names this request.'));
      return nodes;
    }
    const record = decodeRequestStackRecord(stackEvent);
    if (!record) {
      nodes.push(note('The request call stack record is malformed.'));
      return nodes;
    }
    if (record.state === 'no_script') {
      const worker = record.thread && record.thread !== 'document';
      const [label, text] = worker && record.starter !== 'script_not_held'
        ? ['Worker loader', `No JavaScript was running when ${REQUEST_STACK_THREAD_NAMES[record.thread]} started this request: its script or module loader, or a start the loader deferred.`]
        : record.starter ? REQUEST_STACK_STARTER_ROWS[record.starter] : [REQUEST_STACK_STARTER_ROWS.not_known[0], REQUEST_STACK_STARTER_UNRECORDED];
      nodes.push(row(label, 'request-stack-parser'), note(text));
      return nodes;
    }
    if (record.state === 'unsupported_thread') {
      nodes.push(note(REQUEST_STACK_NOTES[record.state]));
      return nodes;
    }
    if (record.state === 'not_walked_thread_limit') {
      nodes.push(note(`Started in ${REQUEST_STACK_THREAD_NAMES[record.thread]}.`), note(REQUEST_STACK_NOTES[record.state]));
      return nodes;
    }
    const key = [stackEvent.session_id, stackEvent.process_id, stackEvent.request_id, stackEvent.sequence_number].join(':');
    const entry = resolved(key, {process_id: String(stackEvent.process_id), request_id: stackEvent.request_id,
      session_id: stackEvent.session_id}, stackEvent.sequence_number);
    if (REQUEST_STACK_NOTES[record.state]) nodes.push(note(REQUEST_STACK_NOTES[record.state]));
    if (record.thread && record.thread !== 'document') nodes.push(note(`Started in ${REQUEST_STACK_THREAD_NAMES[record.thread]}.`));
    if (!entry || entry.status === 'loading') {
      nodes.push(note(record.askedEarlier ? 'JavaScript asked for this request in an earlier task. Resolving frames from retained sources.'
        : `${counted(record.total, 'synchronous frame')}${record.asyncFrames ? ` and ${counted(record.asyncFrames, 'async frame')}` : ''}${record.taskSegments ? ` after ${counted(record.taskSegments, 'async task')}` : ''}. Resolving frames from retained sources.`));
      return nodes;
    }
    if (entry.status === 'error') {
      nodes.push(note(entry.error || 'The request call stack is unavailable.'));
      return nodes;
    }
    nodes.push(...stackNodes(entry.document, record));
    return nodes;
  }

  function render(container, request, chainNodes) {
    const preflights = request?.preflights?.length
      ? [heading('CORS preflight'), requestList('CORS preflights sent for this request', request.preflights)] : [];
    container.replaceChildren(...stackSection(request), ...preflights, heading('Request initiator chain'), ...chainNodes);
  }

  return {render};
}
