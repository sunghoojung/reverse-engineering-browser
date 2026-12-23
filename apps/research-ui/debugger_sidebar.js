/* Sources debugger sidebar (docs/product/native-debugger-v1.md). Phase 1 is
 * native observation that never pauses: threads, watch rules and observation
 * records come from get_native_debugger, and positions from get_request_stack.
 * Sections come from one registry, RebDebuggerSidebar.addSection, so a later
 * change adds its own sections without rewriting these. Only rows in view are
 * mounted, a closed sidebar runs no timers and makes no requests, and every
 * captured value reaches the DOM as text.
 *
 * This file holds the section registry, the controller, the Pausing section
 * and every write of the native marker (data-debugger-native), which
 * tools/check-native-only-ui.mjs allows only here. Its parts load after it, in
 * this order: debugger_sidebar_records.js (what records and answers say, no
 * DOM), debugger_sidebar_dom.js (nodes, notes and the virtual list),
 * debugger_sidebar_threads.js, debugger_sidebar_watch.js,
 * debugger_sidebar_observations.js and debugger_sidebar_mount.js. Until the
 * mount file runs they only declare, so no file calls into one not yet loaded. */
// A read waits at least `poll`, and four times as long as the last read took,
// so a large store is never read back to back; a refresh() a section asks
// for waits at least `refreshGap` after the last read started. The stored-
// evidence window's first read may wait for its bundled backend to start
// (up to 15 seconds) and then scan 64 MiB, so it gets `storedDeadline`.
const DEBUGGER_SIDEBAR = Object.freeze({poll: 2000, slowest: 30000, deadline: 10000, storedDeadline: 45000, refreshGap: 1000, retry: 2000,
  page: 128, rows: 4096, stacks: 32, bridge: 2, threadRow: 28, groupRow: 24, observationRow: 44, overscan: 6, listHeight: 240});

const DEBUGGER_OBSERVATION_KINDS = Object.freeze({
  request_watch_match: {label: 'Request', filter: 'Requests'},
  listener_dispatch: {label: 'Listener', filter: 'Listeners'},
  timer_observation: {label: 'Timer', filter: 'Timers'},
  csp_violation: {label: 'CSP', filter: 'CSP'},
  exception_observation: {label: 'Exception', filter: 'Exceptions'},
  dom_mutation: {label: 'DOM', filter: 'DOM'}
});
const DEBUGGER_WORKER_KINDS = Object.freeze({dedicated_worker: 'Dedicated worker', shared_worker: 'Shared worker',
  service_worker: 'Service worker'});
const DEBUGGER_STACK_STATES = Object.freeze({captured: 'stack captured', no_script: 'no script on the stack',
  unsupported_thread: 'stack not recorded on this thread', not_retained_artifact_unavailable: 'stack not retained (Artifact off)',
  not_retained_budget: 'stack not retained (older build budget)'});
const DEBUGGER_ID = /^(0|[1-9][0-9]{0,19})$/;

// The registry is ready before the sidebar mounts: only command_palette.js and
// evidence_chips.js load before this file, so any later script can add sections
// whenever it evaluates.
const debuggerSidebarSections = new Map();
// The built-in ids, reserved once debugger_sidebar_mount.js has registered them.
const debuggerSidebarReserved = new Set();
let debuggerSidebarController = null;

function debuggerSidebarSection(section) {
  if (!section || typeof section !== 'object') throw new TypeError('A debugger sidebar section is an object');
  const {id, title, order, render, summary = null, release = null, collapsed = false, native = null} = section;
  if (typeof id !== 'string' || !/^[a-z][a-z0-9-]{0,31}$/.test(id)) throw new TypeError('Section id must be 1 to 32 lowercase letters, digits or dashes');
  if (typeof title !== 'string' || !title.trim() || title.length > 64) throw new TypeError('Section title must be 1 to 64 characters');
  if (!Number.isFinite(order)) throw new TypeError('Section order must be a finite number');
  if (typeof render !== 'function') throw new TypeError('Section render must be a function');
  if (summary !== null && typeof summary !== 'function') throw new TypeError('Section summary must be a function');
  if (release !== null && typeof release !== 'function') throw new TypeError('Section release must be a function');
  if (typeof collapsed !== 'boolean') throw new TypeError('Section collapsed must be true or false');
  // `pausing`: the section presents the pausing debugger get_native_debugger
  // reports, the only place the paused-state vocabulary belongs.
  if (native !== null && native !== 'pausing') throw new TypeError('Section native must be pausing when given');
  return Object.freeze({id, title, order, render, summary, release, collapsed, native});
}

