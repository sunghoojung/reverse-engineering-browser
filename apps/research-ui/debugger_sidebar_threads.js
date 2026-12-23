/* The Threads section, a part of the Sources debugger sidebar
 * (debugger_sidebar.js): Console documents, workers and observed frames from
 * the get_native_debugger document, their list view, and the section whose
 * selection scopes Observations and Sources to one observed frame. */

/* Threads: Console documents, workers whose requests the renderer recorded,
 * and the native frames observation records came from. It needs only the
 * get_native_debugger document, so it stands on its own wherever it mounts.
 * A row reads as one line: what the thread is (`label`), its identifiers
 * (`ids`) and its activity or state (`badge`); `tag` names a document's frame
 * kind. Every field is in full in the row's tooltip and the selected details. */
// Frame and context IDs run to 20 digits, which left no room for the name
// beside them. A row shows their end.
const debuggerShortId = id => { const text = String(id); return text.length > 8 ? `…${text.slice(-6)}` : text; };

function debuggerThreads(answer, {frameOrigin = () => null, consoleTarget = null} = {}) {
  const threads = answer?.threads ?? {frames: [], workers: [], observed: []};
  const armed = answer?.watch?.state === 'armed' ? answer.watch.armed?.target_id ?? null : null;
  const count = (value, one, many) => `${Number(value).toLocaleString('en-US')} ${value === 1 ? one : many}`;
  const documents = threads.frames.map(target => {
    const id = String(target.target_id), oop = target.out_of_process === true;
    const state = id === armed ? 'watch armed' : id === consoleTarget ? 'Console connected' : 'listed';
    return {key: `D:${id}`, kind: 'document', target_id: id, group: 'Console documents',
      title: target.frame === 'top' ? 'Top frame' : oop ? 'Out-of-process frame' : 'Child frame',
      origin: target.origin || '(no origin)', label: target.origin || '(no origin)', missing: !target.origin,
      tag: target.frame === 'top' ? 'top' : oop ? 'OOPIF' : 'child', ids: `doc ${id}`,
      badge: id === armed ? 'armed' : id === consoleTarget ? 'Console' : '', tone: id === armed ? 'ok' : 'accent',
      frame: `${target.frame} · document ${id}`,
      process: target.frame === 'top' ? 'process not listed'
        : oop ? 'own renderer (site isolation)' : target.out_of_process === false ? 'top renderer' : 'process undetermined',
      state};
  });
  const workers = threads.workers.map(worker => ({
    key: `W:${worker.session_id}:${worker.process_id}:${worker.context_id}`, kind: 'worker', group: 'Workers',
    session_id: worker.session_id, process_id: worker.process_id, context_id: worker.context_id,
    title: DEBUGGER_WORKER_KINDS[worker.kind] ?? 'Worker', origin: 'origin not recorded',
    label: DEBUGGER_WORKER_KINDS[worker.kind] ?? 'Worker', ids: `ctx ${debuggerShortId(worker.context_id)} P${worker.process_id}`,
    badge: `${Number(worker.requests).toLocaleString('en-US')} req`,
    frame: `context ${worker.context_id}`, process: `process ${worker.process_id}`, last: worker.last_sequence,
    state: count(worker.requests, 'request', 'requests')
  }));
  const observed = threads.observed.map(frame => {
    const origin = frameOrigin(frame.session_id, frame.frame_id);
    return {key: `F:${frame.session_id}:${frame.process_id}:${frame.frame_id}`, kind: 'observed', group: 'Observed frames',
      session_id: frame.session_id, process_id: frame.process_id, frame_id: frame.frame_id, kinds: frame.kinds ?? null,
      title: 'Observed frame', origin: origin ?? 'no retained document', missing: !origin, last: frame.last_sequence,
      label: origin ?? `frame ${frame.frame_id}`, ids: origin ? `F${debuggerShortId(frame.frame_id)} P${frame.process_id}` : `P${frame.process_id}`,
      badge: Number(frame.records).toLocaleString('en-US'),
      frame: `frame ${frame.frame_id} · session ${frame.session_id}`, process: `process ${frame.process_id}`,
      state: count(frame.records, 'record', 'records')};
  });
  return [documents, observed, workers];
}

function debuggerThreadFields(thread) {
  return [['Kind', thread.title], ['Origin', thread.origin], ['Frame', thread.frame], ['Process', thread.process],
    ['State', thread.state], ...(thread.last ? [['Last record', `#${thread.last}`]] : [])];
}

