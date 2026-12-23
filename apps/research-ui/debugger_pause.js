/* Paused-state sections of the Sources debugger sidebar
 * (protocol/native-debugger-pause-v1.md). They register themselves with
 * RebDebuggerSidebar.addSection, so this file adds Breakpoints, Call stack,
 * Scope, Watch, the document choice, the step controls and the lease without
 * touching the phase 1 sections. Every value the page can see reaches the DOM
 * as text, is bounded by the backend, and is dropped when the pause ends:
 * nothing here is stored, exported or added to evidence. The titlebar
 * indicator at the end labels the whole window while the experiment is on. */
const DEBUGGER_PAUSE = Object.freeze({
  order: 50, watchLimit: 16, expressionBytes: 8192, propertyPage: 256, deadline: 10000, frameRows: 64,
  documentRows: 32, depth: 6, textBytes: 1024, urlBytes: 2048, indicatorInterval: 2000
});

const DEBUGGER_PAUSE_REASONS = Object.freeze({
  breakpoint: 'paused at a breakpoint', exception: 'paused at an exception', step: 'paused after a step',
  pause: 'paused by Pause', debugger_statement: 'paused at the page’s own debugger statement',
  other: 'paused'
});
// The kinds an inspector session can serve. XHR, event listener, DOM and CSP
// breakpoints are Blink's DOMDebugger domain, which it does not dispatch;
// native debugger observation v1 records all four without pausing.
const DEBUGGER_PAUSE_KINDS = Object.freeze({
  line: 'Line', conditional: 'Conditional', logpoint: 'Logpoint'
});
const DEBUGGER_PAUSE_EXCEPTIONS = Object.freeze({
  none: 'None', uncaught: 'Uncaught', all: 'All'
});
// The experiment is off unless the session turned it on, so "off" is the
// common answer and says how to turn it on; the reason codes stay the API's.
const DEBUGGER_PAUSE_UNSUPPORTED = Object.freeze({
  browser_debugger_unsupported: 'The pausing debugger experiment is off for this session, so nothing can attach or pause. Start a session with Pausing debugger (experiment) turned on to use it.',
  peer_unavailable: 'The experiment is on, but the browser’s debugger did not answer. This Brave may predate the experiment, or it has closed.',
  peer_not_answering: 'The browser has not answered yet, so whether a page is paused is not known. It is asked again.'
});

function pauseNode(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  // Always text: a value read from a page is never markup here.
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}

function pauseButton(text, className, onClick, disabled = false) {
  const button = pauseNode('button', className, text);
  button.type = 'button';
  button.disabled = disabled;
  button.addEventListener('click', onClick);
  return button;
}

function pauseField(className, placeholder, label, maxLength) {
  const field = pauseNode('input', className);
  field.type = 'text';
  field.placeholder = placeholder;
  field.setAttribute('aria-label', label);
  field.maxLength = maxLength;
  field.spellcheck = false;
  return field;
}

function pauseRow(label, value) {
  const row = pauseNode('div', 'debugger-pause-row');
  row.append(pauseNode('span', 'debugger-pause-label', label),
    pauseNode('span', 'debugger-pause-value', value));
  return row;
}

function pauseDocument(answer) {
  return answer && typeof answer === 'object' ? answer : null;
}

/* Puts exactly `nodes` in `body`, in order, moving only what is out of place.
 * A kept form that is already where it belongs is never detached, so the
 * field a researcher is typing in keeps its text and focus through the
 * sidebar's repaints. */
function pauseMount(body, nodes) {
  for (const child of [...body.children]) if (!nodes.includes(child)) child.remove();
  nodes.forEach((node, index) => {
    if (body.children[index] !== node) body.insertBefore(node, body.children[index] ?? null);
  });
}

/* Nothing in these sections may be operated unless the last read is good and
 * a browser serves the debugger. The sidebar's contract is stricter than
 * "looks inert": every control is a form control with `disabled` set, so one
 * gate decides it for all of them. */
function pauseLive(view) {
  return view?.status === 'ready' && pauseDocument(view?.document)?.availability === 'available';
}

// Before the first read, or in a window with no backend, every section says
// why it has nothing rather than looking like an empty debugger.
const DEBUGGER_PAUSE_UNREAD = Object.freeze({
  loading: 'Reading the debugger state.',
  disconnected: 'The backend is not answering, so the pausing debugger cannot be read.',
  malformed: 'The last answer could not be read, so nothing here is shown.',
  unavailable: 'This window has no backend, so the pausing debugger cannot be read.'
});

function pauseUnsupported(view) {
  const answer = pauseDocument(view?.document);
  if (!answer || answer.availability === 'available') return null;
  return pauseNode('p', 'debugger-pause-unsupported',
    DEBUGGER_PAUSE_UNSUPPORTED[answer.reason] ?? 'The pausing debugger is unsupported.');
}

function pauseUnread(view) {
  const answer = pauseDocument(view?.document);
  if (answer) return null;
  return pauseNode('p', 'debugger-pause-unread',
    DEBUGGER_PAUSE_UNREAD[view?.status] ?? 'The debugger state has not been read yet.');
}

/* The one place that decides whether an action can be sent. Without an
 * authorized document, or without the pause and lease the action needs,
 * nothing is sent and the control is disabled instead. */