globalThis.RebDebuggerSidebar = Object.freeze({
  // Adds a section, or replaces the one with the same id; returns its removal.
  addSection(section) {
    const entry = debuggerSidebarSection(section);
    if (debuggerSidebarReserved.has(entry.id)) throw new TypeError(`Section id ${entry.id} is a built-in section and cannot be replaced`);
    debuggerSidebarSections.set(entry.id, entry);
    debuggerSidebarController?.sectionsChanged();
    return () => {
      if (debuggerSidebarSections.get(entry.id) !== entry) return;
      debuggerSidebarSections.delete(entry.id);
      debuggerSidebarController?.sectionsChanged();
    };
  },
  open: () => debuggerSidebarController?.setOpen(true),
  close: () => debuggerSidebarController?.setOpen(false),
  isOpen: () => Boolean(debuggerSidebarController?.isOpen()),
  // Opens on one observation record (session_id, process_id, sequence_number,
  // type and frame_id): its kind is listed and its row selected once a read
  // holds it. Traffic's watched requests link here.
  showObservation: record => Boolean(debuggerSidebarController?.reveal(record)),
  // One is still being read. Its row takes the keyboard when it is there.
  revealing: () => Boolean(debuggerSidebarController?.revealing()),
  // The Sources tree scope, while the sidebar is open and a thread allows one.
  sourceScope: () => debuggerSidebarController?.sourceScope() ?? null
});

/* The controller. In a live window it reads get_native_debugger while open
 * and visible; the stored-evidence window (reb://) answers the same reads
 * from its store through the bundled backend, so it reads once and on
 * request; a window with no backend reads nothing. One read is in flight at
 * a time: a newer one, closing, leaving Sources or a replaced store aborts it. */
