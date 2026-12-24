(() => {
  const root = document.querySelector('#native-console-panel');
  const element = name => document.querySelector(`#native-console-${name}`);
  const controls = Object.fromEntries(['url', 'start', 'stop', 'notice', 'target', 'refresh', 'clear', 'output', 'scroll', 'connection', 'form', 'source', 'run', 'interrupt', 'filter', 'level', 'mode', 'live-consent'].map(name => [name, element(name)]));
  const toggle = element('toggle');
  const encoder = new TextEncoder();
  const history = [];
  let historyIndex = null, draft = '';
  let session = null, available = false, pending = 0, disconnected = false, initialized = false, documentSource = 'disposable';
  let liveListing = null, liveAvailable = false, listingRunning = false, missing = '';
  let liveBinding = null, selectedBinding = null;
  controls.mode.value = 'disposable';
  const selectedDocument = () => !!controls.target.value && [...controls.target.options].some(option => option.value === controls.target.value && !option.disabled);
  let partialTargets = false, outputGeneration = 0;
  let queue = Promise.resolve(), generation = 0, pollRunning = false;
  let checking = false, submitting = false, commandNumber = 0, unread = 0;
  // A command waits for a page that is busy, then runs until it returns; Stop
  // ends either. `backgroundReads` are the running ones nobody typed.
  let commandsRunning = 0, backgroundReads = 0, stopping = false, stops = 0;
  // What the panel reads for itself, messages and completion, waits for a busy
  // page too, and gives way to what is asked for by hand. A free page answers
  // well within this time.
  const giveWayAfter = 250;
  let reading = null, yielded = null, asked = 0;
  const within = (promise, milliseconds) => {
    let timer;
    return Promise.race([promise, new Promise(done => { timer = setTimeout(done, milliseconds); })]).finally(() => clearTimeout(timer));
  };
  // A Console record names its length in 32 bits, so one command is at most
  // 4 GiB as UTF-8 JSON, its escapes included. Nothing else bounds a source.
  const recordLimit = 4294967295;
  const recordBytes = value => encoder.encode(JSON.stringify(value)).length;
  let sizedSource = '', sourceBytes = 0;
  const sourceSize = () => {
    const value = controls.source.value;
    if (value !== sizedSource) { sizedSource = value; sourceBytes = encoder.encode(value).length; }
    return sourceBytes;
  };
  const formatBytes = n => n < 1024 ? countText(n, 'byte') : n < 1048576 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / 1048576).toFixed(1)} MiB`;
  const numberId = value => typeof value === 'string' && /^[1-9][0-9]{0,19}$/.test(value) && BigInt(value) <= 18446744073709551615n;
  const documentStartActions = ['arm_document_start', 'add_document_start', 'remove_document_start', 'clear_document_start'];
  const validState = (value, version = 2) => value?.contract_version === version && ['ready', 'idle'].includes(value.state) &&
    (value.state === 'ready' ? numberId(value.session_id) : value.session_id === null);
  const types = ['undefined', 'null', 'boolean', 'number', 'string', 'bigint', 'symbol', 'function', 'object', 'promise', 'accessor'];
  const levels = ['debug', 'info', 'warning', 'error'];
  function notice(message, error = false) {
    controls.notice.textContent = message; controls.notice.title = message;
    controls.notice.dataset.kind = error ? 'error' : 'status'; controls.notice.hidden = !message;
  }
  function renderControls() {
    root.dataset.session = session ? 'ready' : 'idle';
    root.dataset.documentSource = documentSource;
    const busy = pending || submitting;
    const live = documentSource === 'live_capture';
    const status = checking ? 'checking' : disconnected ? 'disconnected' : busy ? 'working' : session ? 'connected' : initialized && !available && !live ? 'unavailable' : 'idle';
    const badge = element('badge'); badge.textContent = {checking: 'Checking', disconnected: 'Connection lost', working: 'Working', connected: 'Connected', unavailable: 'Unavailable', idle: 'Connect'}[status]; badge.dataset.state = status;
    controls.connection.querySelector('summary').setAttribute('aria-label', `Console connection: ${status}. Session settings`);
    controls.start.disabled = !!busy || checking || listingRunning || !!session || (live ? !liveAvailable || !selectedDocument() || selectedBinding !== liveBinding || !controls['live-consent'].checked : !available);
    controls.clear.disabled = !!busy;
    controls.stop.disabled = !!busy || !session; controls.refresh.disabled = !!busy || checking || !(session || live);
    controls.target.disabled = !!busy || !!(session && live) || !(session || live) || controls.target.options.length <= 1;
    controls.mode.disabled = !!busy || checking || !!session;
    controls.mode.value = live ? 'live_capture' : 'disposable';
    element('live-confirmation').hidden = !live;
    controls['live-consent'].disabled = !!busy || !!session || !selectedDocument();
    element('mode-title').textContent = live ? 'Selected live capture document' : 'Disposable browser session';
    element('mode-description').textContent = live ? 'Commands can change the captured page, cookies, and storage. This is not read-only evaluation. Disconnect stops this console connection, not the capture browser or work already scheduled by a command. Output stays in memory.' : 'Commands can change the selected page. Disconnect removes this disposable browser and profile. Output and history stay in memory only; clear output before sharing.';
    controls.url.disabled = !!busy || checking || !!session || live;
    element('check').hidden = !!session || (live ? liveAvailable : available); element('check').disabled = checking;
    // The next draft stays editable. Only explicit submission is serialized.
    controls.source.disabled = disconnected || !session || !selectedDocument();
    controls.run.disabled = !!busy || controls.source.disabled || !controls.source.value.trim();
    controls.run.textContent = submitting ? 'Running…' : 'Run';
    const commandRunning = commandsRunning > 0 && !!session;
    if (!commandRunning && document.activeElement === controls.interrupt) controls.source.focus();
    controls.run.hidden = commandRunning; controls.interrupt.hidden = !commandRunning;
    controls.interrupt.disabled = stopping; controls.interrupt.textContent = stopping ? 'Stopping…' : 'Stop';
    const liveNotice = 'These documents come from the live capture. Select one, explicitly authorize mutation, then connect. Commands can change that captured page. This console cannot set breakpoints, step, or inspect paused frames.';
    element('composer-status').textContent = commandRunning ? (stopping ? 'Stopping · changes already made stay' : commandsRunning > backgroundReads ? 'Running until it returns · Stop ends it · next draft stays editable' : 'The page is busy · a background read waits for it · Stop ends it') : submitting ? 'Running · next draft stays editable' : disconnected ? 'Connection lost · refresh documents to recover' : !session ? (live ? (controls.target.value ? 'Connect to evaluate in the selected live document' : 'Select a live capture document') : initialized && !available ? 'Not available in this window' : 'Connect a disposable browser to begin') : !controls.target.value ? 'Select the document to execute in' : `Document ${controls.target.value} · ${formatBytes(sourceSize())}`;
    const emptyTitle = element('empty-title'), emptyText = element('empty-text'), emptyAction = element('empty-action');
    emptyTitle.textContent = checking ? 'Checking native Console' : disconnected ? 'Connection interrupted' : !available && initialized && !live ? 'Native Console unavailable' : !session ? (live ? (controls.target.value ? 'Connect to the live capture' : 'Select a live capture document') : 'Connect a disposable browser') : !controls.target.value ? 'Choose an execution document' : 'Ready for your first command';
    emptyText.textContent = disconnected ? 'Your output and draft are preserved. Refresh the document list before continuing; commands are never retried.' : !available && initialized && !live ? missing || 'Its state could not be read. Captured evidence can be read without it.' : !session ? (live ? liveNotice : 'Enter an authorized page in Session settings. Commands run in a separate disposable profile.') : !controls.target.value ? 'Select a document above. If the page just opened or navigated, refresh the document list.' : 'Enter an expression below. Expand returned objects to inspect bounded native properties; getters remain unevaluated.';
    emptyAction.textContent = checking ? 'Checking…' : !session ? (live ? (controls.target.value ? 'Connect' : 'Select a document') : available ? 'Session settings' : 'Check availability') : !controls.target.value ? 'Refresh documents' : 'Focus command';
    const privacy = root.querySelector('.native-console-private');
    if (privacy) privacy.textContent = live ? 'Ephemeral · live capture' : 'Ephemeral · disposable profile';
    if (live && session && !selectedDocument()) {
      element('composer-status').textContent = 'Selected document unavailable · disconnect to authorize another';
      emptyTitle.textContent = 'Selected document unavailable';
      emptyText.textContent = 'The selected document changed or closed. Disconnect, select a current document, and authorize again. No replacement document is chosen automatically.';
      emptyAction.textContent = 'Disconnect';
    }
    emptyAction.disabled = checking || !!busy;
    documentStart.render();
    updateOutputState();
  }
  function updateOutputState() {
    const total = transcript.size(), visible = transcript.visible();
    element('empty').hidden = !!total;
    element('no-matches').hidden = !total || !!visible;
    element('output-count').textContent = `${visible === total ? '' : `${visible.toLocaleString('en-US')} / `}${countText(total, 'entry', 'entries')}`;
    element('latest').hidden = !total || atBottom();
    element('latest').textContent = unread ? `${unread} new · Latest ↓` : 'Latest output ↓';
  }
  function atBottom() { return controls.scroll.scrollHeight - controls.scroll.scrollTop - controls.scroll.clientHeight < 40; }
  // The transcript, the result rows and the document-start experiment are
  // parts, each made from `ctx` where its block stood:
  // createNativeConsoleTranscript (native_console_transcript.js),
  // createNativeConsoleResults (native_console_results.js) and
  // createNativeConsoleDocumentStart (native_console_document_start.js),
  // which load before this file. `ctx` reads, and where a part assigns one
  // writes, this closure's variables, and holds the constants and functions
  // the parts call. transcript, boundary, button and loneNote are read through
  // it only once they are made.
  const ctx = {
    get session() { return session; },
    get documentSource() { return documentSource; },
    get liveListing() { return liveListing; },
    get liveAvailable() { return liveAvailable; },
    get pending() { return pending; },
    get checking() { return checking; },
    get submitting() { return submitting; },
    get generation() { return generation; },
    get outputGeneration() { return outputGeneration; },
    get queue() { return queue; }, set queue(value) { queue = value; },
    get unread() { return unread; }, set unread(value) { unread = value; },
    get transcript() { return transcript; },
    get boundary() { return boundary; },
    get button() { return button; },
    get loneNote() { return loneNote; },
    root, element, controls, recordLimit, recordBytes, numberId, types, levels,
    notice, updateOutputState, atBottom, enqueue, runtime, appendCommandColors, saveSnippet
  };
  const transcript = createNativeConsoleTranscript(ctx);
  element('latest').addEventListener('click', () => transcript.latest());
  element('empty-action').addEventListener('click', () => {
    if (!session) {
      if (documentSource === 'live_capture') { if (selectedDocument()) { controls.connection.open = true; if (controls['live-consent'].checked) controls.start.click(); else controls['live-consent'].focus(); } else controls.target.focus(); }
      else if (!available) initialize(true);
      else { controls.connection.open = true; controls.url.focus(); }
    }
    else if (documentSource === 'live_capture' && !selectedDocument()) controls.stop.click();
    else if (!controls.target.value) controls.refresh.click();
    else controls.source.focus();
  });
  function clearTargets() {
    const option = document.createElement('option'); option.value = ''; option.textContent = 'Select a document';
    controls.target.replaceChildren(option); controls.target.title = 'Select a document';
  }
  function invalidateTargets() {
    if (documentSource === 'live_capture' && controls.target.value) targets({targets: [], truncated: false, binding_id: liveBinding});
    else clearTargets();
  }
  function captureState(value) {
    if (value.document_source === 'live_capture') {
      liveListing = value; liveAvailable = value.live_available === true && numberId(value.binding_id);
      liveBinding = numberId(value.binding_id) ? value.binding_id : null;
      if (session) {
        documentSource = 'live_capture';
        if (!selectedBinding) selectedBinding = liveBinding;
      }
    } else { liveListing = null; liveAvailable = false; }
    if (documentSource === 'live_capture') {
      targets(liveListing || {targets: [], truncated: false}, session && numberId(value.selected_target_id) ? value.selected_target_id : controls.target.value);
      if (!liveAvailable || value.busy === true) notice(value.message || 'Live capture binding unavailable. Restart the capture; no second browser was launched.', value.binding_state !== 'connecting' && value.busy !== true);
    }
  }
  controls.mode.addEventListener('change', () => {
    if (session || pending || checking) return;
    ++generation; completion.close(); clearTargets(); selectedBinding = null; controls['live-consent'].checked = false;
    documentSource = controls.mode.value === 'live_capture' ? 'live_capture' : 'disposable';
    if (documentSource === 'live_capture') targets(liveListing || {targets: [], truncated: false});
    else notice('Commands run in a separate disposable browser profile.');
    renderControls();
  });
  controls['live-consent'].addEventListener('change', renderControls);
  // The back end answered and refused, which a request that failed did not get.
  class Refusal extends Error {}
  const sentence = text => /[.!?]$/.test(text) ? text : `${text}.`;
  async function request(action, fields = {}, identity = session) {
    const response = await fetch('/api/native-console/actions', {
      method: 'POST', headers: {'Content-Type': 'application/json'}, cache: 'no-store',
      body: JSON.stringify({action, ...(['start', 'connect_live'].includes(action) ? {} : {session_id: identity}), ...fields})
    });
    const value = await response.json();
    if (!response.ok) throw new Refusal(typeof value.error === 'string' ? value.error : `Console returned ${response.status}`);
    if (!validState(value, documentStartActions.includes(action) ? 4 : 2) || value.state !== (action === 'stop' ? 'idle' : 'ready') ||
        !['start', 'stop', 'connect_live'].includes(action) && value.session_id !== identity) throw new TypeError('Malformed native console response');
    return value;
  }
  // Which session the back end holds. Null when that cannot be read.
  async function readState() {
    try {
      const response = await fetch('/api/native-console', {cache: 'no-store'});
      const value = await response.json();
      return response.ok && validState(value) && typeof value.available === 'boolean' ? value : null;
    } catch { return null; }
  }
  function sessionEnded(value, row, message) {
    ++generation; session = null; disconnected = false; completion.close(); controls['live-consent'].checked = false;
    if (documentSource !== 'live_capture') { documentSource = 'disposable'; clearTargets(); }
    available = value.available; captureState(value);
    boundary(row); notice(message, true); documentStart.reset();
  }
  // Most refusals change nothing: another window runs a command, the page is
  // held, a rule is not valid. Some come with the end of the session. The
  // status does not tell them apart and the back end's state does, so
  // `Connection lost` is only said when neither can be read.
  async function failed(error, identity, action, quiet, current) {
    const refusal = error instanceof Refusal, text = sentence(error.message);
    // What waits behind this read learns the same from its own answer.
    if (refusal && quiet && asked) return {status: 'gave_way', text};
    const state = refusal && identity ? await readState() : null;
    if (!current()) return null;
    if (refusal && (!identity || state?.session_id === identity)) {
      disconnected = false;
      if (action === 'runtime') return {status: 'refused', text};
      notice(text, true); return null;
    }
    if (state) {
      try {
        sessionEnded(state, 'This Console session ended. Nothing was retried.',
          `Console session ended. ${text}${state.live_available === false && state.message ? ` ${state.message}` : ''}`);
        return null;
      } catch { /* Its document listing is malformed, so nothing is known. */ }
    }
    invalidateTargets(); disconnected = true; notice(`${text} Commands are never retried automatically.`, true);
    return null;
  }
  // Stop belongs to the session it was clicked for, not to a document
  // selection, so a selection change while it waits never discards it. It
  // counts as pending from the click, so the badge reads Working rather than
  // Connected and nothing else queues behind it.
  function enqueue(action, fields, apply, {quiet = false, context = false} = {}) {
    const identity = session, target = controls.target.value, epoch = generation, stop = action === 'stop', stopped = stops;
    if (stop) { ++pending; renderControls(); }
    if (!quiet) ++asked;
    const free = quiet ? null : giveWay(identity);
    const execute = async () => {
      if (quiet && asked) return {status: 'gave_way', text: 'A command went first'};
      if (!quiet) --asked;
      let counted = stop;
      try {
        if (action === 'runtime' && !quiet && stopped !== stops) return {status: 'stopped', text: 'Stopped before it was sent; nothing ran'};
        if (stop && identity !== session) { notice('This Console session had already ended. Nothing was sent.'); return null; }
        if (!stop && (epoch !== generation || context && (!identity || identity !== session || target !== controls.target.value))) {
          if (!quiet) notice('Not sent: the document selection or session changed while this waited. Nothing ran.', true);
          return null;
        }
        if (!quiet && !stop) { ++pending; counted = true; renderControls(); }
        const value = await (action === 'runtime' ? running(() => request(action, fields, identity), quiet) : request(action, fields, identity));
        if (!stop && epoch !== generation) return null;
        disconnected = false; return apply ? apply(value) : value;
      } catch (error) {
        const current = () => stop ? identity === session : epoch === generation;
        const answer = current() ? await failed(error, identity, action, quiet, current) : null;
        renderControls(); return answer;
      } finally { if (counted) { --pending; renderControls(); } }
    };
    const result = queue.then(() => free).then(execute); queue = result.catch(() => {}); return result;
  }
  // Takes back the panel's own read that still waits for the page. The queue
  // waits for the answer, so this never ends the command that comes next.
  async function giveWay(identity) {
    const read = reading;
    if (!read) return;
    await within(read, giveWayAfter);
    if (read === reading) { yielded = read; await request('interrupt', {}, identity).catch(() => {}); }
  }
  // Stop shows at once for an explicit command, and for a background one
  // (completion, polling) only once it is slow, so routine requests never
  // flash it.
  async function running(send, quiet) {
    let shown = false;
    const show = () => { shown = true; ++commandsRunning; if (quiet) ++backgroundReads; renderControls(); };
    const slow = quiet ? setTimeout(show, 1000) : (show(), null);
    const sent = send(), read = quiet ? sent.catch(() => {}) : null;
    if (quiet) reading = read;
    try {
      const value = await sent;
      return quiet && read === yielded && value.status === 'stopped' ? {...value, status: 'gave_way'} : value;
    }
    finally {
      clearTimeout(slow);
      if (quiet) reading = null;
      if (shown) { if (quiet) --backgroundReads; if (!--commandsRunning) stopping = false; renderControls(); }
    }
  }
  // Bypasses the queue, which the running command holds. A command that still
  // waits in the queue is never sent.
  controls.interrupt.addEventListener('click', async () => {
    if (!session || stopping || !commandsRunning) return;
    stopping = true; ++stops; renderControls();
    try {
      const value = await request('interrupt', {}, session);
      if (value.command !== 'stopping') { stopping = false; notice('The command had already returned. Nothing was stopped.'); }
    } catch (error) { stopping = false; notice(`${error.message}. Stop was not retried.`, true); }
    renderControls();
  });
  function runtime(command, target = controls.target.value, quiet = false, identity = session, epoch = generation) {
    if (epoch !== generation) return Promise.resolve({status: 'error', text: 'This value belongs to an earlier document selection. Run a new command to inspect a current value.'});
    if (identity !== session) return Promise.resolve({status: 'error', text: 'This value belongs to a disconnected console session.'});
    if (!selectedDocument() || !target || target !== controls.target.value) return Promise.resolve({status: 'error', text: 'Select the original document to inspect this value.'});
    return enqueue('runtime', {target_id: target, command}, value => {
      if (!value.runtime) {
        if (value.status === 'stale_target') { boundary('Document changed. Disconnect and explicitly select the current document.'); invalidateTargets(); renderControls(); }
        return {status: value.status || 'error', text: value.text || 'Runtime response unavailable', request_id: value.request_id};
      }
      const result = value.runtime;
      if (!['ok', 'error', 'exception', 'pending', 'rejected'].includes(result.status)) throw new TypeError('Malformed runtime status');
      result.request_id = value.request_id;
      return result;
    }, {quiet, context: true});
  }
  function targets(value, selected = controls.target.value) {
    if (documentSource === 'live_capture') {
      liveBinding = numberId(value.binding_id) ? value.binding_id : null;
      if (selected && selectedBinding && selectedBinding !== liveBinding && !selected.startsWith('unavailable:')) {
        selected = `unavailable:${selectedBinding}:${selected}`;
        controls['live-consent'].checked = false;
      }
    }
    if (!Array.isArray(value.targets) || typeof value.truncated !== 'boolean' || value.targets.some(target =>
      !numberId(target.id) || typeof target.origin !== 'string' || typeof target.label !== 'string' || typeof target.url !== 'string' ||
      typeof target.main_frame !== 'boolean') || new Set(value.targets.map(target => target.id)).size !== value.targets.length) throw new TypeError('Malformed document listing');
    const invalid = documentSource === 'live_capture' && !!session && value.selected_target_id === null;
    document.dispatchEvent(new CustomEvent('reb:console-documents', {detail: value.targets.map(target => ({url: target.url, main_frame: target.main_frame}))}));
    clearTargets(); partialTargets = value.truncated;
    for (const target of value.targets) {
      const option = document.createElement('option'); option.value = target.id;
      option.textContent = `${target.label || `${target.main_frame ? 'top' : 'frame'} #${target.id}`} · ${target.origin}`;
      option.dataset.url = target.url;
      option.title = `${target.label} · ${target.url} · document ${target.id}`; controls.target.append(option);
    }
    if (!invalid && [...controls.target.options].some(option => option.value === selected)) controls.target.value = selected;
    else if (selected && documentSource === 'live_capture') {
      for (const option of [...controls.target.options]) if (option.value === selected) option.remove();
      const missing = document.createElement('option'); missing.value = selected; missing.disabled = true;
      missing.textContent = `Document ${selected} unavailable · select a current document`;
      controls.target.append(missing); controls.target.value = selected;
      controls['live-consent'].checked = false;
    }
    const liveNotice = 'These documents come from the live capture. Select one, explicitly authorize mutation, then connect. Commands can change that captured page. This console cannot set breakpoints, step, or inspect paused frames.';
    notice(documentSource === 'live_capture'
      ? (value.targets.length ? `${liveNotice}${partialTargets ? ' Document listing is partial.' : ''}` : 'No eligible documents yet. Open an HTTP or HTTPS page in the live capture.')
      : (value.targets.length ? `Select a document in the disposable browser.${partialTargets ? ' Document listing is partial.' : ''}` : 'No eligible documents yet. Open an HTTP or HTTPS page in the disposable browser, then refresh.'));
  }
  const {changedRow, boundary, button, loneNote, appendCode, copyValue, renderValue, unfinished, result, logs} = createNativeConsoleResults(ctx);

  const documentStart = createNativeConsoleDocumentStart(ctx);

  // A connected panel polls while it is hidden too: the renderer keeps a
  // bounded backlog for an owner that stops reading, and this one never does.
  async function poll() {
    if (pollRunning || !session || disconnected || !controls.target.value || pending) return;
    pollRunning = true;
    const epoch = outputGeneration, context = generation;
    try {
      for (let more = true; more && context === generation && epoch === outputGeneration;) {
        const value = await runtime({operation: 'poll'}, controls.target.value, true);
        if (value?.status !== 'ok') break;
        logs(value, epoch); more = value.more === true && value.messages.length > 0;
      }
    }
    catch (error) {
      if (context === generation) { invalidateTargets(); disconnected = true; notice(`${error.message}. Refresh documents to recover. Commands were not retried.`, true); renderControls(); }
    }
    finally { pollRunning = false; }
  }
  let listingTick = 0;
  async function refreshLiveDocuments(force = false) {
    if ((!force && root.hidden) || session || checking || pending || submitting || listingRunning) return;
    if (!force && ++listingTick % 4) return;
    const epoch = generation; listingRunning = true; renderControls();
    try {
      const response = await fetch('/api/native-console', {cache: 'no-store'});
      const value = await response.json();
      if (!response.ok || !validState(value) || session || epoch !== generation || pending) return;
      available = value.available; captureState(value); renderControls();
    } catch { /* The next availability check reports a hard failure. */ }
    finally { listingRunning = false; renderControls(); }
  }
  // The backend holds one Console session, which another window, an agent or
  // a lost binding can end. Its state read does no native exchange, so a
  // connected panel checks it rather than showing Connected for a session the
  // backend no longer has.
  let watchTick = 0, watching = false;
  async function watchSession(force = false) {
    if ((!force && root.hidden) || !session || disconnected || pending || submitting || checking || watching) return;
    if (!force && ++watchTick % 4) return;
    const identity = session, epoch = generation; watching = true;
    const execute = async () => {
      try {
        const value = await readState();
        if (!value || value.session_id === identity || identity !== session || epoch !== generation || pending || submitting) return;
        sessionEnded(value, 'This Console session ended outside this window: another window or agent disconnected it, or its browser or binding ended. Nothing was retried.',
          `Console session ended outside this window.${value.message ? ` ${value.message}` : ''}`);
      } catch { /* A failed read changes nothing; the next command reports its own failure. */ }
      finally { watching = false; renderControls(); }
    };
    const result = queue.then(execute); queue = result.catch(() => {}); return result;
  }
  setInterval(() => { poll(); refreshLiveDocuments(); watchSession(); documentStart.refresh(); }, 500);
  // Search covers every entry, rendered or not, and never changes one.
  function filter() { transcript.refilter(); updateOutputState(); }
  controls.filter.addEventListener('input', filter); controls.level.addEventListener('change', filter);
  function search() { element('filter-row').hidden = false; element('search').setAttribute('aria-expanded', 'true'); controls.filter.focus(); controls.filter.select(); }
  function closeSearch() { controls.filter.value = ''; controls.level.value = 'all'; filter(); element('filter-row').hidden = true; element('search').setAttribute('aria-expanded', 'false'); (controls.source.disabled ? element('search') : controls.source).focus(); }
  element('filter-close').addEventListener('click', closeSearch);
  element('search').addEventListener('click', search);
  controls.filter.addEventListener('keydown', event => { if (event.key === 'Escape') { event.preventDefault(); closeSearch(); } });
  element('timestamps').addEventListener('change', event => { root.dataset.timestamps = String(event.target.checked); });
  element('forget').addEventListener('click', () => { history.length = 0; historyIndex = null; draft = ''; notice('Command history forgotten.'); });
  async function initialize(force = false) {
    if (checking || initialized && !force) return;
    checking = true; renderControls();
    try {
      const response = await fetch('/api/native-console', {cache: 'no-store'}); const value = await response.json();
      if (!response.ok || !validState(value) || typeof value.available !== 'boolean') throw new TypeError('Native console unavailable');
      available = value.available; session = value.session_id; initialized = true;
      captureState(value);
      // The empty state below says what is missing, so the notice does not repeat it.
      missing = available ? '' : value.message || '';
      if (documentSource !== 'live_capture') notice('');
    } catch (error) { initialized = true; available = false; missing = ''; notice(`${error.message}. Use Check availability to try again.`, true); }
    checking = false; renderControls();
    if (!root.hidden && root.contains(document.activeElement) && controls.source.disabled) focusPrompt();
  }
  element('check').addEventListener('click', () => initialize(true));
  controls.start.addEventListener('click', () => {
    if (documentSource === 'live_capture') {
      const target = controls.target.value;
      if (!selectedDocument() || !liveAvailable || selectedBinding !== liveBinding || !controls['live-consent'].checked) return;
      enqueue('connect_live', {target_id: target, binding_id: liveBinding, confirm_live: true}, value => {
        ++generation; session = value.session_id; documentSource = 'live_capture'; targets(value);
        if ([...controls.target.options].some(option => option.value === target)) controls.target.value = target;
        controls.connection.open = false;
        boundary('Live capture document connected. This console cannot set breakpoints, step, or inspect paused frames.');
        documentStart.reset(); documentStart.refresh(true);
      });
      return;
    }
    if (!controls.url.reportValidity() || !controls.url.value.trim()) return;
    enqueue('start', {url: controls.url.value.trim(), document_start: documentStart.requested()}, value => {
      ++generation; session = value.session_id; documentSource = 'disposable'; targets(value); controls.connection.open = false;
      boundary(documentStart.requested()
        ? 'Disposable experiment connected with document-start scripts permitted. Nothing runs until you arm a rule.'
        : 'Disposable experiment connected. Select a document.');
      documentStart.reset(); documentStart.refresh(true);
    });
  });
  // Re-read the experiment after either outcome: a failed live Stop can leave
  // a set the browser never confirmed it cleared, and that must stay visible.
  controls.stop.addEventListener('click', () => enqueue('stop', {}, () => {
    ++generation; session = null; controls['live-consent'].checked = false;
    if (documentSource === 'live_capture') {
      boundary('Live capture evaluation disconnected. The capture browser stays open.');
      notice('These documents come from the live capture. Select one, explicitly authorize mutation, then connect. Commands can change that captured page. This console cannot set breakpoints, step, or inspect paused frames.');
    } else {
      documentSource = 'disposable'; clearTargets(); boundary('Experiment disconnected. Retained values released.'); notice('Disposable browser and profile removed.');
    }
    documentStart.reset();
  }).then(() => documentStart.refresh(true)));
  controls.refresh.addEventListener('click', () => !session ? refreshLiveDocuments(true) : enqueue('targets', {}, value => { ++generation; targets(value); controls.connection.open = false; boundary('Document listing refreshed. A missing live document requires disconnect and explicit reselection.'); }));
  controls.target.addEventListener('change', () => {
    selectedBinding = liveBinding;
    ++generation; completion.close(); controls['live-consent'].checked = false; renderControls(); controls.target.title = controls.target.selectedOptions[0]?.title || 'Select a document';
    if (controls.target.value) {
      boundary(`Context selected: ${controls.target.selectedOptions[0].textContent}`);
      notice(documentSource === 'live_capture' ? `These documents come from the live capture. Select one, explicitly authorize mutation, then connect. Commands can change that captured page. This console cannot set breakpoints, step, or inspect paused frames.${partialTargets ? ' Document listing is partial.' : ''}` : (partialTargets ? 'Document listing is partial.' : ''));
      if (session) controls.source.focus(); else controls.start.focus();
      poll();
    }
  });
  function appendCommandColors(container, source) { codeViewColor(container, source, {kind: 'javascript'}); }
  function syncInputMirror() {
    const mirror = element('highlight');
    mirror.style.width = `${controls.source.clientWidth}px`;
    mirror.style.height = `${controls.source.clientHeight}px`;
    mirror.scrollTop = controls.source.scrollTop; mirror.scrollLeft = controls.source.scrollLeft;
  }
  function colorInput() {
    const mirror = element('highlight');
    // Coloring costs work per keystroke, so a very long input is shown plain.
    const value = controls.source.value;
    mirror.replaceChildren(); if (value.length > 65536) mirror.append(document.createTextNode(value)); else appendCommandColors(mirror, value);
    // Preserve the last empty line's geometry and native textarea wrapping.
    mirror.append(document.createTextNode('\n')); syncInputMirror();
  }
  function sizeInput() {
    controls.source.style.height = '26px';
    controls.source.style.height = `${Math.min(108, Math.max(26, root.clientHeight - 170), Math.max(26, controls.source.scrollHeight))}px`;
    colorInput();
  }
  new ResizeObserver(() => { if (!root.hidden) sizeInput(); }).observe(root);
  const completion = createNativeConsoleCompletion(controls.source, element('highlight'), root, async query => {
    if (!session || disconnected || !controls.target.value) return null;
    const result = await runtime({operation: 'complete', path: query.path, prefix: query.prefix}, controls.target.value, true);
    if (result?.status !== 'ok' || !Array.isArray(result.items)) return null;
    return result.items.filter(item => typeof item.name === 'string' && /^[A-Za-z_$][\w$]*$/.test(item.name) && ['property', 'function'].includes(item.kind));
  });
  controls.source.addEventListener('scroll', syncInputMirror); new ResizeObserver(syncInputMirror).observe(controls.source);
  controls.source.addEventListener('input', () => { historyIndex = null; sizeInput(); renderControls(); });
  controls.clear.addEventListener('click', async () => {
    if (submitting || pending) return;
    // Clear invalidates delayed transcript replies, not the native execution
    // context. Queued/new explicit commands retain their document ownership.
    ++outputGeneration;
    transcript.clear(); updateOutputState();
    const connected = session;
    const reply = session && controls.target.value && !disconnected ? await runtime({operation: 'clear'}) : null;
    if (reply?.status === 'refused') notice(reply.text, true); else if (!disconnected && session === connected) notice('');
    renderControls();
  });
  const snippets = [];
  function saveSnippet(source) {
    if (!snippets.includes(source)) snippets.push(source);
    const select = element('snippets'); select.replaceChildren();
    snippets.forEach((text, index) => { const option = document.createElement('option'); option.value = index; option.textContent = text.split('\n')[0].slice(0, 64); select.append(option); });
    select.disabled = !snippets.length; notice('Snippet saved in this app session.');
  }
  element('load-snippet').addEventListener('click', () => { const source = snippets[Number(element('snippets').value)]; if (source != null) { controls.source.value = source; sizeInput(); renderControls(); controls.connection.open = false; controls.source.focus(); } });
  // Every command stays recallable, whole, until Forget history.
  function remember(source) {
    if (history.at(-1) !== source) history.push(source);
  }
  controls.form.addEventListener('submit', async event => {
    event.preventDefault(); if (submitting || pending || !session || disconnected || !selectedDocument()) return;
    const source = controls.source.value;
    if (!source.trim()) { notice('Enter JavaScript to run.', true); return; }
    if (recordBytes({operation: 'evaluate', source}) > recordLimit) { notice('A command can be at most 4 GiB, counting its JSON escapes. Nothing ran.', true); return; }
    const helper = source.trim().match(/^(copy|inspect|getEventListeners|monitorEvents|unmonitorEvents)\(([\s\S]*)\)\s*;?$/);
    if (helper && !helper[2].trim()) { notice('Enter an expression inside the console utility.', true); return; }
    submitting = true; renderControls();
    completion.close(); historyIndex = null; remember(source); notice(partialTargets ? 'Document listing is partial.' : '');
    const scope = {session, generation, command: ++commandNumber, target: controls.target.value, url: controls.target.selectedOptions[0]?.dataset.url || '', live: documentSource === 'live_capture'};
    controls.source.value = ''; sizeInput(); controls.source.focus();
    const commandRow = document.createElement('article'); commandRow.className = 'native-console-result native-console-command'; commandRow.dataset.level = 'result'; commandRow.dataset.commandId = scope.command; commandRow.dataset.commandNumber = scope.command; commandRow.dataset.consoleSession = scope.session; commandRow.dataset.consoleDocument = scope.target;
    const commandStatus = document.createElement('span'); commandStatus.className = 'native-console-command-status'; commandStatus.textContent = `#${scope.command} · Running`; commandStatus.setAttribute('role', 'status'); commandRow.append(commandStatus);
    const expression = document.createElement('pre'); expression.className = 'native-console-expression'; expression.append(document.createTextNode('> ')); appendCode(expression, source); commandRow.append(expression);
    transcript.add({node: commandRow});
    // Returned is not finished: a command can still wait in its own top-level
    // await, which can end long after this, or be left.
    scope.progress = status => {
      commandStatus.textContent = `#${scope.command} · ${{ok: 'Complete', left: 'Stopped waiting'}[status] ?? status[0].toUpperCase() + status.slice(1).replaceAll('_', ' ')}`;
      commandRow.dataset.level = ['ok', 'waiting', 'left'].includes(status) ? 'result' : 'error'; changedRow(commandRow);
    };
    try {
      const value = await runtime({operation: 'evaluate', source: helper ? helper[2] : source}, scope.target, false, scope.session, scope.generation);
      if (value) {
        scope.progress(unfinished(value.value, source) ? 'waiting' : value.status);
        commandRow.dataset.requestId = value.request_id || '';
        // Its messages come before its result, unless the page is busy again:
        // then the result does not wait for them.
        await within(poll(), 500);
        if (helper && value.status === 'ok') {
          const kind = helper[1];
          if (kind === 'copy' && value.value) await copyValue(value.value, scope);
          if (kind === 'inspect' && value.value?.location) {
            const detail = {...value.value.location, unavailable: false, live: documentSource === 'live_capture'}; document.dispatchEvent(new CustomEvent('reb-console-location', {detail}));
          }
          if (value.value?.handle && ['getEventListeners', 'monitorEvents', 'unmonitorEvents'].includes(kind)) {
            const reply = await runtime({operation: kind === 'getEventListeners' ? 'listeners' : kind === 'monitorEvents' ? 'monitor' : 'unmonitor', handle: value.value.handle}, scope.target, false, scope.session, scope.generation);
            if (reply?.properties) {
              const row = result(value, source, scope); const output = document.createElement('div'); output.className = 'native-console-properties';
              for (const property of reply.properties) { const item = document.createElement('div'); item.className = 'native-console-property'; item.append(document.createTextNode(property.name + ': ')); renderValue(item, property.value, scope); output.append(item); }
              row.append(output); changedRow(row);
            } else result({status: reply?.status || 'error', text: reply?.text || 'Utility unavailable'}, source, scope);
          } else { const row = result(value, source, scope); if (kind === 'inspect' && value.value?.handle) { const object = row.querySelector('.native-console-object'); if (object) object.open = true; } }
        } else result(value, source, scope);
      } else {
        commandStatus.textContent = `#${scope.command} · Outcome unavailable`;
        commandRow.dataset.level = 'error';
        const failure = document.createElement('p'); failure.className = 'native-console-command-failure'; failure.textContent = 'No confirmed result. The command may have changed page state. It was not retried.'; commandRow.append(failure);
      }
    } catch (error) {
      commandStatus.textContent = `#${scope.command} · Result unavailable`;
      commandRow.dataset.level = 'error'; notice(`${error.message}. The command was not retried.`, true);
    } finally { submitting = false; changedRow(commandRow); renderControls(); }
  });
  function incomplete(source) {
    const tokens = sourcePrettyTokens(source, 'javascript');
    const stack = [];
    for (const token of tokens) {
      if (token.kind !== 'operator') continue;
      for (const char of token.text) {
        if ('([{'.includes(char)) stack.push(char);
        else if (')]}'.includes(char) && stack.at(-1) === '([{'[')]}'.indexOf(char)]) stack.pop();
      }
    }
    return stack.length > 0;
  }
  controls.source.addEventListener('keydown', event => {
    if (event.isComposing) return;
    if (completion.keydown(event)) return;
    if (event.key === 'Enter' && !event.shiftKey) {
      if (!event.metaKey && !event.ctrlKey && incomplete(controls.source.value)) return;
      event.preventDefault(); controls.form.requestSubmit(); return;
    }
    if (event.shiftKey || event.metaKey || event.ctrlKey || event.altKey || !['ArrowUp', 'ArrowDown'].includes(event.key) || controls.source.selectionStart !== controls.source.selectionEnd) return;
    const caret = controls.source.selectionStart, source = controls.source.value;
    // History only takes over on the first/last visual line, including after
    // recall. Interior arrow presses remain normal textarea cursor movement.
    if (event.key === 'ArrowUp' && source.slice(0, caret).includes('\n') || event.key === 'ArrowDown' && source.slice(caret).includes('\n')) return;
    if (historyIndex === null && (event.key !== 'ArrowUp' || caret !== 0 && caret !== source.length)) return;
    if (!history.length) return;
    event.preventDefault();
    if (historyIndex === null) { draft = source; historyIndex = history.length; }
    historyIndex = Math.max(0, Math.min(history.length, historyIndex + (event.key === 'ArrowUp' ? -1 : 1)));
    controls.source.value = historyIndex === history.length ? draft : history[historyIndex];
    controls.source.setSelectionRange(controls.source.value.length, controls.source.value.length);
    if (historyIndex === history.length) historyIndex = null;
    sizeInput(); renderControls();
  });
  function positionConnection() {
    if (!controls.connection.open) return;
    const panel = root.getBoundingClientRect(), summary = controls.connection.querySelector('summary').getBoundingClientRect();
    const menu = controls.connection.querySelector('.native-console-connection-body');
    menu.style.maxHeight = `${Math.max(80, panel.bottom - summary.bottom - 10)}px`;
    menu.style.width = `${Math.min(350, panel.width - 16)}px`;
    menu.style.right = `${summary.right - panel.right + 8}px`;
  }
  controls.connection.addEventListener('toggle', positionConnection);
  new ResizeObserver(positionConnection).observe(root);
  function focusPrompt() {
    if (checking) { controls.connection.querySelector('summary').focus(); return; }
    // While the unavailable empty state is showing, it already explains the gap
    // and offers Check availability; covering it with the settings repeats both.
    // Transcript rows hide that state, and a live document needs the settings
    // to pick it, so those cases still open them.
    if (!session && !available && !liveAvailable && documentSource !== 'live_capture' && !element('empty').hidden) { element('empty-action').focus(); return; }
    if (!session || controls.target.disabled && controls.source.disabled) controls.connection.open = true;
    (session ? controls.source.disabled ? controls.target.disabled ? controls.refresh : controls.target : controls.source : documentSource === 'live_capture' ? (controls.target.value ? controls.start : controls.target) : available ? controls.url : element('check')).focus();
  }
  function setOpen(open) {
    root.hidden = !open; document.querySelector('#workspace').dataset.consoleOpen = String(open);
    toggle.setAttribute('aria-expanded', String(open)); toggle.setAttribute('aria-pressed', String(open));
    if (open) { sizeInput(); initialize(); transcript.layout(); focusPrompt(); poll(); }
    else { completion.close(); controls.connection.open = false; toggle.focus(); }
  }
  toggle.addEventListener('click', () => setOpen(root.hidden)); element('close').addEventListener('click', () => setOpen(false));
  document.addEventListener('pointerdown', event => { if (!controls.connection.contains(event.target)) controls.connection.open = false; });
  root.addEventListener('keydown', event => {
    if (event.key.toLowerCase() === 'f' && (event.metaKey || event.ctrlKey)) { event.preventDefault(); event.stopPropagation(); search(); }
    if (event.key === 'Escape' && controls.connection.open) { event.preventDefault(); event.stopPropagation(); controls.connection.open = false; controls.connection.querySelector('summary').focus(); }
  });
  document.addEventListener('keydown', event => {
    if (event.key.toLowerCase() === 'j' && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) { event.preventDefault(); setOpen(root.hidden); }
  });
  new MutationObserver(() => { if (!root.hidden) initialize(); }).observe(root, {attributes: true, attributeFilter: ['hidden']});
  // The debugger sidebar arms watch rules only through this connection: the
  // live capture document selected and confirmed here, through the same
  // queue, never retried (debugger_sidebar.js).
  globalThis.RebNativeConsole = Object.freeze({
    // Opens the Console on its connection settings, or focuses them when open.
    open() { if (root.hidden) setOpen(true); else focusPrompt(); },
    liveDocument() {
      if (!session || disconnected || documentSource !== 'live_capture' || !selectedDocument()) return null;
      return {session_id: session, target_id: controls.target.value, label: controls.target.selectedOptions[0]?.textContent ?? ''};
    },
    // keep also keeps the rules for later documents of this document's origin
    // and frame kind (protocol/native-debugger-observation-v1.md).
    watch(rules, keep = false) {
      if (!this.liveDocument()) return Promise.resolve({status: 'error', text: 'No live Console connection to a selected document'});
      return runtime(rules ? {operation: 'watch', rules, ...(keep ? {keep: true} : {})} : {operation: 'unwatch'});
    },
    // The command, or else the result, of one evaluation request, opened and
    // scrolled into view; null when the transcript no longer holds it.
    reveal(request, session_id, target_id) {
      const rows = transcript.find(row => row.dataset.requestId === request && row.dataset.consoleSession === session_id && row.dataset.consoleDocument === target_id);
      const entry = rows.find(entry => entry.node.matches('.native-console-command')) ?? rows[0];
      if (!entry) return null;
      if (root.hidden) setOpen(true);
      return transcript.reveal(entry);
    }
  });
  renderControls();
})();