function pauseCommand(answer, action, extra = {}) {
  const selected = answer?.document;
  if (!selected) return null;
  const body = {action, target_id: selected.target_id, ...extra};
  if (['resume', 'step_over', 'step_into', 'step_out', 'release_lease', 'evaluate_on_frame', 'get_properties'].includes(action)) {
    const lease = answer?.lease;
    if (!lease || lease.state !== 'active') return null;
    body.lease_id = lease.lease_id;
  }
  return body;
}

/* A resume that names no lease takes back a pause that has not stopped the
 * page yet, and keeps the breakpoints. */
function pauseTakeBack(answer) {
  return answer?.document && answer.pause_pending && !answer.paused
    ? {action: 'resume', target_id: answer.document.target_id} : null;
}

function pauseLeaseText(lease) {
  if (!lease) return 'no lease';
  if (lease.state === 'expired') return 'expired; the browser resumed the page';
  if (lease.state === 'released') return 'released; the page is running';
  const seconds = Math.max(0, Math.round(Number(lease.expires_in_ms ?? 0) / 1000));
  return `active, ${seconds} s left before the browser resumes the page`;
}

// A text the page made, with what the browser says it left out of it.
function pauseShown(text, cut, lone) {
  const notes = [cut ? 'cut' : '', lone > 0 ? countText(lone, 'lone surrogate') : ''].filter(Boolean);
  return notes.length ? `${text} (${notes.join(', ')})` : String(text ?? '');
}

const pauseValueText = value => pauseShown(value.text, value.truncated, value.lone_surrogates);

function pauseBreakpointText(breakpoint) {
  const kind = DEBUGGER_PAUSE_KINDS[breakpoint.kind] ?? breakpoint.kind;
  const script = [breakpoint.url, breakpoint.script_id > 0 ? `script ${breakpoint.script_id}` : ''].filter(Boolean);
  return `${kind} · ${script.join(' · ')} line ${breakpoint.line}:${breakpoint.column}`;
}

function pauseFrameText(frame) {
  const name = pauseShown(frame.function_name, frame.function_name_truncated, frame.function_name_lone_surrogates).trim();
  return `${name || '(anonymous)'} · script ${frame.script_id} line ${frame.line}:${frame.column}`;
}