function createDebuggerSidebar({root, toggle, screen, hooks}) {
  root.replaceChildren();
  const head = debuggerNode('header', 'debugger-sidebar-head');
  const title = debuggerNode('h2', 'debugger-sidebar-title', 'Debugger');
  title.id = 'debugger-sidebar-title';
  const mode = debuggerNode('span', 'debugger-sidebar-mode', 'Observes, never pauses');
  mode.title = 'Native observation records only. Nothing here pauses, steps or reads a value.';
  // A narrow toolbar keeps the toggle in the More menu; focus goes to More then.
  const focusToggle = () => (toggle.closest('details:not([open])')?.querySelector('summary') ?? toggle).focus({preventScroll: true});
  const close = debuggerButton('×', 'debugger-sidebar-close', () => { setOpen(false); focusToggle(); });
  close.setAttribute('aria-label', 'Close debugger');
  close.title = 'Close debugger (Esc)';
  head.append(title, mode, close);
  // A dot and a word for the state, then the time of the last read. Only the
  // state is announced; the time changes every poll, and the interval, which
  // follows how long reads take, is in the tooltip.
  const status = debuggerNode('div', 'debugger-sidebar-status');
  const dot = debuggerNode('span', 'debugger-status-dot');
  dot.setAttribute('aria-hidden', 'true');
  const announced = debuggerNode('span', 'debugger-status-state');
  announced.setAttribute('role', 'status');
  announced.setAttribute('aria-live', 'polite');
  const when = debuggerNode('span', 'debugger-status-time');
  const again = debuggerButton('Read again', 'debugger-link debugger-status-again', () => read());
  status.append(dot, announced, when, again);
  const body = debuggerNode('div', 'debugger-sidebar-sections');
  root.append(head, status, body);
  root.setAttribute('aria-labelledby', title.id);

  let open = false, timer = 0, generation = 0, interval = DEBUGGER_SIDEBAR.poll, controller = null;
  // `renderTurn` lasts from a render until the next task, so a refresh() a
  // section queues from render (even as a promise) is ignored.
  let rendering = false, renderTurn = false, renderTurns = 0, lastStarted = 0, refreshQueued = false, stops = 0, readsStarted = 0;
  const mounted = new Map();
  const blankObservations = () => ({key: null, head: [], refused: 0, query: null, list: null, loadingOlder: false, olderError: null, olderController: null, olderCreated: null});
  const view = {
    // `readSerial` numbers the read whose answer `document` is; readsStarted()
    // counts reads begun, so an action can tell which reads followed it.
    status: 'loading', document: null, error: null, updatedAt: null, readSerial: 0, thread: null, kind: null, reveal: null,
    readsStarted: () => readsStarted,
    observations: blankObservations(),
    // Asks for a read soon. From a render, or the promises it queued, it does
    // nothing: a render follows a read. While a read is in flight it runs one
    // more read after that one; otherwise it reads once `refreshGap` has
    // passed since the last read started. So no section reads back to back.
    refresh() {
      if (rendering || renderTurn || !open) return;
      if (controller) { refreshQueued = true; return; }
      const wait = lastStarted + DEBUGGER_SIDEBAR.refreshGap - Date.now();
      if (wait <= 0) { read(); return; }
      clearTimeout(timer);
      timer = setTimeout(read, wait);
    },
    // Paints the sections again from what was last read, without a read.
    repaint: () => render(),
    selectThread(thread) {
      view.reveal = null;
      view.thread = thread && view.thread?.key === thread.key ? null : thread;
      hooks.refreshTree?.();
      read();
    },
    setKind(kind) {
      view.reveal = null;
      view.kind = Object.hasOwn(DEBUGGER_OBSERVATION_KINDS, kind) ? kind : null;
      read();
    },
    older: () => readOlder(),
    showNewest() { view.reveal = null; dropList(); render(); read(); },
    // Once the researcher has a place (a selected row, or the list scrolled
    // from its top), the newest page becomes a kept list that later reads add
    // to; back at the top with nothing selected, the list follows the newest
    // page again; followNewest returns whether the rows changed, and with
    // `any` (a pane drawn again, with no place in it) drops any kept list.
    holdObservations() {
      const observations = view.observations;
      if (observations.list || !observations.query || observations.key !== observationKey()) return;
      observations.list = {records: [...observations.head], top: BigInt(observations.query.store_end), bottom: observations.query.next_before ?? null,
        refused: 0, pinned: null, dropped: 0, query: observations.query, followed: true};
    },
    followNewest(any = false) {
      const list = view.observations.list;
      if (!list || (!any && (!list.followed || list.pinned || list.dropped))) return false;
      // dropList also cancels a Show older read that would continue this list.
      dropList();
      return true;
    },
    // A read for the sidebar's own Watch action: now, or right after the read
    // in flight, never only at the next poll. Not for registered sections.
    readAfterAction() {
      if (!open || rendering) return;
      if (controller) refreshQueued = true;
      else read();
    },
    // The other sections registered as presenting the pausing debugger.
    nativeSections: () => sections().filter(section => section.native === 'pausing' && section.id !== 'pausing').map(section => ({id: section.id, title: section.title})),
    hooks
  };

  const windowMode = () => hooks.mode();
  const visible = () => open && !screen.hidden && windowMode() !== 'none';
  function query(extra = {}) {
    const parameters = new URLSearchParams({limit: String(DEBUGGER_SIDEBAR.page)});
    if (view.kind) parameters.set('type', view.kind);
    if (view.thread?.kind === 'observed') {
      parameters.set('session_id', view.thread.session_id);
      parameters.set('process_id', String(view.thread.process_id));
      parameters.set('frame_id', view.thread.frame_id);
    }
    for (const [key, value] of Object.entries(extra)) parameters.set(key, value);
    return parameters;
  }
  const observationKey = () => `${view.kind ?? 'all'}|${view.thread?.kind === 'observed' ? view.thread.key : 'all'}`;

  // WebKit rejects a timed-out fetch with AbortError, so the deadline itself
  // says whether the limit was reached.
  async function fetchDocument(parameters, signal) {
    const limit = windowMode() === 'stored' ? DEBUGGER_SIDEBAR.storedDeadline : DEBUGGER_SIDEBAR.deadline;
    const deadline = AbortSignal.timeout(limit);
    let response;
    try {
      response = await hooks.fetch(`/api/native-debugger?${parameters}`,
        {cache: 'no-store', signal: typeof AbortSignal.any === 'function' ? AbortSignal.any([signal, deadline]) : signal});
    } catch (error) {
      if (deadline.aborted && !signal.aborted) throw new Error(`the backend did not answer within ${limit / 1000} seconds`);
      throw error;
    }
    const value = await response.json().catch(() => null);
    if (!response.ok) throw new Error(typeof value?.error === 'string' ? value.error : `the backend returned HTTP ${response.status}`);
    const problem = debuggerDocumentProblem(value);
    if (problem) { const error = new Error(problem); error.malformed = true; throw error; }
    return value;
  }
  const cursor = page => BigInt(page.next_before ?? 0);
  const valid = answer => answer.observations.filter(debuggerValidObservation);
  function dropList() {
    const observations = view.observations;
    observations.olderController?.abort();
    Object.assign(observations, {list: null, loadingOlder: false, olderError: null, olderController: null, olderCreated: null});
  }

  /* Without a kept list the rows are the newest page. A kept list (older
   * pages loaded, or the researcher's place held) stays: each read adds the
   * records written since, reading the span between the newest page and the
   * list (at most DEBUGGER_SIDEBAR.bridge more pages). A longer span leaves
   * the list as it is and names the bytes it lacks. Past DEBUGGER_SIDEBAR.rows
   * the oldest rows are dropped, and the list says how many. Nothing changes
   * until every read has answered, so a failed read leaves rows and notes as
   * they were. */
  async function applyHead(answer, signal) {
    const observations = view.observations, key = observationKey(), page = answer.observations_query;
    // A shorter store was cleared or replaced: its older pages, and any read
    // of them still running, belong to the evidence before it.
    const replaced = observations.query && BigInt(page.store_end) < BigInt(observations.query.store_end);
    if (replaced) view.reveal = null;
    if (observations.key !== key || replaced) { dropList(); Object.assign(observations, {key, head: [], refused: 0, query: null}); }
    const head = valid(answer), list = observations.list;
    let bridged = null;
    if (list && !list.pinned) {
      const added = [...head];
      let start = cursor(page), malformed = 0;
      for (let reads = 0; start > list.top && reads < DEBUGGER_SIDEBAR.bridge; reads += 1) {
        const more = await fetchDocument(query({before: String(start)}), signal);
        if (observations.key !== key || observations.list !== list) return;
        const records = valid(more);
        malformed += more.observations_malformed + more.observations.length - records.length;
        added.push(...records);
        start = cursor(more.observations_query);
      }
      bridged = {malformed, records: start <= list.top ? debuggerUnique([...added, ...list.records]) : null};
    }
    if (observations.key !== key || observations.list !== list) return;
    Object.assign(observations, {head, refused: answer.observations.length - head.length, query: page});
    if (!list) return;
    if (list.pinned) { list.pinned.to = BigInt(page.store_end); return; }
    list.refused += bridged.malformed;
    if (!bridged.records) { list.pinned = {from: list.top, to: BigInt(page.store_end)}; return; }
    const kept = bridged.records.slice(0, DEBUGGER_SIDEBAR.rows);
    if (kept.length < bridged.records.length) {
      list.dropped += bridged.records.length - kept.length;
      list.bottom = null;
    }
    list.records = kept;
    list.top = BigInt(page.store_end);
  }

  // Renders only after its answer: a section's refresh() can never re-enter
  // it synchronously. A window without a backend is stated by setOpen.
  async function read() {
    clearTimeout(timer);
    timer = 0;
    const kind = windowMode();
    if (!open || screen.hidden || kind === 'none') return;
    controller?.abort();
    const own = new AbortController();
    controller = own;
    const mine = ++generation, started = Date.now(), serial = ++readsStarted;
    lastStarted = started;
    try {
      const answer = await fetchDocument(query(), own.signal);
      if (mine !== generation) return;
      await applyHead(answer, own.signal);
      if (mine !== generation) return;
      view.document = answer;
      view.status = 'ready';
      view.error = null;
      view.updatedAt = new Date();
      view.readSerial = serial;
    } catch (error) {
      if (mine !== generation) return;
      view.status = error?.malformed ? 'malformed' : 'disconnected';
      view.error = String(error?.message ?? error);
    } finally {
      if (mine === generation) {
        controller = null;
        interval = Math.min(DEBUGGER_SIDEBAR.slowest, Math.max(DEBUGGER_SIDEBAR.poll, 4 * (Date.now() - started)));
        render();
        // The stored-evidence window holds a fixed store: no poll there, only
        // a refresh a section asked for while this read ran.
        const queued = refreshQueued;
        refreshQueued = false;
        if ((kind === 'live' || queued) && visible()) timer = setTimeout(read, queued ? DEBUGGER_SIDEBAR.refreshGap : interval);
      }
    }
  }

  // A Show older read that added no page leaves a list it made only for
  // itself as it found it: none, so the rows follow the newest page again.
  function revertOlder() {
    const observations = view.observations, base = observations.olderCreated;
    observations.olderCreated = null;
    if (base && observations.list === base && !base.pinned) observations.list = null;
  }

  async function readOlder() {
    const observations = view.observations, key = observations.key, list = observations.list;
    const before = list ? list.bottom : observations.query?.next_before ?? null;
    if (observations.loadingOlder || before === null || !visible()) return;
    // Asking for older pages keeps the rows: without a kept list, a copy of
    // the newest page becomes one now, so a read that answers meanwhile
    // bridges into it and the older page continues exactly these rows.
    const base = list ?? {records: [...observations.head], top: BigInt(observations.query.store_end), bottom: before, refused: 0, pinned: null, dropped: 0,
      query: observations.query};
    base.followed = false;
    observations.list = base;
    observations.olderCreated = list ? null : base;
    const own = new AbortController();
    observations.olderController = own;
    observations.loadingOlder = true;
    render();
    try {
      const answer = await fetchDocument(query({before: String(before)}), own.signal);
      if (observations.key !== key || observations.olderController !== own) return;
      // A list dropped or replaced while this read ran, or one that dropped
      // its oldest rows, is not continued by this page.
      if (observations.list !== base || base.bottom !== before) return;
      const records = valid(answer);
      const target = base;
      target.records = debuggerUnique([...target.records, ...records]);
      target.refused += answer.observations_malformed + answer.observations.length - records.length;
      target.bottom = answer.observations_query.next_before ?? null;
      target.query = answer.observations_query;
      observations.list = target;
      observations.olderError = null;
    } catch (error) {
      if (observations.olderController !== own) return;
      revertOlder();
      observations.olderError = String(error?.message ?? error);
    } finally {
      if (observations.olderController === own) {
        observations.olderCreated = null;
        observations.loadingOlder = false;
        observations.olderController = null;
        render();
      }
    }
  }

  function renderStatus() {
    const kind = windowMode(), stored = kind === 'stored', capturing = kind === 'live' && hooks.capturing();
    const time = view.updatedAt ? view.updatedAt.toLocaleTimeString() : null;
    const every = `every ${Math.round(interval / 1000)} seconds`;
    const text = {
      loading: stored ? 'Reading stored evidence…' : 'Reading…',
      unavailable: 'No backend serves this window',
      ready: stored ? 'Stored evidence' : capturing ? 'Live' : 'Not capturing',
      disconnected: stored ? `Not answered: ${view.error}` : time ? `Disconnected: ${view.error}` : `Cannot read: ${view.error}`,
      malformed: `Malformed answer: ${view.error}`
    }[view.status];
    if (announced.textContent !== text) announced.textContent = text;
    when.textContent = !time ? '' : view.status === 'ready' ? time : `last read ${time}`;
    when.hidden = !time;
    status.title = {
      loading: stored ? 'The bundled backend can take 15 seconds to start.' : '',
      unavailable: 'This window has no backend, so the debugger state cannot be read.',
      ready: stored ? `Read once at ${time}: nothing captures in this window.` : `Read at ${time}. Reads ${every} while open.`,
      disconnected: stored ? 'Read again asks the stored-evidence backend again.'
        : `${time ? `Showing what was read at ${time}. ` : ''}Reading again ${every}.`,
      malformed: `The answer was not used.${time ? ` Showing what was read at ${time}.` : ''}`
    }[view.status];
    again.hidden = !stored || view.status === 'loading';
    status.dataset.kind = view.status;
    status.dataset.mode = kind;
    status.dataset.capturing = String(capturing);
    root.dataset.state = view.status;
    // The head says what this debugger can do in this session: observe only,
    // or pause too once the session turned the experiment on.
    const pausing = view.document?.availability === 'available';
    mode.textContent = pausing ? 'Pausing debugger on' : 'Observes, never pauses';
    mode.title = pausing
      ? 'This session turned on the pausing debugger experiment. A document you allow can be stopped; pausing changes its timing and the page can detect it.'
      : 'Native observation records only. Nothing here pauses, steps or reads a value.';
    mode.dataset.pausing = String(pausing);
  }

  function sections() {
    return [...debuggerSidebarSections.values()].sort((left, right) => left.order - right.order || (left.id < right.id ? -1 : 1));
  }
  function release(entry) {
    try { entry.section.release?.(entry.body); } catch (error) { console.error('Debugger sidebar section release failed', error); }
  }
  // Mounts every registered section in order; only expanded ones render.
  function render() {
    if (!open || rendering) return;
    rendering = true;
    try {
      renderStatus();
      const wanted = sections();
      for (const [id, entry] of mounted) {
        if (!wanted.some(section => section.id === id && section === entry.section)) { release(entry); entry.details.remove(); mounted.delete(id); }
      }
      wanted.forEach((section, index) => {
        let entry = mounted.get(section.id);
        if (!entry) {
          const details = debuggerNode('details', 'debug-pane debugger-section');
          details.dataset.debuggerSection = section.id;
          if (section.native) details.dataset.debuggerNative = section.native;
          details.open = !section.collapsed;
          const summary = debuggerNode('summary');
          const name = debuggerNode('span', 'debugger-section-title', section.title);
          const count = debuggerNode('span', 'debugger-section-count');
          summary.append(name, count);
          const sectionBody = debuggerNode('div', 'debug-pane-body debugger-section-body');
          details.append(summary, sectionBody);
          entry = {section, details, body: sectionBody, count};
          details.addEventListener('toggle', () => { if (details.open) paintSection(entry); else release(entry); });
          mounted.set(section.id, entry);
        }
        if (body.children[index] !== entry.details) body.insertBefore(entry.details, body.children[index] ?? null);
        paintSection(entry);
      });
    } finally {
      rendering = false;
    }
    // Each render starts the turn again, so it ends after the last one.
    renderTurn = true;
    const turn = ++renderTurns;
    setTimeout(() => { if (turn === renderTurns) renderTurn = false; }, 0);
  }
  // A section's count and body fail apart: a throwing summary leaves the body.
  function paintSection(entry) {
    entry.details.dataset.stale = String(view.status !== 'ready' && view.document !== null);
    try {
      entry.count.textContent = entry.section.summary ? String(entry.section.summary(view) ?? '') : '';
    } catch (error) {
      console.error('Debugger sidebar section summary failed', error);
      entry.count.textContent = '';
    }
    if (!entry.details.open) return;
    try {
      entry.section.render(entry.body, view);
    } catch (error) {
      console.error('Debugger sidebar section failed', error);
      entry.body.replaceChildren(debuggerNode('p', 'debugger-note debugger-note-error', `This section failed to render: ${error?.message ?? error}`));
    }
  }

  function stop() {
    generation += 1;
    stops += 1;
    // Closing or leaving Sources is moving on: a pending showObservation ends.
    view.reveal = null;
    clearTimeout(timer);
    timer = 0;
    refreshQueued = false;
    controller?.abort();
    controller = null;
    revertOlder();
    view.observations.olderController?.abort();
    view.observations.olderController = null;
    view.observations.loadingOlder = false;
  }
  function setOpen(value) {
    if (open === value) return;
    open = value;
    root.hidden = !open;
    toggle.setAttribute('aria-expanded', String(open));
    toggle.setAttribute('aria-pressed', String(open));
    if (open) {
      hooks.closeDetails();
      hooks.syncLayout(true);
      view.status = windowMode() === 'none' ? 'unavailable' : view.document ? view.status : 'loading';
      render();
      read();
    } else {
      stop();
      for (const entry of mounted.values()) release(entry);
      hooks.syncLayout(false);
    }
    hooks.refreshTree?.();
  }

  toggle.addEventListener('click', () => {
    setOpen(!open);
    if (open) body.querySelector('summary')?.focus({preventScroll: true});
  });
  root.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || event.defaultPrevented) return;
    event.preventDefault();
    if (hooks.overlays()) setOpen(false);
    focusToggle();
  });
  // Leaving Sources aborts the read and stops polling; coming back resumes it.
  // The stored-evidence window, whose store does not change, reads again only
  // when leaving aborted its first read.
  if (typeof MutationObserver === 'function') {
    new MutationObserver(() => {
      if (screen.hidden) stop();
      else if (open && !timer && !controller && (windowMode() === 'live' || !view.document)) read();
    }).observe(screen, {attributes: true, attributeFilter: ['hidden']});
  }

  return {
    view,
    setOpen,
    isOpen: () => open,
    // Counts closes and departures from Sources, so work begun before one can tell.
    stops: () => stops,
    // An observed-frame scope that excludes the record is cleared; any other
    // thread scope does not filter Observations, so it stays.
    reveal(record) {
      if (!record || !Object.hasOwn(DEBUGGER_OBSERVATION_KINDS, record.type)) return false;
      const thread = view.thread;
      if (thread?.kind === 'observed' && !(thread.session_id === record.session_id &&
          String(thread.process_id) === String(record.process_id) && thread.frame_id === record.frame_id)) view.thread = null;
      view.kind = record.type;
      // Where focus was when asked: the record takes focus only if it is still there.
      view.reveal = {key: debuggerRecordKey(record), record, after: readsStarted, focus: document.activeElement};
      hooks.refreshTree?.();
      if (open) read(); else setOpen(true);
      return true;
    },
    revealing: () => Boolean(view.reveal),
    sectionsChanged: () => render(),
    sourceScope() {
      const thread = view.thread;
      if (!open || thread?.kind !== 'observed') return null;
      return {key: thread.key, label: `Frame ${thread.frame_id} of session ${thread.session_id}, selected in Debugger Threads: only its files are listed.`,
        empty: `No retained source carries frame ${thread.frame_id} of session ${thread.session_id}.`,
        includes: source => String(source.session_id) === String(thread.session_id) && String(source.frame_id) === String(thread.frame_id)};
    }
  };
}

