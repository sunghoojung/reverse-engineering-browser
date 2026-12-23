/* The Observations section, a part of the Sources debugger sidebar
 * (debugger_sidebar.js): the newest records per kind and frame, older pages
 * on request, how much of the store they come from, a record's details with
 * its stack from get_request_stack, and its links into Sources and Traffic. */

// Observations: the newest records per kind, with their identities. A row
// opens its script position in Sources or its request in Traffic. The notes
// say how much of the store the rows come from: an empty list says that no
// record exists only when the whole store was read.
function debuggerObservationsSection() {
  // `shown` is what the list holds now; `revealKey` names the record whose
  // details come into view, again once its positions resolve; `opening` is the
  // one Traffic lookup in flight.
  let list = null, controls = null, detail = null, selected = null, detailTimer = 0, notice = null, revealKey = null, shown = [], opening = null;
  const stacks = new Map();
  // Read once per record; a failed read is tried again only after a pause.
  function resolution(view, record) {
    const key = debuggerRecordKey(record);
    let entry = stacks.get(key);
    const retry = entry?.retryAt && Date.now() >= entry.retryAt;
    if ((!entry || retry) && view.hooks.mode() !== 'none') {
      stacks.delete(key);
      entry = {status: 'loading'};
      stacks.set(key, entry);
      while (stacks.size > DEBUGGER_SIDEBAR.stacks) stacks.delete(stacks.keys().next().value);
      const parameters = new URLSearchParams({session_id: record.session_id, process_id: String(record.process_id), observation_sequence: record.sequence_number});
      const deadline = AbortSignal.timeout(DEBUGGER_SIDEBAR.deadline);
      entry.promise = view.hooks.fetch(`/api/request-stack?${parameters}`, {cache: 'no-store', signal: deadline})
        .then(async response => {
          const body = await response.json().catch(() => null);
          if (!response.ok) throw new Error(body?.error ?? `HTTP ${response.status}`);
          const ready = body?.status === 'recorded' && body.request?.sequence_number === record.sequence_number;
          Object.assign(entry, ready ? {status: 'ready', document: body} : {status: 'error', error: {
            outside_scan: 'This record is outside the scanned range of the event store, so it is unknown rather than missing.',
            not_recorded: 'The event store no longer holds this record.', malformed: 'The stored record is malformed.'
          }[body?.status] ?? 'The stored record no longer matches this row.'});
        })
        .catch(error => Object.assign(entry, {status: 'error', retryAt: Date.now() + DEBUGGER_SIDEBAR.retry,
          error: deadline.aborted ? 'the backend did not answer within 10 seconds' : String(error?.message ?? error)}))
        .finally(() => { if (selected?.key === key) paintDetail(view); });
    }
    return entry ?? {status: 'error', error: 'No backend serves this window.'};
  }
  function frameText(frame) {
    return typeof requestStackFrameText === 'function' ? requestStackFrameText(frame) : `script ${frame.script_id} @ ${frame.position}`;
  }
  // The position a row opens: its own frame, else the innermost resolved one.
  function target(entry) {
    if (entry?.status !== 'ready') return null;
    const site = entry.document.observation?.site;
    if (site?.resolution?.status === 'resolved') return site;
    return (entry.document.frames ?? []).find(frame => frame.resolution?.status === 'resolved' && frame.resolution.artifact_id) ?? null;
  }
  // A row the researcher chose is marked at once and brings its details into view.
  function choose(view, item, how) {
    if (!item) return;
    // Any other choice is the researcher moving on from a pending showObservation.
    if (how !== 'reveal') view.reveal = null;
    // A key that leaves the chosen row active (an arrow past the last row,
    // Home on the first) chooses nothing new and leaves the pane where it is.
    if (how === 'active' && selected?.key === item.key) return;
    if (selected?.key !== item.key) notice = null;
    if (opening && opening.key !== item.key) cancelOpening();
    selected = item;
    // A revealed row keeps its list, which takes focus, in view instead.
    revealKey = how === 'reveal' ? null : item.key;
    list?.set(shown, {selectedKey: item.key});
    holdPlace(view);
    paintDetail(view);
    if (how === 'Enter' || how === 'dblclick') openPrimary(view, item.record);
  }
  // A selection or a scrolled list keeps the rows; at the top with nothing
  // selected they follow the newest page.
  function holdPlace(view) {
    if (!list) return;
    if (selected || list.element.scrollTop > 0) view.holdObservations();
    else if (view.followNewest()) view.repaint();
  }
  function say(view, record, text) {
    notice = {key: debuggerRecordKey(record), text};
    paintDetail(view);
  }
  // Waits for the position when it is still resolving; a newer choice wins.
  function openPrimary(view, record) {
    if (record.type === 'request_watch_match' && record.request_id !== '0') { openRequest(view, record); return; }
    const entry = resolution(view, record), key = debuggerRecordKey(record);
    Promise.resolve(entry.promise).then(() => {
      if (selected?.key !== key) return;
      const frame = target(entry);
      if (frame) view.hooks.openSource(frame.resolution);
      else say(view, record, 'This record has no retained script position to open.');
    });
  }
  function cancelOpening() {
    opening?.controller.abort();
    opening = null;
  }
  // One lookup at a time: a newer click, choosing another record, the kind
  // filter, Show newest, closing the sidebar or leaving Sources cancels it,
  // and its link says it is working.
  function openRequest(view, record) {
    const key = debuggerRecordKey(record);
    opening?.controller.abort();
    const controller = new AbortController();
    opening = {key, controller};
    paintDetail(view);
    Promise.resolve(view.hooks.openRequest(record, controller.signal))
      .then(problem => { if (problem && !controller.signal.aborted && selected?.key === key) say(view, record, problem); },
        error => { if (!controller.signal.aborted && selected?.key === key) say(view, record, `The request was not opened: ${error?.message ?? error}.`); })
      .finally(() => { if (opening?.controller === controller) { opening = null; paintDetail(view); } });
  }
  function paintDetail(view) {
    if (!detail) return;
    if (!selected) { detail.hidden = true; detail.replaceChildren(); delete detail.dataset.signature; revealKey = null; return; }
    const record = selected.record, entry = resolution(view, record);
    const listed = shown.some(item => item.key === selected.key);
    // Repainting only on a change keeps focus on its buttons between polls.
    const signature = `${selected.key}|${entry.status}|${notice?.key === selected.key ? notice.text : ''}|${opening?.key === selected.key}|${listed}`;
    if (detail.dataset.signature !== signature || detail.hidden) {
      detail.dataset.signature = signature;
      detail.hidden = false;
      detail.replaceChildren(...detailNodes(view, record, entry, listed));
    }
    // Into view when chosen, and again once its positions resolve and its
    // actions appear; the actions row first when the detail is taller.
    if (revealKey === selected.key) {
      if (entry.status !== 'loading') revealKey = null;
      if (typeof detail.scrollIntoView === 'function') detail.scrollIntoView({block: 'nearest'});
      const actions = detail.querySelector('.debugger-detail-actions');
      if (actions && typeof actions.scrollIntoView === 'function') actions.scrollIntoView({block: 'nearest'});
    }
  }
  function detailNodes(view, record, entry, listed) {
    const heading = debuggerNode('div', 'debugger-detail-head');
    heading.append(debuggerNode('strong', '', debuggerObservationText(record)), debuggerButton('×', 'debugger-detail-close', () => {
      selected = null; notice = null; opening?.controller.abort(); paintDetail(view); list?.set(shown, {selectedKey: null}); holdPlace(view); list?.focus();
    }));
    heading.lastChild.setAttribute('aria-label', 'Close record details');
    const fields = debuggerNode('dl', 'debugger-fields');
    const add = (label, value) => { fields.append(debuggerNode('dt', '', label), debuggerNode('dd', '', value)); };
    add('Operation', record.type);
    add('Category', debuggerCategory(record.type));
    const origin = debuggerOrigin(view.document, record);
    add('Time', origin === null ? `${debuggerTime(record.monotonic_time_ns)} (monotonic)`
      : `${debuggerRelativeTime(record.monotonic_time_ns, origin)} into session ${record.session_id} · ${debuggerTime(record.monotonic_time_ns)} (monotonic)`);
    add('Source', `renderer process ${record.process_id}, frame ${record.frame_id}`);
    add('Identity', `session ${record.session_id} · process ${record.process_id} · sequence ${record.sequence_number}`);
    if (record.parent_event_id !== '0') add('Parent', `sequence ${record.parent_event_id}`);
    if (record.request_id !== '0') add('Request', `request ${record.request_id}`);
    add('Stack', `${DEBUGGER_STACK_STATES[record.stack.state] ?? record.stack.state}${record.stack.total_depth ? `, ${record.stack.total_depth} ${record.stack.total_depth === 1 ? 'frame' : 'frames'}` : ''}`);
    const nodes = [heading, fields];
    if (!listed) nodes.push(debuggerNote('This record is no longer in the list above; its details stay until another row is chosen.', 'warning'));
    const actions = debuggerNode('div', 'debugger-detail-actions');
    if (record.type === 'request_watch_match' && record.request_id !== '0') {
      const busy = opening?.key === debuggerRecordKey(record);
      const link = debuggerButton(busy ? 'Opening request in Traffic…' : 'Open request in Traffic', 'secondary-button debugger-open-request', () => openRequest(view, record));
      if (busy) link.setAttribute('aria-busy', 'true');
      actions.append(link);
    }
    const frame = target(entry);
    if (notice?.key === selected.key) nodes.push(debuggerNote(notice.text, 'warning'));
    if (entry.status === 'loading') nodes.push(debuggerNote('Resolving positions from retained sources…'));
    else if (entry.status === 'error') nodes.push(debuggerNote(`Positions unavailable: ${entry.error}`, 'warning'));
    else {
      const site = entry.document.observation?.site;
      if (debuggerSite(record) && site && site.resolution?.status !== 'resolved') nodes.push(debuggerNote(`Its own frame (script ${site.script_id}) did not resolve: ${String(site.resolution?.reason ?? 'unresolved').replace(/_/g, ' ')}.`, 'warning'));
      if (frame) actions.prepend(debuggerButton(`Open ${frameText(frame)}`, 'secondary-button debugger-open-source', () => view.hooks.openSource(frame.resolution)));
      const frames = entry.document.frames ?? [];
      if (frames.length) {
        const stack = debuggerNode('ol', 'debugger-stack');
        stack.setAttribute('aria-label', 'Stack when the record was made, innermost first');
        for (const item of frames.slice(0, 64)) {
          const row = debuggerNode('li', 'debugger-stack-frame');
          if (item.resolution?.status === 'resolved' && item.resolution.artifact_id) row.append(debuggerButton(frameText(item), 'debugger-link', () => view.hooks.openSource(item.resolution)));
          else row.textContent = frameText(item);
          stack.append(row);
        }
        if (frames.length > 64) stack.append(debuggerNode('li', 'debugger-stack-frame debugger-off', `${frames.length - 64} more ${frames.length === 65 ? 'frame' : 'frames'}; the request Initiator tab lists every frame.`));
        nodes.push(stack);
      }
    }
    if (actions.children.length) nodes.splice(2, 0, actions);
    return nodes;
  }
  // The loaded pages when older ones were read, else the newest page.
  function rows(view) {
    const observations = view.observations;
    return (observations.list?.records ?? observations.head).slice(0, DEBUGGER_SIDEBAR.rows)
      .map(record => ({key: debuggerRecordKey(record), record, height: DEBUGGER_SIDEBAR.observationRow}));
  }
  // How much of the store the rows were read from. Only what the researcher
  // must know is said: that nothing was found where nothing exists, how much
  // was read when that is unknown, and why a read stopped short.
  function coverage(view, count, kind, scope, counted) {
    const observations = view.observations, query = observations.query, loaded = observations.list;
    const end = BigInt(query.store_end);
    const top = loaded ? loaded.top : end;
    const bottom = loaded ? loaded.bottom : query.next_before;
    const whole = bottom === null && !loaded?.pinned && !loaded?.dropped && (loaded ? true : query.scope === 'store');
    const read = top - (bottom === null ? 0n : BigInt(bottom));
    const where = loaded?.dropped ? `the newest records of ${debuggerBytes(end)}`
      : loaded?.pinned ? `${debuggerBytes(read)} of ${debuggerBytes(end)}, below the newest ${debuggerBytes(end - top)}`
        : `the newest ${debuggerBytes(read)} of ${debuggerBytes(end)}`;
    const budget = !whole && (loaded?.query ?? query).budget_exhausted;
    const why = budget ? ', where the read stopped at its 64 MiB budget' : '';
    if (!count) {
      if (whole) {
        return {note: view.kind || scope ? `No ${kind}${scope} in the event store.`
          : `No observation records in the event store.${view.hooks.mode() === 'live' ? ' Arm watch rules to record them.' : ''}`};
      }
      return {note: `No ${kind}${scope} in ${where}${why}. Older ones may exist.`};
    }
    // With the index's counts, the count and Show older records already say
    // that more exist; without them, or when a read ran out of budget, the
    // part read is named.
    if (whole || (counted && !budget)) return {};
    return {flag: debuggerFlag(`Read ${where}`, `${count.toLocaleString('en-US')} ${kind}${scope} from ${where} of the event store${why}. Show older records reads further.`, 'gap')};
  }
  // Records per kind from the event index: every observed frame's, or the
  // selected frame's. Null when the backend gives no counts; `partial` while
  // the index is still catching up with the store.
  function counts(view) {
    const threads = view.document?.threads, observed = threads?.observed ?? [];
    if (!threads || observed.some(frame => !frame.kinds || typeof frame.kinds !== 'object')) return null;
    const thread = view.thread?.kind === 'observed' ? view.thread : null;
    const frames = thread ? observed.filter(frame => frame.session_id === thread.session_id && String(frame.process_id) === String(thread.process_id) && frame.frame_id === thread.frame_id) : observed;
    const totals = {all: 0, partial: threads.coverage ? threads.coverage.scope !== 'store' : false};
    for (const frame of frames) {
      for (const [type, records] of Object.entries(frame.kinds)) {
        if (!Object.hasOwn(DEBUGGER_OBSERVATION_KINDS, type) || !Number.isSafeInteger(records)) continue;
        totals[type] = (totals[type] ?? 0) + records;
        totals.all += records;
      }
    }
    return totals;
  }
  const countText = (totals, kind) => totals ? `${(totals[kind ?? 'all'] ?? 0).toLocaleString('en-US')}${totals.partial ? '+' : ''}` : null;
  function build(view) {
    // A pane drawn again (reopened or expanded) starts at its top with no
    // selection, so it holds no place: no rows are kept from before.
    if (!selected) view.followNewest(true);
    const root = debuggerNode('div', 'debugger-observations');
    // One line of controls: the kind, the frame scope, and the read state.
    const bar = debuggerNode('div', 'debugger-observation-bar');
    const kinds = debuggerNode('select', 'debugger-select debugger-kind-select');
    kinds.setAttribute('aria-label', 'Observation kind');
    for (const [kind, text] of [[null, 'All kinds'], ...Object.entries(DEBUGGER_OBSERVATION_KINDS).map(([kind, value]) => [kind, value.filter])]) {
      const option = debuggerNode('option', '', text);
      option.value = kind ?? 'all';
      option.dataset.label = text;
      kinds.append(option);
    }
    kinds.addEventListener('change', () => { selected = null; cancelOpening(); view.setKind(kinds.value === 'all' ? null : kinds.value); });
    const scope = debuggerButton('', 'debugger-scope-chip', () => { if (view.thread?.kind === 'observed') view.selectThread(view.thread); });
    scope.hidden = true;
    const reading = debuggerNode('span', 'debugger-observation-state');
    bar.append(kinds, scope, reading);
    const notes = debuggerNode('div', 'debugger-observation-notes');
    // A list kept at older pages says what was written since and offers the newest.
    const pinned = debuggerNode('div', 'debugger-observation-pinned');
    const pinnedText = debuggerNote('', 'warning');
    pinned.append(pinnedText, debuggerButton('Show newest', 'secondary-button debugger-show-newest', () => {
      selected = null;
      cancelOpening();
      if (list) list.element.scrollTop = 0;
      view.showNewest();
    }));
    pinned.hidden = true;
    list = createDebuggerList({id: 'debugger-observations', label: 'Observation records, newest first',
      onActive: item => { clearTimeout(detailTimer); detailTimer = setTimeout(() => choose(view, item, 'active'), 120); },
      onChoose: (item, how) => { clearTimeout(detailTimer); choose(view, item, how); },
      render(row, item) {
        const record = item.record;
        row.dataset.kind = record.type;
        const head = debuggerNode('div', 'debugger-row-head');
        const enter = debuggerNode('kbd', 'debugger-row-enter', '↵ Open');
        enter.setAttribute('aria-hidden', 'true');
        head.append(debuggerNode('span', 'debugger-chip', DEBUGGER_OBSERVATION_KINDS[record.type].label), debuggerNode('span', 'debugger-row-main', debuggerObservationText(record)), enter);
        // Time and category, then the correlation identifiers, quieter and apart.
        const meta = debuggerNode('div', 'debugger-row-meta');
        const ids = `P${record.process_id} F${record.frame_id} #${record.sequence_number}${record.request_id !== '0' ? ` R${record.request_id}` : ''}`;
        meta.append(debuggerNode('span', 'debugger-row-time', debuggerRelativeTime(record.monotonic_time_ns, debuggerOrigin(view.document, record))),
          debuggerNode('span', 'debugger-row-category', debuggerCategory(record.type)), debuggerNode('span', 'debugger-row-ids', ` ${ids} `));
        row.title = `${debuggerObservationText(record)}\n${record.type} · ${debuggerCategory(record.type)}\nsession ${record.session_id} · process ${record.process_id} · frame ${record.frame_id} · sequence ${record.sequence_number}` +
          `${record.request_id !== '0' ? ` · request ${record.request_id}` : ''}\n${debuggerTime(record.monotonic_time_ns)} monotonic\nEnter opens its position in Sources${record.type === 'request_watch_match' ? ', or its request in Traffic' : ''}.`;
        row.append(head, meta);
      }});
    list.element.addEventListener('scroll', () => holdPlace(view), {passive: true});
    const more = debuggerButton('Show older records', 'debugger-link debugger-older', () => view.older());
    detail = debuggerNode('div', 'debugger-detail');
    detail.hidden = true;
    root.append(bar, notes, pinned, list.box, more, detail);
    controls = {root, kinds, scope, reading, notes, pinned, pinnedText, more};
  }
  return {
    id: 'observations', title: 'Observations', order: 30,
    summary: view => view.document ? countText(counts(view), view.kind) ?? rows(view).length.toLocaleString('en-US') : '',
    render(body, view) {
      const unread = debuggerUnread(view);
      if (unread) { list?.release(); list = null; controls = null; detail = null; body.replaceChildren(unread); return; }
      if (!controls || !body.contains(controls.root)) { build(view); body.replaceChildren(controls.root); }
      const answer = view.document, observations = view.observations, loaded = observations.list;
      const totals = counts(view);
      // The kind menu names each kind's records in scope; a poll changes only what changed.
      const wantedKind = view.kind ?? 'all';
      for (const option of controls.kinds.options) {
        const count = countText(totals, option.value === 'all' ? null : option.value);
        const text = count === null ? option.dataset.label : `${option.dataset.label} · ${count}`;
        if (option.textContent !== text) option.textContent = text;
        if (option.selected !== (option.value === wantedKind)) option.selected = option.value === wantedKind;
      }
      const frame = view.thread?.kind === 'observed' ? view.thread : null;
      controls.scope.hidden = !frame;
      if (frame) {
        const text = `Frame ${frame.frame_id} ×`;
        if (controls.scope.textContent !== text) controls.scope.textContent = text;
        controls.scope.setAttribute('aria-label', `Scoped to frame ${frame.frame_id} of session ${frame.session_id}. Show every frame`);
        controls.scope.title = `Only frame ${frame.frame_id}'s records are listed. Click to list every frame.`;
      }
      const current = Boolean(observations.query) && observations.key === `${view.kind ?? 'all'}|${view.thread?.kind === 'observed' ? view.thread.key : 'all'}`;
      // Until the new filter is read, the rows read before stay, named as what they are.
      const items = observations.query ? rows(view) : [];
      const readingText = !current && (!observations.query || view.status === 'ready' || view.status === 'loading') ? 'Reading…' : '';
      if (controls.reading.textContent !== readingText) controls.reading.textContent = readingText;
      // A record asked for by showObservation is chosen once a read made after
      // the ask holds it, older pages included; until then the list says so.
      const wanted = view.reveal;
      const asked = Boolean(wanted) && current && view.status === 'ready' && view.readSerial > wanted.after;
      const revealing = asked ? items.find(item => item.key === wanted.key) ?? null : null;
      if (revealing) view.reveal = null;
      const notes = [], flags = [];
      const scope = frame ? ` in frame ${frame.frame_id}` : '';
      const kind = view.kind ? DEBUGGER_OBSERVATION_KINDS[view.kind].filter.toLowerCase() : 'records';
      if (current) {
        const said = coverage(view, items.length, kind, scope, totals !== null);
        if (said.note) notes.push(debuggerNote(said.note, said.note.endsWith('may exist.') ? 'gap' : ''));
        if (said.flag) flags.push(said.flag);
      } else if (observations.query && view.status !== 'ready' && view.status !== 'loading') {
        const before = observations.query.type ? DEBUGGER_OBSERVATION_KINDS[observations.query.type].filter.toLowerCase() : 'records';
        const where = observations.query.thread ? ` in frame ${observations.query.thread.frame_id}` : '';
        notes.push(debuggerNote(`The ${kind}${scope} were not read. The rows below are the ${before}${where} read before.`, 'warning'));
      }
      if (asked && !revealing) {
        notes.push(debuggerNote(`Observation #${wanted.record.sequence_number} of renderer ${wanted.record.process_id} is not among these ${kind}. Show older records reads older ones, and it is chosen once read.`, 'warning'));
      }
      // Never hidden silently: each of these is a flag above the list.
      const malformed = answer.observations_malformed + observations.refused + (loaded?.refused ?? 0);
      if (malformed > 0) {
        flags.push(debuggerFlag(`${debuggerCount(malformed)} malformed, not shown`,
          `${debuggerCount(malformed)} ${malformed === 1 ? 'record' : 'records'} in these reads ${malformed === 1 ? 'was' : 'were'} malformed and ${malformed === 1 ? 'is' : 'are'} not shown.`));
      }
      for (const gap of answer.observation_budget_gaps.slice(0, 2)) {
        flags.push(debuggerFlag(`Renderer ${gap.process_id} capped (older build)`,
          `Renderer ${gap.process_id}, from an earlier build, reached its ${debuggerCount(1024)} observation records in frame ${gap.frame_id} (gap #${gap.sequence_number}); its later records were refused until the next capture.`, 'gap'));
      }
      if (answer.observation_budget_gaps.length > 2) {
        flags.push(debuggerFlag(`${debuggerCount(answer.observation_budget_gaps.length - 2)} more capped`, `Further renderers from earlier builds that reached their ${debuggerCount(1024)} observation records.`, 'gap'));
      }
      const gap = debuggerGapFlag(view);
      if (gap) flags.push(gap);
      if (observations.olderError) flags.push(debuggerFlag(`Older records not read: ${observations.olderError}`));
      if (current && loaded?.dropped) {
        flags.push(debuggerFlag(`${debuggerCount(loaded.dropped)} older ${loaded.dropped === 1 ? 'row' : 'rows'} dropped`,
          `The list keeps at most ${debuggerCount(DEBUGGER_SIDEBAR.rows)} records, so ${debuggerCount(loaded.dropped)} older ${loaded.dropped === 1 ? 'row was' : 'rows were'} dropped as newer ones arrived; get_events pages them.`));
      }
      if (flags.length) {
        const row = debuggerNode('div', 'debugger-flags');
        row.append(...flags);
        notes.unshift(row);
      }
      debuggerReplace(controls.notes, notes);
      controls.notes.hidden = !notes.length;
      const pin = current ? loaded?.pinned : null;
      controls.pinned.hidden = !pin;
      if (pin) {
        const text = `${debuggerBytes(pin.to - pin.from)} of newer records are not in this list.`;
        if (controls.pinnedText.textContent !== text) controls.pinnedText.textContent = text;
        controls.pinnedText.title = `Kept where you were: the ${debuggerBytes(pin.to - pin.from)} written since (bytes ${pin.from} to ${pin.to}) are more than ${DEBUGGER_SIDEBAR.bridge} reads.`;
      }
      list.box.hidden = !items.length;
      shown = items;
      list.set(items, {selectedKey: selected?.key ?? null});
      if (revealing) {
        // The chosen row in its list, then the list, which takes focus, at the
        // top of the pane; its details follow below it. Once they render, the
        // row itself is brought whole into view where the pane is short.
        list.scrollTo(revealing.key);
        choose(view, revealing, 'reveal');
        if (typeof list.element.scrollIntoView === 'function') list.element.scrollIntoView({block: 'start'});
        const row = list.row(revealing.key);
        if (row && typeof row.scrollIntoView === 'function') row.scrollIntoView({block: 'nearest'});
        // A control the researcher picked meanwhile (a file, Find, the Watch
        // form) keeps focus; the record is still chosen and in view.
        const active = document.activeElement;
        if (!active || active === document.body || active === wanted.focus) list.focus();
      }
      const end = loaded ? loaded.bottom : observations.query?.next_before ?? null;
      controls.more.hidden = !current || end === null || items.length >= DEBUGGER_SIDEBAR.rows;
      controls.more.disabled = observations.loadingOlder;
      controls.more.textContent = observations.loadingOlder ? 'Reading older records…' : 'Show older records';
      if (selected) {
        const kept = items.find(item => item.key === selected.key);
        if (kept) selected = kept;
      }
      // A selection or scroll carried into these rows (a Threads scope, say) holds them.
      if (current && (selected || list.element.scrollTop > 0)) view.holdObservations();
      paintDetail(view);
    },
    release() {
      clearTimeout(detailTimer); opening?.controller.abort(); opening = null;
      list?.release(); list = null; controls = null; detail = null; selected = null; notice = null; shown = []; revealKey = null;
    }
  };
}