const pauseUtf8 = text => {
  let bytes = 0;
  for (const char of text) {
    const code = char.codePointAt(0);
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return bytes;
};
const pauseInteger = (text, minimum) => {
  const value = String(text ?? '').trim();
  if (!/^[0-9]{1,10}$/.test(value)) return null;
  const number = Number(value);
  return number >= minimum && number <= 2147483647 ? number : null;
};

/* Local, ephemeral state: watch expressions the researcher typed, the frame
 * they chose and the property pages read while this pause lasts. A new lease
 * clears the values, so a value from one pause can never be shown as if it
 * belonged to the next. */
function createPauseState() {
  return {lease: null, watches: [], watchResults: new Map(), expanded: new Map(), notice: '', busy: false,
    allFrames: false, frameIndex: 0, kind: 'line', current: new Map()};
}

function pauseSync(state, answer) {
  // Not known is not a pause that ended: what was read under it stays.
  if (answer?.availability === 'unknown') return;
  const lease = answer?.lease?.state === 'active' ? answer.lease.lease_id : null;
  if (state.lease !== lease) {
    state.lease = lease;
    state.watchResults = new Map();
    state.expanded = new Map();
    state.allFrames = false;
    state.frameIndex = 0;
  }
}

// The frame Scope and Watch read: the one chosen in Call stack, else the
// innermost.
function pauseFrame(state, answer) {
  const frames = answer?.paused ? answer.pause?.frames ?? [] : [];
  return frames.find(frame => frame.index === state.frameIndex) ?? frames[0] ?? null;
}

function createDebuggerPause(hooks = {}) {
  const fetcher = hooks.fetch ?? ((...args) => globalThis.fetch(...args));
  const state = createPauseState();
  const kept = new WeakMap();
  let repaint = () => {};

  // A form built once per section body; its handlers read the answer of the
  // latest render, never the one they were built under.
  function keptForm(body, build) {
    if (!kept.has(body)) kept.set(body, build());
    return kept.get(body);
  }

  async function send(body) {
    if (!body) return null;
    state.busy = true;
    state.notice = '';
    try {
      const response = await fetcher('/api/native-debugger/actions', {
        method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body),
        signal: typeof AbortSignal?.timeout === 'function' ? AbortSignal.timeout(DEBUGGER_PAUSE.deadline) : undefined
      });
      const value = await response.json().catch(() => null);
      if (!response.ok) {
        state.notice = typeof value?.error === 'string' ? value.error : `the backend returned HTTP ${response.status}`;
        return null;
      }
      if (value?.status && value.status !== 'ok' && value.status !== 'evaluation_error') {
        state.notice = `${body.action}: ${value.reason ?? `${String(value.status).replace(/_/g, ' ')}; nothing else changed`}`;
        if (value.value?.text) state.notice += ` ${value.value.text}`;
      } else if (value?.reason) {
        state.notice = `${body.action}: ${value.reason}`;
      }
      return value;
    } catch (error) {
      state.notice = `${body.action}: ${String(error?.message ?? error)}; whether it ran is unknown and it is not retried`;
      return null;
    } finally {
      state.busy = false;
      repaint();
      // The sidebar reads the state again soon, so a document chosen or a
      // page resumed shows without waiting for its next poll.
      for (const {view} of painted.values()) { view?.refresh?.(); break; }
    }
  }

  async function runWatch(answer, index) {
    const expression = state.watches[index];
    const frame = pauseFrame(state, answer);
    const command = pauseCommand(answer, 'evaluate_on_frame', {call_frame_index: frame?.index ?? 0, expression});
    if (!command) return;
    const value = await send(command);
    if (!value?.value) return;
    state.watchResults.set(expression, value.value);
    // send repainted before this result was stored, so paint it again.
    repaint();
  }

  async function expand(answer, objectId, offset) {
    const command = pauseCommand(answer, 'get_properties', {object_id: objectId, offset,
      limit: DEBUGGER_PAUSE.propertyPage});
    if (!command) return;
    const value = await send(command);
    if (!value?.properties) return;
    const previous = offset === 0 ? [] : (state.expanded.get(objectId)?.items ?? []);
    state.expanded.set(objectId, {
      items: [...previous, ...value.properties.items],
      next: value.properties.next_offset ?? null,
      total: value.properties.total
    });
    repaint();
  }

  function toggle(answer, objectId) {
    if (state.expanded.has(objectId)) { state.expanded.delete(objectId); repaint(); return; }
    void expand(answer, objectId, 0);
  }

  /* One property page, and the objects in it the researcher opened, to
   * DEBUGGER_PAUSE.depth levels. Each level is read only when opened. */
  function properties(answer, objectId, frozen, depth) {
    const page = state.expanded.get(objectId);
    const nodes = [];
    if (!page) return nodes;
    const list = pauseNode('ul', 'debugger-pause-list');
    for (const item of page.items) {
      const row = pauseNode('li', 'debugger-pause-property');
      const name = pauseShown(item.name, item.name_truncated, item.name_lone_surrogates);
      if (item.object_id && depth < DEBUGGER_PAUSE.depth) {
        const open = state.expanded.has(item.object_id);
        row.append(pauseButton(`${open ? '▼' : '▶'} ${name}`, 'debugger-pause-expand',
          () => toggle(answer, item.object_id), frozen));
      } else {
        row.append(pauseNode('span', 'debugger-pause-name', name));
      }
      row.append(pauseNode('span', 'debugger-pause-value', pauseValueText(item)));
      const about = [item.slot && item.slot !== 'own' ? item.slot : '', item.wasm_type ?? ''].filter(Boolean);
      if (about.length) row.append(pauseNode('span', 'debugger-pause-state', about.join(' · ')));
      if (item.object_id && depth < DEBUGGER_PAUSE.depth) {
        const nested = properties(answer, item.object_id, frozen, depth + 1);
        if (nested.length) {
          const inner = pauseNode('div', 'debugger-pause-nested');
          inner.append(...nested);
          row.append(inner);
        }
      }
      list.append(row);
    }
    nodes.push(list);
    if (page.next !== null) {
      nodes.push(pauseButton(`Show more of ${page.total}`, 'debugger-pause-more',
        () => { void expand(answer, objectId, Number(page.next)); }, frozen));
    }
    return nodes;
  }

  // The value an exception pause was thrown with, opened like any other.
  function thrown(answer, frozen) {
    const value = answer.paused ? answer.pause?.exception : null;
    if (!value) return [];
    const text = `${pauseValueText(value)}${value.uncaught ? ' · uncaught' : ' · caught'}`;
    if (!value.object_id) return [pauseRow('Thrown', text)];
    const block = pauseNode('div', 'debugger-pause-scope');
    block.append(pauseButton(`${state.expanded.has(value.object_id) ? '▼' : '▶'} Thrown: ${text}`,
      'debugger-pause-scope-title', () => toggle(answer, value.object_id), frozen),
    ...properties(answer, value.object_id, frozen, 1));
    return [block];
  }

  function stateText(answer) {
    if (answer.paused) return DEBUGGER_PAUSE_REASONS[answer.pause?.reason] ?? 'paused';
    if (answer.stopped_elsewhere) return 'stopped in another document of this process; the browser is ending that stop';
    return answer.pause_pending ? 'running; stops at this document’s next JavaScript' : 'running';
  }

  function notice(nodes) {
    if (state.notice) nodes.push(pauseNode('p', 'debugger-pause-notice', state.notice));
  }

  /* No document is authorized: the documents the Console lists, each with
   * one explicit action that authorizes it. That click is the confirmation
   * the contract requires, so the words beside it say what it allows. */
  function documentChoice(answer, frozen) {
    const nodes = [pauseNode('p', 'debugger-pause-consent',
      'Allowing a document lets your breakpoints, exception pauses and Pause stop it. Pausing changes the page’s timing, the page can detect the debugger, and every same-process frame stops with it.')];
    const frames = Array.isArray(answer?.threads?.frames) ? answer.threads.frames : [];
    if (!frames.length) {
      nodes.push(pauseNode('p', 'debugger-pause-empty',
        'No document is listed yet. Documents appear once the Console connects to this session’s browser.'));
      return nodes;
    }
    const list = pauseNode('ul', 'debugger-pause-list');
    for (const frame of frames.slice(0, DEBUGGER_PAUSE.documentRows)) {
      const row = pauseNode('li', 'debugger-pause-document');
      const name = `${frame.label ?? `${frame.frame} #${frame.target_id}`}${frame.out_of_process ? ' · another process' : ''}`;
      row.append(pauseNode('span', 'debugger-pause-value', name),
        pauseNode('span', 'debugger-pause-state', String(frame.origin ?? '')));
      const command = {action: 'select_document', target_id: String(frame.target_id), confirm_pause: true};
      row.append(pauseButton('Allow pausing', 'debugger-pause-control', () => { void send(command); }, frozen));
      list.append(row);
    }
    nodes.push(list);
    if (frames.length > DEBUGGER_PAUSE.documentRows) {
      nodes.push(pauseNode('p', 'debugger-pause-state',
        `${countText(frames.length - DEBUGGER_PAUSE.documentRows, 'more document is', 'more documents are')} listed in the Console.`));
    }
    return nodes;
  }

  // Availability, the detectable label, the document, quiet mode, the lease,
  // the exception mode and the step controls.
  function renderPause(body, view) {
    const answer = pauseDocument(view?.document);
    pauseSync(state, answer);
    const unread = pauseUnread(view) ?? pauseUnsupported(view);
    if (unread) { body.replaceChildren(unread); return; }
    const nodes = [];
    const frozen = !pauseLive(view) || state.busy;
    // The words the state itself carries, so the interface and an HTTP or
    // MCP client say the same thing about a page that can tell either way.
    const label = pauseNode('p', 'debugger-pause-active',
      answer.active_indication ?? 'Debugger attached to no document');
    label.dataset.active = answer.document ? 'yes' : 'no';
    label.dataset.paused = answer.paused ? 'yes' : 'no';
    nodes.push(label);
    if (answer.paused) nodes.push(pauseNode('p', 'debugger-pause-stopped', 'The page is paused.'));
    if (answer.document) {
      nodes.push(pauseRow('Document',
        `target ${answer.document.target_id}, ${answer.document.frame === 'child' ? 'a same-process iframe' : 'the top frame'}`));
      if (answer.replaced_document) {
        nodes.push(pauseRow('Taken from', `target ${answer.replaced_document}; its breakpoints are gone`));
      }
      if (answer.renderer === 'not_answering') {
        nodes.push(pauseRow('Page', 'busy or showing a dialog, so this is what it said last'));
      }
    } else if (answer.last_clear) {
      nodes.push(pauseRow('Last authorization', `cleared: ${answer.last_clear}`));
    }
    nodes.push(pauseRow('Page debugger statements',
      answer.quiet_mode === true ? 'ignored (quiet mode); only breakpoints you set pause'
        : answer.quiet_mode === false ? 'pause the page' : 'not reported'));
    nodes.push(pauseRow('Lease', pauseLeaseText(answer.lease)));
    nodes.push(pauseRow('State', stateText(answer)));
    if (answer.paused && answer.pause?.note) nodes.push(pauseNode('p', 'debugger-pause-empty', answer.pause.note));
    nodes.push(...thrown(answer, frozen));
    if (!answer.document) {
      nodes.push(...documentChoice(answer, frozen));
      notice(nodes);
      pauseMount(body, nodes);
      return;
    }

    const exceptions = pauseNode('div', 'debugger-pause-controls debugger-pause-exceptions');
    exceptions.append(pauseNode('span', 'debugger-pause-label', 'Pause on exceptions'));
    for (const [mode, text] of Object.entries(DEBUGGER_PAUSE_EXCEPTIONS)) {
      const current = (answer.exceptions ?? 'none') === mode;
      const command = pauseCommand(answer, 'pause_on_exceptions', {mode, confirm_pause: true});
      const button = pauseButton(text, 'debugger-pause-control', () => { void send(command); },
        frozen || current || !command);
      button.setAttribute('aria-pressed', String(current));
      exceptions.append(button);
    }
    nodes.push(exceptions);

    const controls = pauseNode('div', 'debugger-pause-controls');
    const paused = Boolean(answer.paused);
    for (const [text, action] of [['Resume', 'resume'], ['Step over', 'step_over'], ['Step into', 'step_into'],
      ['Step out', 'step_out'], ['Release lease', 'release_lease']]) {
      const command = pauseCommand(answer, action);
      controls.append(pauseButton(text, 'debugger-pause-control',
        () => { void send(command); }, frozen || !paused || !command));
    }
    const pauseNow = pauseCommand(answer, 'pause', {confirm_pause: true});
    controls.append(pauseButton('Pause', 'debugger-pause-control',
      () => { void send(pauseNow); }, frozen || paused || answer.pause_pending || !pauseNow));
    const takeBack = pauseTakeBack(answer);
    if (takeBack) {
      controls.append(pauseButton('Cancel pause', 'debugger-pause-control',
        () => { void send(takeBack); }, frozen));
    }
    const release = pauseCommand(answer, 'release_document');
    controls.append(pauseButton('Release document', 'debugger-pause-control',
      () => { void send(release); }, frozen || !release));
    nodes.push(controls);
    notice(nodes);
    pauseMount(body, nodes);
  }

  /* Adding a breakpoint: the script by id or URL, one-based line, zero-based
   * column (V8's columnNumber), and the kind. A condition or a log message is at most
   * 1,024 bytes; a log message is one literal console.log argument. */
  function breakpointForm() {
    const form = pauseNode('div', 'debugger-pause-breakpoint-form');
    const script = pauseField('debugger-pause-field', 'Script id or URL', 'Script id or URL', DEBUGGER_PAUSE.urlBytes);
    const line = pauseField('debugger-pause-field debugger-pause-number', 'Line', 'Line, from 1', 10);
    const column = pauseField('debugger-pause-field debugger-pause-number', 'Column', 'Column, from 0', 10);
    column.value = '0';
    for (const field of [line, column]) field.inputMode = 'numeric';
    const text = pauseField('debugger-pause-field debugger-pause-watch-input', '', 'Condition or log message', DEBUGGER_PAUSE.textBytes);
    const kinds = pauseNode('div', 'debugger-pause-kinds');
    const kindButtons = Object.entries(DEBUGGER_PAUSE_KINDS).map(([kind, name]) => {
      const button = pauseButton(name, 'debugger-pause-control', () => { state.kind = kind; repaint(); });
      button.dataset.kind = kind;
      return button;
    });
    kinds.append(...kindButtons);
    const add = pauseButton('Add breakpoint', 'debugger-pause-watch-add', () => {
      const answer = state.current.get('breakpoints');
      const values = {line: pauseInteger(line.value, 1), column: pauseInteger(column.value, 0)};
      const message = String(text.value ?? '').trim();
      const named = String(script.value ?? '').trim();
      const id = pauseInteger(named, 1);
      if (!named || pauseUtf8(named) > DEBUGGER_PAUSE.urlBytes) {
        state.notice = `a script id or a URL of at most ${DEBUGGER_PAUSE.urlBytes} bytes is needed; nothing was sent`;
        repaint();
        return;
      }
      const missing = Object.entries(values).filter(([, value]) => value === null).map(([name]) => name);
      if (missing.length) { state.notice = `${missing.join(', ')} must be a whole number; nothing was sent`; repaint(); return; }
      if (state.kind !== 'line' && !message) {
        state.notice = `a ${state.kind === 'logpoint' ? 'log message' : 'condition'} is needed; nothing was sent`;
        repaint();
        return;
      }
      if (pauseUtf8(message) > DEBUGGER_PAUSE.textBytes) {
        state.notice = `the text is over ${DEBUGGER_PAUSE.textBytes} bytes; nothing was sent`;
        repaint();
        return;
      }
      const extra = {...(id === null ? {url: named} : {script_id: id}), ...values, confirm_pause: true};
      if (state.kind === 'conditional') extra.condition = message;
      if (state.kind === 'logpoint') extra.log_message = message;
      const command = pauseCommand(answer, 'set_breakpoint', extra);
      if (command) { text.value = ''; void send(command); }
    });
    const row = pauseNode('div', 'debugger-pause-watch-form');
    row.append(line, column);
    const first = pauseNode('div', 'debugger-pause-watch-form');
    first.append(script);
    const second = pauseNode('div', 'debugger-pause-watch-form');
    second.append(text, add);
    form.append(first, row, kinds, second);
    return {form, fields: [script, line, column, text], text, kindButtons, add};
  }

  function renderBreakpoints(body, view) {
    const answer = pauseDocument(view?.document);
    pauseSync(state, answer);
    state.current.set('breakpoints', answer);
    const unread = pauseUnread(view) ?? pauseUnsupported(view);
    if (unread) { body.replaceChildren(unread); return; }
    const frozen = !pauseLive(view) || state.busy;
    const nodes = [];
    if (answer.document) {
      const parts = keptForm(body, breakpointForm);
      for (const field of parts.fields) field.disabled = frozen;
      parts.text.disabled = frozen || state.kind === 'line';
      parts.text.placeholder = state.kind === 'logpoint' ? 'Log message, sent as literal text'
        : state.kind === 'conditional' ? 'Condition, evaluated where it is set' : 'No text for a line';
      for (const button of parts.kindButtons) {
        const current = button.dataset.kind === state.kind;
        button.disabled = frozen || current;
        button.setAttribute('aria-pressed', String(current));
      }
      parts.add.disabled = frozen;
      nodes.push(parts.form, pauseNode('p', 'debugger-pause-state',
        'Each frame in Call stack names its script id, and Break here sets a line breakpoint where a frame stands. A whole URL also works for a script that has not loaded yet.'));
    }
    const breakpoints = Array.isArray(answer?.breakpoints) ? answer.breakpoints : [];
    if (!breakpoints.length) {
      nodes.push(pauseNode('p', 'debugger-pause-empty', answer.document ? 'No breakpoint is set on this document.'
        : 'No breakpoint is set. Allow pausing on a document in the Pause section to set one.'));
      notice(nodes);
      pauseMount(body, nodes);
      return;
    }
    const list = pauseNode('ul', 'debugger-pause-list');
    for (const breakpoint of breakpoints) {
      const row = pauseNode('li', 'debugger-pause-breakpoint');
      row.append(pauseNode('span', 'debugger-pause-value', pauseBreakpointText(breakpoint)));
      const state_text = [breakpoint.resolved ? 'bound' : breakpoint.script_id > 0 ? 'not bound yet' : 'waits for its script',
        `${breakpoint.hits} ${Number(breakpoint.hits) === 1 ? 'hit' : 'hits'}`];
      if (breakpoint.logpoint) state_text.push('never pauses');
      row.append(pauseNode('span', 'debugger-pause-state', state_text.join(' · ')));
      if (breakpoint.condition_error) {
        row.append(pauseNode('span', 'debugger-pause-threw', `Condition failed: ${breakpoint.condition_error}`));
      }
      const command = pauseCommand(answer, 'remove_breakpoint', {breakpoint_id: breakpoint.breakpoint_id});
      row.append(pauseButton('Remove', 'debugger-pause-remove',
        () => { void send(command); }, frozen || !command));
      list.append(row);
    }
    nodes.push(list);
    notice(nodes);
    pauseMount(body, nodes);
  }

  function renderCallStack(body, view) {
    const answer = pauseDocument(view?.document);
    pauseSync(state, answer);
    body.replaceChildren();
    const unread = pauseUnread(view) ?? pauseUnsupported(view);
    if (unread) { body.append(unread); return; }
    const frozen = !pauseLive(view) || state.busy;
    const pause = answer?.paused ? answer.pause : null;
    if (!pause) {
      body.append(pauseNode('p', 'debugger-pause-empty', 'The page is not paused, so there is no call stack.'));
      return;
    }
    // A 1,024 frame stack is in the contract, so only the rows a reader can
    // use are mounted until they ask for the rest.
    const frames = pause.frames ?? [];
    const shown = state.allFrames ? frames : frames.slice(0, DEBUGGER_PAUSE.frameRows);
    const chosen = pauseFrame(state, answer);
    const list = pauseNode('ol', 'debugger-pause-list');
    for (const frame of shown) {
      const row = pauseNode('li', 'debugger-pause-frame');
      row.dataset.index = String(frame.index);
      row.dataset.selected = String(frame === chosen);
      const pick = pauseButton(pauseFrameText(frame), 'debugger-pause-frame-select', () => {
        if (state.frameIndex === frame.index) return;
        state.frameIndex = frame.index;
        // A watch result belongs to the frame it was read on.
        state.watchResults = new Map();
        repaint();
      }, frozen);
      pick.setAttribute('aria-pressed', String(frame === chosen));
      const breakHere = pauseCommand(answer, 'set_breakpoint',
        {script_id: frame.script_id, line: frame.line, column: frame.column, confirm_pause: true});
      row.append(pick, pauseButton('Break here', 'debugger-pause-read', () => { void send(breakHere); },
        frozen || !breakHere || !(frame.script_id > 0 && frame.line > 0)));
      list.append(row);
    }
    body.append(list);
    if (shown.length < frames.length) {
      body.append(pauseButton(`Show all ${countText(frames.length, 'frame')}`, 'debugger-pause-more',
        () => { state.allFrames = true; repaint(); }, frozen));
    } else {
      // What scheduled this code, nearest first. It has returned, so there is
      // nothing to choose or read in these rows.
      const scheduled = pause.async_stack ?? [];
      const before = pauseNode('ol', 'debugger-pause-list');
      for (const frame of state.allFrames ? scheduled : scheduled.slice(0, DEBUGGER_PAUSE.frameRows)) {
        if (frame.cause) before.append(pauseNode('li', 'debugger-pause-state', `Scheduled by ${frame.cause}`));
        before.append(pauseNode('li', 'debugger-pause-frame debugger-pause-async', pauseFrameText(frame)));
      }
      if (scheduled.length) body.append(before);
      if (before.children.length && !state.allFrames && scheduled.length > DEBUGGER_PAUSE.frameRows) {
        body.append(pauseButton(`Show all ${countText(scheduled.length, 'async frame')}`, 'debugger-pause-more',
          () => { state.allFrames = true; repaint(); }, frozen));
      }
    }
    const counts = [`${pause.frames_recorded} recorded`];
    if (pause.async_frames) counts.push(`${pause.async_frames} async`);
    if (pause.async_truncated) counts.push('the async part goes back further');
    if (pause.frames_truncated) counts.push('deeper than the 1,024 frame bound');
    if (pause.frames_omitted) counts.push('frames left out of this read to keep it within its bound');
    body.append(pauseNode('p', 'debugger-pause-state', counts.join(' · ')));
    const nodes = [];
    notice(nodes);
    body.append(...nodes);
  }

  function renderScope(body, view) {
    const answer = pauseDocument(view?.document);
    pauseSync(state, answer);
    body.replaceChildren();
    const unread = pauseUnread(view) ?? pauseUnsupported(view);
    if (unread) { body.append(unread); return; }
    const frozen = !pauseLive(view) || state.busy;
    const frame = pauseFrame(state, answer);
    if (!frame) {
      body.append(pauseNode('p', 'debugger-pause-empty', 'The page is not paused, so there are no scopes.'));
      return;
    }
    body.append(pauseNode('p', 'debugger-pause-state', `Frame ${frame.index}: ${pauseFrameText(frame)}`));
    for (const scope of frame.scopes ?? []) {
      const block = pauseNode('div', 'debugger-pause-scope');
      const title = [scope.type, scope.name && pauseShown(scope.name, scope.name_truncated, scope.name_lone_surrogates)]
        .filter(Boolean).join(' · ');
      const open = state.expanded.has(scope.object_id);
      block.append(pauseButton(`${open ? '▼' : '▶'} ${title}`, 'debugger-pause-scope-title',
        () => toggle(answer, scope.object_id), frozen));
      block.append(...properties(answer, scope.object_id, frozen, 1));
      body.append(block);
    }
    if (frame.scopes_total) {
      body.append(pauseNode('p', 'debugger-pause-state', `The first ${frame.scopes.length} of ${countText(frame.scopes_total, 'scope')}.`));
    }
    const nodes = [];
    notice(nodes);
    body.append(...nodes);
  }

  function watchForm() {
    const field = pauseField('debugger-pause-watch-input', 'Expression on the chosen frame', 'Watch expression',
      DEBUGGER_PAUSE.expressionBytes);
    const add = pauseButton('Watch', 'debugger-pause-watch-add', () => {
      const answer = state.current.get('watch');
      const expression = String(field.value ?? '').trim();
      if (!expression || state.watches.length >= DEBUGGER_PAUSE.watchLimit ||
        state.watches.includes(expression)) return;
      state.watches.push(expression);
      field.value = '';
      void runWatch(answer, state.watches.length - 1);
      repaint();
    });
    const form = pauseNode('div', 'debugger-pause-watch-form');
    form.append(field, add);
    return {form, field, add};
  }

  function renderWatch(body, view) {
    const answer = pauseDocument(view?.document);
    pauseSync(state, answer);
    state.current.set('watch', answer);
    const unread = pauseUnread(view) ?? pauseUnsupported(view);
    if (unread) { body.replaceChildren(unread); return; }
    const frozen = !pauseLive(view) || state.busy;
    const parts = keptForm(body, watchForm);
    parts.field.disabled = frozen;
    parts.add.disabled = frozen;
    const nodes = [parts.form];
    if (!state.watches.length) {
      nodes.push(pauseNode('p', 'debugger-pause-empty', 'No watch expression. A result is read while the page is paused and kept only until it resumes.'));
      notice(nodes);
      pauseMount(body, nodes);
      return;
    }
    const frame = pauseFrame(state, answer);
    const list = pauseNode('ul', 'debugger-pause-list');
    state.watches.forEach((expression, index) => {
      const row = pauseNode('li', 'debugger-pause-watch');
      const result = state.watchResults.get(expression);
      if (result?.object_id && !result.threw) {
        const open = state.expanded.has(result.object_id);
        row.append(pauseButton(`${open ? '▼' : '▶'} ${expression}`, 'debugger-pause-expand',
          () => toggle(answer, result.object_id), frozen));
      } else {
        row.append(pauseNode('span', 'debugger-pause-name', expression));
      }
      row.append(pauseNode('span', result?.threw ? 'debugger-pause-threw' : 'debugger-pause-value',
        result ? pauseValueText(result)
          : answer?.paused ? 'not read yet' : 'the page is running'));
      row.append(pauseButton('Read', 'debugger-pause-read',
        () => { void runWatch(answer, index); },
        frozen || !answer?.paused ||
        !pauseCommand(answer, 'evaluate_on_frame', {call_frame_index: frame?.index ?? 0, expression})));
      row.append(pauseButton('Remove', 'debugger-pause-remove', () => {
        state.watches.splice(index, 1);
        state.watchResults.delete(expression);
        repaint();
      }, frozen));
      if (result?.object_id && !result.threw) {
        const nested = properties(answer, result.object_id, frozen, 1);
        if (nested.length) {
          const inner = pauseNode('div', 'debugger-pause-nested');
          inner.append(...nested);
          row.append(inner);
        }
      }
      list.append(row);
    });
    nodes.push(list);
    notice(nodes);
    pauseMount(body, nodes);
  }

  /* The sidebar repaints on its own poll. An action a researcher just took
   * has to show at once, so each section remembers the body and view it was
   * last given and paints that again, in place. Nothing re-enters the
   * registry: replacing a section there would unmount it and lose the scope
   * the researcher had just opened. */
  const painted = new Map();
  function section(id, title, order, render, extra = {}) {
    const paint = (body, view) => {
      painted.set(id, {body, view});
      render(body, view);
    };
    // `native: 'pausing'` is what lets these sections use the paused-state
    // words at all, and what the sidebar's own Pausing statement names.
    return {id, title, order, native: 'pausing', render: paint,
      release: () => { painted.delete(id); }, ...extra};
  }

  const sections = [
    section('pause', 'Pause', DEBUGGER_PAUSE.order, renderPause,
      {summary: view => pauseDocument(view?.document)?.paused ? 'paused' : ''}),
    section('breakpoints', 'Breakpoints', DEBUGGER_PAUSE.order + 1, renderBreakpoints,
      {summary: view => String(pauseDocument(view?.document)?.breakpoints?.length ?? 0)}),
    section('call-stack', 'Call stack', DEBUGGER_PAUSE.order + 2, renderCallStack,
      {summary: view => String(pauseDocument(view?.document)?.pause?.frames_recorded ?? 0)}),
    section('scope', 'Scope', DEBUGGER_PAUSE.order + 3, renderScope),
    section('watch', 'Watch', DEBUGGER_PAUSE.order + 4, renderWatch,
      {summary: () => String(state.watches.length)})
  ];
  const byId = new Map(sections.map(entry => [entry.id, entry]));
  repaint = () => {
    for (const [id, {body, view}] of [...painted]) byId.get(id)?.render(body, view);
  };

  return {
    sections,
    state,
    setRepaint(fn) { repaint = typeof fn === 'function' ? fn : () => {}; }
  };
}