// Pausing: one state, from the availability get_native_debugger reports. A
// section registered with native: 'pausing' either replaces this one (id
// pausing) or follows it, and then this statement names it; none is imitated.
function debuggerPausingSection() {
  return {
    id: 'pausing', title: 'Pausing', order: 40,
    summary: view => view.document?.availability ?? '',
    render(body, view) {
      const unread = debuggerUnread(view);
      if (unread) { delete body.dataset.signature; body.replaceChildren(unread); return; }
      const answer = view.document, available = answer.availability === 'available';
      const others = view.nativeSections();
      const titles = others.map(section => section.title);
      const names = titles.length > 1 ? `${titles.slice(0, -1).join(', ')} and ${titles.at(-1)}` : titles.join('');
      const where = others.length === 1 ? `the ${names} section` : `the ${names} sections`;
      const state = debuggerNode('p', 'debugger-note debugger-pausing-state');
      state.dataset.debuggerNative = 'availability';
      state.dataset.availability = answer.availability;
      // Off is the default: only a session started with the experiment has a
      // debugger peer, and a peer that does not answer is its own case.
      const off = answer.reason === 'browser_debugger_unsupported';
      state.append(debuggerNode('strong', '', available ? 'Available. ' : off ? 'Off. ' : 'Unavailable. '), available
        ? others.length ? `This session turned on the pausing debugger experiment; its controls are in ${where}.`
          : 'This session turned on the pausing debugger experiment, but this sidebar has no controls for it yet.'
        : `${off ? 'This session did not turn on the pausing debugger experiment' : 'The browser’s pausing debugger did not answer'}, so nothing is attached or paused.${others.length ? ` The controls in ${where} stay disabled.` : ''}`);
      const fields = debuggerNode('dl', 'debugger-fields');
      for (const [label, value] of [
        ...(available ? [] : [['Reason', answer.reason]]),
        ['Policy', answer.policy === 'approved' ? 'approved in SAFETY.md' : 'proposed, pending maintainer approval'],
        ['Experiment', `${answer.experiment_flag}, off by default`],
        ['Pause lease', `at most ${Math.round(answer.lease_limit_ms / 1000)} seconds`],
        ['Detectable', answer.detectable ? 'yes, a page can detect an active debugger' : 'no']
      ]) fields.append(debuggerNode('dt', '', label), debuggerNode('dd', '', value));
      debuggerReplace(body, [state, fields]);
    }
  };
}