function createDebuggerThreadsView({id = 'debugger-threads', onSelect}) {
  const root = debuggerNode('div', 'debugger-threads');
  // A click or a key chooses a thread; a double-click is not a third toggle.
  const list = createDebuggerList({id, label: 'Threads', onChoose: (item, how) => { if (how !== 'dblclick') onSelect(item); }, render(row, item) {
    if (item.header) {
      row.append(debuggerNode('span', 'debugger-list-group-name', item.title), debuggerNode('span', 'debugger-list-count', item.count));
      return;
    }
    row.dataset.kind = item.kind;
    if (item.tag) row.append(debuggerNode('span', 'debugger-thread-tag', item.tag));
    const label = debuggerNode('span', 'debugger-row-main', item.label);
    if (item.missing) label.dataset.missing = 'true';
    const badge = debuggerNode('span', 'debugger-thread-badge', item.badge);
    if (item.badge && item.kind === 'document') badge.dataset.tone = item.tone;
    row.append(label, debuggerNode('span', 'debugger-thread-ids', item.ids), badge);
    row.title = debuggerThreadFields(item).map(([label, value]) => `${label}: ${value}`).join('\n');
  }});
  const empty = debuggerNode('p', 'debugger-note debugger-empty');
  root.append(list.box, empty);
  return {
    element: root,
    render(groups, selectedKey) {
      const items = [];
      for (const group of groups) {
        if (!group.length) continue;
        items.push({key: `group:${group[0].group}`, header: true, title: group[0].group, count: group.length.toLocaleString('en-US'), height: DEBUGGER_SIDEBAR.groupRow});
        for (const thread of group) items.push({...thread, height: DEBUGGER_SIDEBAR.threadRow, version: `${thread.state}|${thread.label}|${thread.badge}|${thread.last ?? ''}`});
      }
      list.box.hidden = !items.length;
      empty.hidden = Boolean(items.length);
      empty.textContent = 'No threads yet. Frames and workers appear as they record; documents once the Console connects.';
      list.set(items, {selectedKey});
    },
    release() { list.release(); }
  };
}

// Threads section: the Threads view, the selected thread in full, and one
// line for the Console's state and what the event index covered.
function debuggerThreadsSection() {
  let threadsView = null;
  return {
    id: 'threads', title: 'Threads', order: 10,
    summary: view => view.document ? (view.document.threads.frames.length + view.document.threads.workers.length + view.document.threads.observed.length).toLocaleString('en-US') : '',
    render(body, view) {
      const unread = debuggerUnread(view);
      if (unread) { threadsView?.release(); threadsView = null; body.replaceChildren(unread); return; }
      if (!threadsView || !body.contains(threadsView.element)) {
        threadsView = createDebuggerThreadsView({onSelect: thread => view.selectThread(thread)});
        body.replaceChildren(threadsView.element, debuggerNode('div', 'debugger-thread-notes'));
      }
      const live = view.hooks.consoleLive?.() ?? null;
      const groups = debuggerThreads(view.document, {frameOrigin: view.hooks.frameOrigin, consoleTarget: live?.target_id ?? null});
      threadsView.render(groups, view.thread?.key ?? null);
      const notes = [];
      // The selected thread's fields in full, as text the keyboard reaches.
      const thread = view.thread ? groups.flat().find(item => item.key === view.thread.key) ?? view.thread : null;
      if (thread) {
        const fields = debuggerNode('dl', 'debugger-fields debugger-thread-detail');
        fields.setAttribute('aria-label', 'Selected thread');
        for (const [label, value] of debuggerThreadFields(thread)) fields.append(debuggerNode('dt', '', label), debuggerNode('dd', '', value));
        notes.push(fields);
      }
      // What the selection scopes, in one line.
      if (thread?.kind === 'observed') {
        const scope = debuggerNode('p', 'debugger-note debugger-scope');
        scope.append(`Observations and Sources show frame ${thread.frame_id} only. `,
          debuggerButton('Show all', 'debugger-link', () => view.selectThread(thread)));
        notes.push(scope);
      } else if (thread?.kind === 'document') {
        notes.push(debuggerNote('Nothing is scoped: a Console document carries no native frame ID. Select its observed frame instead.'));
      } else if (thread?.kind === 'worker') {
        notes.push(debuggerNote('Nothing is scoped: workers record no observations, and their scripts carry frame 0.'));
      }
      const foot = debuggerNode('p', 'debugger-thread-foot');
      foot.append(debuggerNode('span', '', `Console ${view.document.threads.console}`));
      const coverage = view.document.threads.coverage;
      if (coverage && coverage.scope !== 'store') {
        foot.append(debuggerFlag(`Indexed ${debuggerBytes(coverage.scan_end)} of ${debuggerBytes(coverage.store_end)}`,
          'Workers and observed frames cover the event store\'s indexed part while its index catches up.', 'gap'));
      }
      notes.push(foot);
      debuggerReplace(body.querySelector(':scope > .debugger-thread-notes'), notes);
    },
    release() { threadsView?.release(); threadsView = null; }
  };
}