/* The titlebar label (SAFETY.md): wherever the researcher is in the app, a
 * session that turned the experiment on says so, and so does a document the
 * debugger holds and a paused page. It reads the session context until it
 * answers, then the debugger state while the window is visible, and only in a
 * live window whose session turned the experiment on; any other window shows
 * nothing and asks nothing. */
function createDebuggerIndicator({element, fetch: fetcher, live, visible = () => true,
  setTimer = setTimeout, clearTimer = clearTimeout}) {
  let timer = 0, on = false, stopped = false;
  const words = {
    on: ['Pausing debugger on', 'This session turned on the pausing debugger experiment. Nothing is attached until a document is allowed in the Sources debugger or by an agent.'],
    active: [null, 'The pausing debugger holds a document. Its breakpoints and exception pauses can stop the page, and the page can detect the debugger.'],
    paused: ['Page paused (detectable)', 'The pausing debugger has stopped a page in this session. It runs again on resume, a step, a released lease, or after the lease of at most 60 seconds.'],
    unavailable: ['Pausing debugger on', 'This session turned on the pausing debugger experiment, but the browser’s debugger did not answer, so nothing is attached or paused.'],
    unknown: ['Debugger not answering', 'The browser has not answered the last read of the pausing debugger, so whether a page is paused is not known. It is asked again.']
  };
  function show(answer) {
    if (!on) return;
    const kind = answer?.availability === 'unknown' ? 'unknown'
      : answer?.availability !== 'available' ? 'unavailable'
      : answer.paused ? 'paused' : answer.document ? 'active' : 'on';
    const [text, title] = words[kind];
    element.textContent = text ?? answer.active_indication ?? 'Debugger active (detectable)';
    element.title = title;
    element.setAttribute('aria-label', `${element.textContent}. ${title}`);
    element.dataset.state = kind;
    element.hidden = false;
  }
  function schedule() {
    clearTimer(timer);
    if (!stopped && on) timer = setTimer(read, DEBUGGER_PAUSE.indicatorInterval);
  }
  // The last state stays shown, marked stale, until a read answers.
  function stale() {
    if (element.dataset.stale === 'true') return;
    element.dataset.stale = 'true';
    element.title = `${element.title} The last read failed, so this may be out of date.`;
  }
  async function read() {
    timer = 0;
    if (!visible()) { schedule(); return; }
    try {
      const response = await fetcher('/api/native-debugger?limit=1', {cache: 'no-store'});
      const answer = response.ok ? await response.json() : null;
      if (answer && typeof answer === 'object') { delete element.dataset.stale; show(answer); } else stale();
    } catch {
      stale();
    }
    schedule();
  }
  // The session context says whether this session turned the experiment on.
  // Until it answers nothing is shown, since the label must never claim an
  // experiment the session may not have, and it is asked again on the same
  // schedule, so a backend that was still starting is not missed.
  async function start() {
    timer = 0;
    if (stopped || !live()) return;
    let context = null;
    if (visible()) {
      try {
        const response = await fetcher('/api/session/context', {cache: 'no-store'});
        context = response.ok ? await response.json() : null;
      } catch {
        context = null;
      }
    }
    if (stopped) return;
    if (!context || typeof context !== 'object') {
      element.hidden = true;
      clearTimer(timer);
      timer = setTimer(start, DEBUGGER_PAUSE.indicatorInterval);
      return;
    }
    on = context.capture_options?.native_debugger === true;
    if (!on) { element.hidden = true; return; }
    show({availability: 'available', document: null, paused: false});
    void read();
  }
  return {start, stop() { stopped = true; clearTimer(timer); }};
}

// The sidebar owns the registry; without it these sections simply do not
// exist, and nothing in them polls, fetches or holds a timer on its own.
function registerDebuggerPause(registry = globalThis.RebDebuggerSidebar) {
  if (!registry?.addSection) return null;
  const panel = createDebuggerPause();
  const removals = panel.sections.map(section => registry.addSection(section));
  return {panel, remove: () => { for (const remove of removals) remove(); }};
}

globalThis.RebDebuggerPause = Object.freeze({create: createDebuggerPause, register: registerDebuggerPause,
  indicator: createDebuggerIndicator});
registerDebuggerPause();
(() => {
  const element = typeof document.querySelector === 'function' ? document.querySelector('#session-debugger') : null;
  if (!element || typeof location !== 'object') return;
  createDebuggerIndicator({element, fetch: (...args) => globalThis.fetch(...args),
    live: () => location.protocol === 'http:' || location.protocol === 'https:',
    visible: () => document.visibilityState !== 'hidden'}).start();
})();
