/* Flow workspace: the Flow screen's four linked panes. Graph (the session flow
 * graph), CFG (one Wasm function's basic blocks), Lineage (the selected
 * request's recorded predecessors) and Timeline (tracked calls in record
 * order) share one selection and one trail. Every pane keeps its own zoom and
 * scroll; changing pane or layout never changes the selection. Layout widths
 * come from CSS container queries in flow_workspace.css; this file reads the
 * result and decides which panes are shown. Nothing here reads captured
 * content beyond what the panes already show. */
const FLOW_PANES = ['graph', 'cfg', 'lineage', 'timeline'];
const FLOW_PANE_NAMES = {graph: 'Graph', cfg: 'CFG', lineage: 'Lineage', timeline: 'Timeline'};
const FLOW_WORKSPACE_STORAGE = 'origin-trace.flow-workspace.v1';
const FLOW_WORKSPACE_LIMITS = Object.freeze({history: 64, sessions: 16});
/* Pane sizes in CSS pixels: CFG and Lineage widths, the Timeline dock height. */
const FLOW_SIZE_BOUNDS = Object.freeze({cfg: [280, 1400], lineage: [280, 640], timeline: [120, 720]});
const FLOW_SIZE_DEFAULTS = Object.freeze({cfg: 460, lineage: 340, timeline: 280});
const FLOW_GRAPH_MIN = 320;
/* The height the CFG pane needs for its head, its samples and some blocks. */
const FLOW_CFG_MIN_HEIGHT = 320;
/* The selection, pane by pane: the request and its lineage step, and the
 * tracked call, function, site, sample and graph card picked under it. The
 * request is the app's, or null while it has no recorded link to the pick;
 * Lineage shows the app's either way. */
const FLOW_EMPTY_SELECTION = Object.freeze({request: null, call: null, fn: null, site: null, sample: null, step: null, graphKey: null});
/** Whether a function crumb or graph card names a Wasm function of a known module, which has a CFG. */
const isWasmFn = fn => Boolean(fn?.artifact_id) && String(fn.artifact_id) !== '0' && Number.isSafeInteger(fn.function_index);

/** Saved pane sizes and toggles per evidence session; a bounded local preference. */
function flowWorkspacePrefs(storage) {
  try {
    const value = JSON.parse(storage?.getItem?.(FLOW_WORKSPACE_STORAGE) ?? 'null');
    if (!isPlainObject(value) || value.version !== 1 || !isPlainObject(value.sessions)) return {version: 1, sessions: {}, last: null};
    return {version: 1, sessions: value.sessions, last: isPlainObject(value.last) ? value.last : null};
  } catch { return {version: 1, sessions: {}, last: null}; }
}
function flowWorkspaceSavePrefs(storage, prefs) {
  try { storage?.setItem?.(FLOW_WORKSPACE_STORAGE, JSON.stringify(prefs)); } catch { /* Preferences are optional, including in private native sessions. */ }
}
/** Sizes from a stored entry, each within its bound, else the default. */
function flowWorkspaceSizes(entry) {
  const sizes = {...FLOW_SIZE_DEFAULTS};
  for (const [name, [low, high]] of Object.entries(FLOW_SIZE_BOUNDS)) {
    const value = entry?.sizes?.[name];
    if (typeof value === 'number' && Number.isFinite(value) && value >= low && value <= high) sizes[name] = Math.round(value);
  }
  return sizes;
}
/** The split's panes from a stored entry. The CFG is among them only when the
 * researcher put it there (`cfgKept`): one that opened for a pick has nothing
 * to show in the next session, and an older entry does not say which it was. */
function flowWorkspacePanes(entry) {
  const panes = {cfg: entry?.cfgKept === true, lineage: true, timeline: true};
  for (const name of ['lineage', 'timeline']) if (typeof entry?.panes?.[name] === 'boolean') panes[name] = entry.panes[name];
  return panes;
}

/** Trail crumbs, outermost first. Each names the pane that explains it. */
function flowTrailCrumbs(selection) {
  const crumbs = [];
  if (selection.request) crumbs.push({kind: 'request', pane: 'lineage', label: selection.request.label});
  if (selection.call) crumbs.push({kind: 'call', pane: 'timeline', label: selection.call.label});
  if (selection.fn) crumbs.push({kind: 'fn', pane: isWasmFn(selection.fn) ? 'cfg' : 'graph', label: selection.fn.label});
  if (selection.site) crumbs.push({kind: 'site', pane: 'cfg', label: selection.site.label});
  if (selection.sample) crumbs.push({kind: 'sample', pane: 'timeline', label: selection.sample.label});
  return crumbs;
}
const flowSelectionKey = selection => JSON.stringify([selection.request?.id ?? null, selection.call?.key ?? null, selection.fn?.key ?? null, selection.site?.offset ?? null, selection.sample?.key ?? null, selection.step ?? null, selection.graphKey ?? null]);

/**
 * Builds the workspace on `root` (the Flow screen) and its Graph pane, the
 * flow graph panel; `openFrame(node)` and `graphAvailable()` are that
 * panel's `open` and `available`. The app's callbacks: `getRequest()` the
 * request it shows, `selectRequest(id)`, `findRendererRequest(process,
 * request)` the captured row a renderer request names, `selectTraceRow(model)`
 * and `focusTraceRow()` in Lineage, and `openSource({artifact_id, offset})`.
 * Every setter the workspace calls, on the app, a pane or the graph, is
 * silent: only the researcher's own picks come back as callbacks.
 */
function createFlowWorkspace({root, openFrame, graphAvailable, storage = null, getRequest, selectRequest, findRendererRequest, selectTraceRow, focusTraceRow, openSource}) {
  const doc = document;
  const $ = selector => root.querySelector(selector);
  const graph = createFlowGraphPanel({
    host: $('#flow-graph-host'), open: openFrame, available: graphAvailable,
    onSelect: (info, {cause}) => graphPicked(info, {cause}),
    onFollow: info => graphPicked(info, {followed: true}),
    hostKeys: flowWorkspaceKey
  });

  const body = $('#flow-body');
  const panes = Object.fromEntries(FLOW_PANES.map(name => [name, $(`#flow-pane-${name}`)]));
  const tabs = $('#flow-tabs'), trail = $('#flow-trail'), related = $('#flow-related');
  const backButton = $('#flow-back'), forwardButton = $('#flow-forward'), splitButton = $('#flow-split');
  const toggles = {cfg: $('#flow-toggle-cfg'), lineage: $('#flow-toggle-lineage'), timeline: $('#flow-toggle-timeline')};
  const togglesGroup = $('#flow-pane-toggles');
  const sideTabs = {lineage: $('#flow-tab-lineage-list'), details: $('#flow-tab-lineage-details'), cfg: $('#flow-tab-lineage-cfg')};
  const lineagePanels = {lineage: $('#flow-lineage-list'), details: $('#flow-lineage-details')};
  const cfgHost = $('#flow-cfg-host'), cfgEmpty = $('#flow-cfg-empty'), cfgSamples = $('#flow-cfg-samples'), cfgMeta = $('#flow-cfg-meta'), cfgHead = $('#flow-cfg-head');
  const graphMeta = $('#flow-graph-meta'), requestMeta = $('#flow-request-meta'), requestTag = $('#flow-request-tag');
  const lineageSelected = $('#flow-lineage-selected');
  const timelineRoot = $('#flow-timeline'), timelineMeta = $('#flow-timeline-meta'), timelineSlot = $('#flow-timeline-process');
  const timelineRefresh = $('#flow-timeline-refresh'), timelineOpenButton = $('#flow-timeline-open');
  const status = $('#flow-status');

  // Layout state. `split` is what the split shows; focus mode and the narrow
  // single-pane layout leave it untouched, so returning restores it exactly.
  let session = null, visible = false, layout = 'wide', mode = 'split', focusPane = 'graph', active = 'graph', singlePane = null;
  // What one pane at a time opens on, set as Flow is entered: a request
  // chosen while a pane is shown never moves the tabs away from that pane.
  let entryPane = 'graph';
  // `cfgKept`: the researcher asked for the CFG in the split; without it the
  // pane opened for a pick, which is no choice to remember.
  let split = {cfg: false, lineage: true, timeline: true}, cfgUserHidden = false, cfgKept = false, sideTab = 'lineage', lineageTab = 'lineage', timelineOpen = false;
  // The pane that was active when focus mode opened, for Z to return to.
  let returnPane = 'graph';
  let sizes = {...FLOW_SIZE_DEFAULTS}, prefs = flowWorkspacePrefs(storage);
  // Selection, trail and history.
  let selection = {...FLOW_EMPTY_SELECTION};
  let history = [], cursor = -1, graphInfo = null, lineageModels = [];
  // Above zero while the workspace makes a change of its own: a pick that
  // changes several things, which is one trail entry, or a trail entry being
  // restored. A request revision the app makes meanwhile is that change's.
  let changing = 0;
  // The app's request revision this workspace has accounted for.
  let requestRevision = null;
  // Short feedback for a key that did nothing visible; it clears itself.
  let flashTimer = 0;
  const flash = text => {
    status.textContent = text; status.hidden = false;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => { status.textContent = ''; status.hidden = true; }, 4000);
  };

  // Timeline pane.
  const timeline = createFlowTimeline({
    root: timelineRoot,
    describeRequest: findRendererRequest,
    onSelect: info => timelinePicked(info),
    onFollow: info => { timelinePicked(info); follow(); },
    // A read can add samples to the picked site, so every pane that counts
    // them is drawn again.
    onUpdate: () => { renderTabs(); renderCfgSamples(); renderLineageSelected(); renderRelated(); },
    // An empty timeline is a strip; it opens when it has calls to draw.
    onState: () => applyLayout()
  });
  timelineSlot.replaceWith(timeline.processSelect);
  timelineRefresh.addEventListener('click', () => timeline.refresh());
  timelineOpenButton.addEventListener('click', () => { timelineOpen = !timelineOpen; applyLayout(); if (timelineOpen) focusPaneContent('timeline'); });
  // Every pick keeps only the crumbs that are recorded relationships of the
  // new item: a sample keeps its call, function and site; a call or a request
  // chip keeps the call it names; a card keeps its function and row. The app's
  // request is one of them only when it was started inside the picked call or
  // its recorded stack walks the picked card; with nothing picked it is the
  // whole trail.
  const noCrumbs = {call: null, fn: null, site: null, sample: null, graphKey: null};
  /** The request part of a pick: the app's request when `linked` says it is
   * recorded with what was picked, else none. */
  function requestPart(linked = () => true) {
    const shown = getRequest();
    const request = shown && linked(shown.renderer) ? requestCrumb(shown) : null;
    return request && request.id === selection.request?.id ? {request} : {request, step: null};
  }
  const sameRequest = (one, other) => Boolean(one && other) && String(one.process) === String(other.process) && String(one.request) === String(other.request);
  const startedIn = track => renderer => Boolean(track?.requests.some(item => sameRequest({process: track.process, request: item.request}, renderer)));
  const walks = info => renderer => sameRequest(info.on_request, renderer);
  function timelinePicked(info) {
    if (!info) {
      // The sample's function and site go with it, unless a graph card holds them.
      setSelection({call: null, sample: null, ...(selection.graphKey ? {} : {fn: null, site: null, ...requestPart()})});
      graph.setMark(null); renderCfgSamples(); renderLineageSelected(); return;
    }
    const callCrumb = info.track ? {key: `call:${info.track.key}`, label: `call #${info.track.invocation}`} : null;
    if (info.type === 'sample') {
      const sample = info.sample;
      const fn = fnFor(sample.artifact_id, sample.function_index);
      // The selected graph card stays only when it is the sample's function.
      const sameCard = graphInfo?.key && graphInfo.key === selection.graphKey && String(graphInfo.artifact_id) === String(sample.artifact_id) && graphInfo.function_index === sample.function_index;
      setSelection({...noCrumbs, ...requestPart(startedIn(info.track)), call: callCrumb, fn, site: {offset: sample.offset, kind: sample.kind, label: `${flowHex(sample.offset)} ${sample.kind}`}, sample: {key: info.key, label: `sample ${sample.ordinal}`},
        graphKey: sameCard ? selection.graphKey : null});
      graph.setMark({artifact_id: sample.artifact_id, function_index: sample.function_index, offset: sample.offset});
      showCfg(fn, sample.offset, {open: true});
    } else if (info.type === 'call') {
      setSelection({...noCrumbs, ...requestPart(startedIn(info.track)), call: callCrumb});
      graph.setMark(null);
    } else {
      // The chip's request is the request crumb now, in the same trail entry.
      const known = findRendererRequest(info.process, info.request.request);
      change(() => setSelection({...noCrumbs, call: callCrumb, ...(known ? requestPatch(showAppRequest(known.id), known.id) : requestPart(() => false))}));
      graph.setMark(null);
      if (!known) flash('This request is not in the captured request list, so Lineage cannot open it.');
    }
    renderCfgSamples(); renderLineageSelected(); renderRelated();
  }
  /** The trail crumb of the request the app shows. */
  const requestCrumb = request => (request ? {id: request.id, label: request.label, renderer: request.renderer?.request ?? null} : null);
  /** Asks the app to show a request, inside a change of the workspace's own
   * so the revision it makes is not an app pick, and returns the crumb of
   * the request the app now shows. */
  function showAppRequest(id) {
    selectRequest(id);
    return requestCrumb(getRequest());
  }
  /** The selection patch for the request the app shows, when it is the one
   * asked for; a new request drops the old one's lineage step. */
  function requestPatch(shown, wanted) {
    if (shown?.id !== wanted) return {};
    return shown.id === selection.request?.id ? {request: shown} : {request: shown, step: null};
  }
  /** A function crumb for a Wasm function, named from the graph when it knows. */
  function fnFor(artifactId, functionIndex) {
    const named = graphInfo && String(graphInfo.artifact_id) === String(artifactId) && graphInfo.function_index === functionIndex ? graphInfo.name : null;
    const name = named || cfg.names.get(`${artifactId}:${functionIndex}`) || null;
    if (name) cfg.names.set(`${artifactId}:${functionIndex}`, name);
    return {key: `wasm:${artifactId}:${functionIndex}`, artifact_id: String(artifactId), function_index: functionIndex, name, label: name || `func ${functionIndex}`};
  }

  // Graph pane.
  /** The site a Wasm card's chosen row names when its call site is a module
   * offset (`+0x2f`), else null. */
  function rowSite(row) {
    if (!/^\+0x[0-9a-f]+$/i.test(row?.site ?? '')) return null;
    return {offset: Number.parseInt(row.site.slice(3), 16), kind: row.op ?? 'site', label: `${row.site} ${row.op ?? ''}`.trim()};
  }
  /** What the graph selects, shown in the Related rail and the pane head. */
  function graphShown(info) {
    graphInfo = info ?? null;
    renderRelated(); renderTabs();
  }
  /** A setter's answer: the card it selected, else what the graph selects
   * now. A setter called before the graph is drawn answers null and is
   * reported with cause `host` once the graph lands. */
  const graphAnswer = info => info ?? graph.selection();
  /** A change of the graph's selection. Only the researcher's own (cause
   * `pick`) is a pick; what the graph selects for the host or puts back
   * (`host`, `replay`) is only shown. */
  function graphPicked(info, {followed = false, cause = 'pick'} = {}) {
    if (cause !== 'pick') { graphShown(info); return; }
    graphInfo = info ?? null;
    // A card replaces a picked sample, so the timeline lets go of it too.
    if (info && selection.sample) { timeline.clear(); graph.setMark(null); }
    // Clearing the card clears its own crumbs; a sample's stay.
    if (!info) {
      const rest = selection.graphKey ? {graphKey: null, fn: null, site: null} : {graphKey: null};
      setSelection({...rest, ...(selection.call || selection.sample ? {} : requestPart())});
      renderRelated();
      return;
    }
    if (info.kind === 'wasm' && isWasmFn(info)) {
      const fn = fnFor(info.artifact_id, info.function_index), site = rowSite(info.row);
      setSelection({...noCrumbs, ...requestPart(walks(info)), graphKey: info.key ?? null, fn, site});
      showCfg(fn, site?.offset ?? null, {open: true, wait: !followed});
      if (followed) reveal('cfg', {focus: true});
    } else {
      const fn = info.key ? {key: info.key, artifact_id: null, function_index: null, name: info.name ?? null, label: info.name || info.kind || 'card'} : null;
      setSelection({...noCrumbs, ...requestPart(walks(info)), graphKey: info.key ?? null, fn});
      if (followed && info.request) reveal('lineage', {focus: true});
    }
    renderRelated();
  }

  // Lineage pane.
  function lineagePicked(model) {
    // The step, the card its request lights and its call are one pick and
    // one trail entry.
    change(() => {
      // The step is the app's request's own, so a trail that had let go of
      // that request starts at it again.
      const held = requestPart(), restart = held.request?.id !== selection.request?.id;
      if (restart) { timeline.clear(); graph.setMark(null); }
      setSelection({...(restart ? noCrumbs : {}), ...held, step: model.key});
      const step = model.step;
      if (!step) return;
      // A renderer request record names the stack that made it; the
      // request's own browser records follow the selected request's stack.
      const own = getRequest();
      const rendererKey = step.operation === 'request_initiated' && step.request_id && step.request_id !== '0'
        ? {process: step.event.process_id, request: String(step.request_id)} : own?.renderer ?? null;
      // The graph reads the request's stack from the backend; the card it
      // lights joins this pick when it comes, unless another pick came first.
      if (rendererKey && step.category === 'network') {
        graph.highlightRequest(rendererKey).then(info => {
          if (selection.step !== model.key) return;
          change(() => { graphPicked(graphAnswer(info)); setSelection({...held, step: model.key}); }, {record: false});
          amendHistory();
          renderRelated();
        });
      }
      // A tracked call's start or settle record selects that call's track.
      const tracked = timeline.callAt(`${step.event.process_id}:${step.event.sequence_number}`);
      // A step that names neither a card nor a call is a detail of the
      // request and leaves the trail as it is.
      if (!tracked) return;
      if (selection.sample) graph.setMark(null);
      timeline.select(tracked.key, {silent: true});
      setSelection({...noCrumbs, call: {key: tracked.key, label: tracked.label}});
    });
    renderLineageSelected(); renderRelated();
  }
  function setLineageTab(name, {focus = false} = {}) {
    lineageTab = name === 'details' ? 'details' : 'lineage';
    applyLayout();
    if (focus) (lineageTab === 'details' ? sideTabs.details : sideTabs.lineage).focus({focusVisible: true});
  }
  function renderLineageSelected() {
    const chosen = timeline.selection();
    if (chosen?.type !== 'sample') { lineageSelected.hidden = true; lineageSelected.replaceChildren(); return; }
    const {sample, site} = chosen;
    const heading = flowElement('h3', '', 'Selected');
    heading.append(flowElement('span', 'flow-lineage-selected-site', ` · func ${sample.function_index} ${flowHex(sample.offset)} ${sample.kind}`));
    const line = flowElement('p', 'flow-lineage-selected-line', [chosen.count, ...flowSampleParts(chosen)].join(' · '));
    const nodes = [heading, line];
    if (sample.kind === 'br_table' && site.histogram.size) nodes.push(selectorHistogram(site, sample.selector));
    lineageSelected.replaceChildren(...nodes);
    lineageSelected.hidden = false;
  }
  /** Selector counts at one br_table site, as bars; the chosen value is marked. */
  function selectorHistogram(site, chosen) {
    const entries = [...site.histogram.entries()].sort((a, b) => a[0] - b[0]);
    const top = Math.max(1, ...entries.map(([, count]) => count));
    const list = flowElement('ol', 'flow-histogram');
    list.setAttribute('aria-label', `Selector counts at ${flowHex(site.offset)}: ${entries.map(([value, count]) => `${value} ×${count}`).join(', ')}`);
    for (const [value, count] of entries) {
      const item = flowElement('li', value === chosen ? 'flow-histogram-on' : '');
      const bar = flowElement('span', 'flow-histogram-bar'); bar.style.height = `${Math.max(3, Math.round(count / top * 44))}px`;
      item.append(flowElement('span', 'flow-histogram-count', String(count)), bar, flowElement('span', 'flow-histogram-value', String(value)));
      list.append(item);
    }
    return list;
  }

  // Selection and history.
  /** Every change is a trail entry in the pane the researcher is working in;
   * Back returns there. */
  function setSelection(patch, {record = true} = {}) {
    const before = flowSelectionKey(selection);
    selection = {...selection, ...patch};
    if (flowSelectionKey(selection) === before) return;
    renderTrail();
    if (record && !changing) pushHistory(active);
    renderTabs();
  }
  /** Runs one change of the workspace's own: a pick that changes several
   * things, recorded as one trail entry, or with `record: false` a restore. */
  function change(run, {record = true} = {}) {
    changing += 1;
    try { run(); } finally { changing -= 1; }
    if (record && !changing) pushHistory(active);
  }
  function snapshot(pane) { return {selection: {...selection}, pane, sample: timeline.selection()?.key ?? null, shown: getRequest()?.id ?? null}; }
  /** Folds what a pick learned after it was recorded into its trail entry. */
  function amendHistory() { if (history[cursor]) history[cursor] = snapshot(history[cursor].pane); }
  function pushHistory(pane) {
    const entry = snapshot(pane);
    const last = history[cursor];
    if (last && flowSelectionKey(last.selection) === flowSelectionKey(entry.selection) && last.pane === entry.pane) return;
    history = history.slice(0, cursor + 1);
    history.push(entry);
    if (history.length > FLOW_WORKSPACE_LIMITS.history) history.shift();
    cursor = history.length - 1;
    renderHistoryButtons();
  }
  function renderHistoryButtons() {
    backButton.disabled = cursor <= 0;
    forwardButton.disabled = cursor >= history.length - 1;
  }
  /** Restores one trail entry: its selection in every pane, then its pane. */
  function restore(entry) {
    change(() => {
      const target = entry.selection;
      // The app shows the request it showed then, whether or not the trail
      // held it. It keeps its own when it showed none or that request is no
      // longer listed. It made no new revision, so its next render is not a
      // pick and Forward stays.
      const wanted = entry.shown;
      const shown = (wanted ? showAppRequest(wanted) : requestCrumb(getRequest()))?.id ?? null;
      if (shown !== wanted) flash(!wanted ? 'No request was selected at this trail entry; Lineage still shows the current one.'
        : `This trail entry\u2019s request is no longer in the request list${shown === null ? '' : '; Lineage still shows the selected request'}.`);
      selection = {...target};
      const step = target.step && lineageModels.find(model => model.key === target.step);
      if (step) selectTraceRow(step);
      if (target.sample) timeline.select(target.sample.key);
      else if (target.call) timeline.select(target.call.key);
      else timeline.clear();
      if (isWasmFn(target.fn)) showCfg(target.fn, target.site?.offset ?? null);
      if (target.graphKey) graphShown(graphAnswer(graph.select(target.graphKey)));
      graph.setMark(target.sample && target.fn?.artifact_id ? {artifact_id: target.fn.artifact_id, function_index: target.fn.function_index, offset: target.site?.offset ?? null} : null);
      reveal(entry.pane, {focus: true, record: false});
    }, {record: false});
    renderTrail(); renderHistoryButtons(); renderCfgSamples(); renderLineageSelected(); renderRelated();
  }
  /** Walks the trail one entry back (-1) or forward (1). */
  function walk(direction) {
    const next = cursor + direction;
    if (next < 0 || next >= history.length) {
      flash(direction < 0 ? 'This is the start of the trail.' : 'This is the end of the trail.');
      return;
    }
    cursor = next;
    restore(history[cursor]);
  }
  const back = () => walk(-1), forward = () => walk(1);
  backButton.addEventListener('click', back);
  forwardButton.addEventListener('click', forward);

  function renderTrail() {
    const crumbs = flowTrailCrumbs(selection);
    if (!crumbs.length) { trail.replaceChildren(flowElement('span', 'flow-trail-empty', 'Select a request, card or sample')); return; }
    const nodes = [];
    crumbs.forEach((crumb, index) => {
      const last = index === crumbs.length - 1;
      const item = flowButton(`flow-crumb flow-crumb-${crumb.kind}`, crumb.label, `${crumb.label}: show it in ${FLOW_PANE_NAMES[crumb.pane]}`);
      item.title = `${crumb.label} · ${FLOW_PANE_NAMES[crumb.pane]}`;
      if (last) item.setAttribute('aria-current', 'true');
      item.addEventListener('click', () => jump(crumb));
      nodes.push(item);
      if (!last) nodes.push(flowElement('span', 'flow-crumb-separator', '›', {'aria-hidden': 'true'}));
    });
    trail.replaceChildren(...nodes);
    // The most specific crumb stays in view when the trail scrolls.
    trail.scrollLeft = trail.scrollWidth;
  }
  /** A crumb or Related entry jumps to its item in its pane. */
  function jump(crumb) {
    if (crumb.kind === 'site' || (crumb.kind === 'fn' && crumb.pane === 'cfg')) { if (selection.fn) showCfg(selection.fn, selection.site?.offset ?? null); }
    if (crumb.kind === 'fn' && crumb.pane === 'graph' && selection.fn?.key) graphShown(graphAnswer(graph.select(selection.fn.key)));
    if (crumb.kind === 'call' && selection.call) timeline.select(selection.call.key);
    if (crumb.kind === 'sample' && selection.sample) timeline.select(selection.sample.key);
    if (crumb.pane === 'timeline') timelineOpen = true;
    reveal(crumb.pane, {focus: true});
  }

  /** Enter: follow the selection into the pane that explains it. */
  function follow() {
    if (selection.sample || isWasmFn(selection.fn)) {
      if (selection.fn) showCfg(selection.fn, selection.site?.offset ?? null);
      reveal('cfg', {focus: true});
      return 'cfg';
    }
    if (selection.request) { reveal('lineage', {focus: true}); return 'lineage'; }
    flash('Nothing to follow yet: select a request, a Wasm card or a sample.');
    return null;
  }

  /** Opens the function a call_indirect sample entered, which is its handler.
   * The call it ran in stays on the trail, and Back returns to the sample. */
  function openCallee(sample) {
    const fn = fnFor(sample.artifact_id, sample.callee);
    change(() => {
      timeline.clear(); graph.setMark(null);
      setSelection({fn, site: null, sample: null, graphKey: null});
      showCfg(fn);
      reveal('cfg', {focus: true});
    });
    renderLineageSelected();
  }

  // Panes, modes and layout.
  function readLayout() {
    const value = getComputedStyle(body).getPropertyValue('--flow-layout').trim();
    return value === 'laptop' || value === 'compact' || value === 'wide' ? value : 'wide';
  }
  function mainPane() { return layout === 'compact' ? (singlePane ?? entryPane) : mode === 'focus' ? focusPane : null; }
  /** The panes this layout shows. */
  function shownPanes() {
    const main = mainPane();
    if (main) return new Set([main]);
    const shown = new Set(['graph']);
    if (layout === 'wide') {
      if (split.cfg) shown.add('cfg');
      if (split.lineage) shown.add('lineage');
    } else {
      const side = currentSideTab();
      if (side === 'cfg' || side === 'cfg-only') shown.add('cfg');
      if (side !== 'cfg-only' && side !== null) shown.add('lineage');
    }
    if (split.timeline) shown.add('timeline');
    return shown;
  }
  /** In the laptop split the CFG is a tab beside Lineage. */
  function currentSideTab() {
    if (!split.lineage && !split.cfg) return null;
    if (!split.lineage) return 'cfg-only';
    if (sideTab === 'cfg' && split.cfg) return 'cfg';
    return 'lineage';
  }
  function applyLayout() {
    layout = readLayout();
    const shown = shownPanes(), main = mainPane();
    const effectiveMode = layout === 'compact' ? 'single' : mode;
    body.dataset.mode = effectiveMode;
    body.dataset.layout = layout;
    body.dataset.cfg = split.cfg ? 'on' : 'off';
    body.dataset.lineage = split.lineage ? 'on' : 'off';
    body.dataset.timeline = split.timeline ? 'on' : 'off';
    const side = layout === 'laptop' && effectiveMode === 'split' ? currentSideTab() : null;
    if (side) body.dataset.sideTab = side; else delete body.dataset.sideTab;
    body.dataset.timelineOpen = String(effectiveMode !== 'split' || !timelineStrip());
    for (const name of FLOW_PANES) {
      const pane = panes[name];
      pane.dataset.shown = String(shown.has(name));
    }
    markActive(active);
    // Lineage and Details are tabs of one column; in the laptop split CFG joins them.
    const lineageSide = side === 'cfg' ? 'cfg' : lineageTab;
    for (const [name, tab] of Object.entries(sideTabs)) {
      const on = name === lineageSide;
      tab.setAttribute('aria-selected', String(on)); tab.tabIndex = on ? 0 : -1;
      if (name === 'cfg') tab.hidden = !(layout === 'laptop' && effectiveMode === 'split' && split.cfg);
    }
    for (const [name, panel] of Object.entries(lineagePanels)) panel.hidden = name !== lineageTab;
    // Sizes: the split's tracks, each within what the body can hold.
    applySizes();
    // Head controls: toggles in the split, Split view in focus, neither single.
    togglesGroup.hidden = effectiveMode !== 'split';
    splitButton.hidden = effectiveMode !== 'focus';
    for (const [name, toggle] of Object.entries(toggles)) toggle.setAttribute('aria-pressed', String(split[name]));
    timelineOpenButton.hidden = !(effectiveMode === 'split' && (layout === 'laptop' || (layout === 'wide' && timeline.empty())));
    timelineOpenButton.textContent = timelineOpen ? 'Close' : 'Open';
    timelineOpenButton.setAttribute('aria-expanded', String(timelineOpen));
    tabs.hidden = !main;
    renderTabs();
    related.hidden = effectiveMode !== 'focus';
    if (effectiveMode === 'focus') renderRelated();
    // The canvases resize with their panes; the graph also observes its own.
    graph.resize();
    ensureCfg();
  }
  /** Whether the split shows the timeline as its head alone: closed at
   * laptop width, and at wide width while it has nothing to draw and the
   * researcher has not opened it. */
  function timelineStrip() {
    if (layout === 'laptop') return !timelineOpen;
    return layout === 'wide' && !timelineOpen && timeline.empty();
  }
  function applySizes() {
    const width = body.clientWidth || 0, height = body.clientHeight || 0;
    const clamp = (name, value, high) => Math.max(FLOW_SIZE_BOUNDS[name][0], Math.min(FLOW_SIZE_BOUNDS[name][1], high, value));
    let lineage = split.lineage || split.cfg ? sizes.lineage : 0;
    let cfgWidth = layout === 'wide' && split.cfg ? sizes.cfg : 0;
    if (width) {
      if (layout === 'wide') {
        if (lineage) lineage = clamp('lineage', lineage, width - FLOW_GRAPH_MIN - (cfgWidth ? FLOW_SIZE_BOUNDS.cfg[0] : 0));
        if (cfgWidth) cfgWidth = clamp('cfg', cfgWidth, width - FLOW_GRAPH_MIN - (split.lineage ? lineage : 0));
        if (!split.lineage) lineage = 0;
      } else if (lineage) lineage = clamp('lineage', lineage, width - 360);
    }
    const dock = !split.timeline ? 0 : timelineStrip() ? 33 : height ? clamp('timeline', sizes.timeline, height - 160) : sizes.timeline;
    body.style.setProperty('--flow-cfg-track', `${cfgWidth}px`);
    body.style.setProperty('--flow-lineage-track', `${layout === 'wide' ? lineage : 0}px`);
    body.style.setProperty('--flow-side-track', `${layout === 'laptop' ? lineage : 0}px`);
    body.style.setProperty('--flow-dock-track', `${dock}px`);
  }
  function renderTabs() {
    // Lineage holds the app's request, whether or not the trail does.
    const main = mainPane(), shown = getRequest();
    const meta = {
      graph: graphInfo?.name || (session ? 'session' : ''),
      cfg: cfg.fn ? (cfg.fn.name || `func ${cfg.fn.function_index}`) : 'none',
      lineage: shown?.renderer ? `#${shown.renderer.request}` : shown ? 'request' : 'none',
      timeline: timeline.summary().split(/ · |, /)[0]
    };
    for (const tab of tabs.querySelectorAll('[role="tab"]')) {
      const name = tab.dataset.pane, on = name === main;
      tab.setAttribute('aria-selected', String(on)); tab.tabIndex = on ? 0 : -1;
      const label = tab.querySelector('.flow-tab-meta'); if (label) label.textContent = meta[name] ?? '';
    }
    graphMeta.textContent = graphInfo ? [graphInfo.name, graphInfo.kind].filter(Boolean).join(' · ') : '';
    timelineMeta.textContent = timelineMeta.title = timeline.summary();
  }
  /** In a short laptop split an open timeline leaves the CFG no height for its
   * blocks, so opening the CFG folds the timeline back to its strip. */
  function makeRoomForCfg() {
    const height = body.clientHeight;
    if (layout === 'laptop' && split.timeline && height && height - sizes.timeline < FLOW_CFG_MIN_HEIGHT) timelineOpen = false;
  }
  /** Makes a pane visible in the current layout, then optionally focuses it. */
  function reveal(name, {focus = false, record = true} = {}) {
    if (!FLOW_PANES.includes(name)) return false;
    const before = active;
    if (layout === 'compact') singlePane = name;
    else if (mode === 'focus') focusPane = name;
    else if (name !== 'graph') {
      // The split shows the pane, and in the laptop split its side tab.
      split[name] = true;
      if (name === 'cfg') cfgUserHidden = false;
      if (name === 'timeline') timelineOpen = true;
      else if (layout === 'laptop') sideTab = name;
      if (name === 'cfg') makeRoomForCfg();
    }
    active = name;
    applyLayout();
    if (focus) focusPaneContent(name);
    if (record && before !== name && !changing) pushHistory(name);
    return true;
  }
  /** Keyboard focus on the pane's working control, else the pane itself. */
  function focusPaneContent(name) {
    let done = false;
    if (name === 'graph') { graph.focus(); done = true; }
    else if (name === 'cfg' && cfg.view?.hasGraph()) { cfg.view.focus(); done = true; }
    else if (name === 'lineage') done = Boolean(focusTraceRow());
    else if (name === 'timeline') done = Boolean(timeline.focus());
    if (!done) panes[name].focus({preventScroll: true, focusVisible: true});
    // Focus never stays on the page itself.
    const focused = doc.activeElement;
    if ((!focused || focused === doc.body) && name !== 'graph') { focusPaneContent('graph'); return; }
    markActive(name);
  }
  /** The pane the keyboard or pointer works in; the split marks it. */
  function markActive(name) {
    active = name;
    for (const pane of FLOW_PANES) panes[pane].toggleAttribute('data-active', pane === name && body.dataset.mode === 'split');
  }
  /** Whether a pane can take focus in this layout: shown, and in the laptop
   * split not the closed timeline strip or the Lineage list behind the CFG tab. */
  function paneVisible(name) {
    if (!shownPanes().has(name)) return false;
    if (layout === 'compact' || mode !== 'split') return true;
    if (name === 'timeline') return !timelineStrip();
    return layout !== 'laptop' || name !== 'lineage' || currentSideTab() !== 'cfg';
  }
  function setMode(next, pane = active) {
    if (layout === 'compact') {
      flash('One pane at a time at this width; 1 to 4 switch panes.');
      return;
    }
    if (next === 'focus') {
      if (mode !== 'focus') returnPane = active;
      focusPane = FLOW_PANES.includes(pane) ? pane : 'graph';
      active = focusPane;
    }
    mode = next;
    applyLayout();
    // Back in the split, the pane focus mode showed may be one the split hides:
    // focus goes to the pane focused before focus mode, else the graph.
    focusPaneContent(mode === 'focus' ? focusPane : paneVisible(active) ? active : paneVisible(returnPane) ? returnPane : 'graph');
  }
  /** Opens a pane on its own, or returns to the split when it is the one shown. */
  const focusOrReturn = name => setMode(mode === 'focus' && focusPane === name ? 'split' : 'focus', name);
  function togglePane(name) {
    if (mode !== 'split' || layout === 'compact') { flash('Pane toggles change the split; press Z to return to it.'); return; }
    if (layout === 'laptop' && name === 'cfg' && split.cfg && currentSideTab() !== 'cfg') { sideTab = 'cfg'; cfgKept = true; savePrefs(); applyLayout(); return; }
    split[name] = !split[name];
    if (name === 'cfg') { cfgUserHidden = !split.cfg; cfgKept = split.cfg; if (split.cfg && layout === 'laptop') sideTab = 'cfg'; }
    if (name === 'lineage' && split.lineage && layout === 'laptop') sideTab = 'lineage';
    if (name === 'timeline' && split.timeline && layout === 'laptop') timelineOpen = false;
    if (!split[name] && active === name) active = 'graph';
    savePrefs();
    applyLayout();
    flash(`${FLOW_PANE_NAMES[name]} ${split[name] ? 'shown' : 'hidden'} in the split.`);
  }
  for (const [name, toggle] of Object.entries(toggles)) toggle.addEventListener('click', () => togglePane(name));
  splitButton.addEventListener('click', () => setMode('split'));
  function focusButton(name) {
    const element = flowButton('flow-focus-button', '', `Open ${FLOW_PANE_NAMES[name]} on its own`);
    element.dataset.focus = name; element.title = `Open ${FLOW_PANE_NAMES[name]} on its own, or return to the split (Z)`;
    element.append(flowIcon('M3 8V3h5M12 3h5v5M17 12v5h-5M8 17H3v-5'));
    element.addEventListener('click', () => focusOrReturn(name));
    return element;
  }
  function flowIcon(path) {
    const svg = doc.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 20 20'); svg.setAttribute('aria-hidden', 'true');
    const line = doc.createElementNS('http://www.w3.org/2000/svg', 'path'); line.setAttribute('d', path); svg.append(line);
    return svg;
  }
  for (const element of root.querySelectorAll('.flow-focus-button[data-focus]')) {
    element.addEventListener('click', () => {
      focusOrReturn(element.dataset.focus === 'side' ? (currentSideTab() === 'cfg' ? 'cfg' : 'lineage') : element.dataset.focus);
    });
  }
  // Double-clicking a pane head opens that pane on its own, or returns.
  root.addEventListener('dblclick', event => {
    const head = event.target?.closest?.('.flow-pane-head, [data-flow-head]');
    if (!head || event.target.closest('button, select, input, a')) return;
    const pane = head.closest('.flow-pane')?.dataset.pane;
    if (pane) focusOrReturn(pane === 'lineage' && currentSideTab() === 'cfg' ? 'cfg' : pane);
  });
  // Focus mode tabs and the narrow pane switch share one tab bar.
  tabs.addEventListener('click', event => { const tab = event.target?.closest?.('[role="tab"][data-pane]'); if (tab) reveal(tab.dataset.pane, {focus: false}); });
  tabs.addEventListener('keydown', event => {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    const list = [...tabs.querySelectorAll('[role="tab"][data-pane]')];
    const at = list.indexOf(event.target?.closest?.('[role="tab"]'));
    if (at < 0) return;
    event.preventDefault();
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? list.length - 1 : (at + (event.key === 'ArrowRight' ? 1 : -1) + list.length) % list.length;
    reveal(list[next].dataset.pane); list[next].focus({focusVisible: true});
  });
  for (const [name, tab] of Object.entries(sideTabs)) {
    tab.addEventListener('click', () => {
      if (name === 'cfg') { sideTab = 'cfg'; active = 'cfg'; makeRoomForCfg(); applyLayout(); return; }
      sideTab = 'lineage'; setLineageTab(name);
    });
  }
  $('.flow-inspector-tabs').addEventListener('keydown', event => {
    if (!['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
    const list = Object.values(sideTabs).filter(tab => !tab.hidden);
    const at = list.indexOf(event.target);
    if (at < 0) return;
    event.preventDefault();
    const next = list[(at + (event.key === 'ArrowRight' ? 1 : -1) + list.length) % list.length];
    next.click(); next.focus({focusVisible: true});
  });
  // The active pane is the one the keyboard or pointer last worked in.
  root.addEventListener('focusin', event => {
    const pane = event.target?.closest?.('.flow-pane')?.dataset.pane;
    if (pane && pane !== active) markActive(pane);
  });
  root.addEventListener('pointerdown', event => {
    const pane = event.target?.closest?.('.flow-pane')?.dataset.pane;
    if (pane) active = pane === 'lineage' && currentSideTab() === 'cfg' && event.target.closest('#flow-pane-cfg') ? 'cfg' : pane;
  });

  // Dividers: drag, arrow keys (Shift for a larger step), Home or double-click resets.
  for (const handle of root.querySelectorAll('.flow-divider[data-size]')) {
    const axis = handle.dataset.axis === 'y' ? 'y' : 'x';
    const sizeName = () => (handle.dataset.size === 'cfg' && layout === 'laptop' ? 'lineage' : handle.dataset.size);
    let drag = null;
    const set = value => {
      const name = sizeName();
      sizes[name] = Math.round(Math.max(FLOW_SIZE_BOUNDS[name][0], Math.min(FLOW_SIZE_BOUNDS[name][1], value)));
      applySizes(); describeHandle(); graph.resize();
    };
    const describeHandle = () => {
      const name = sizeName();
      handle.setAttribute('aria-valuemin', String(FLOW_SIZE_BOUNDS[name][0]));
      handle.setAttribute('aria-valuemax', String(FLOW_SIZE_BOUNDS[name][1]));
      handle.setAttribute('aria-valuenow', String(sizes[name]));
      handle.setAttribute('aria-valuetext', `${sizes[name]} pixels`);
    };
    describeHandle();
    handle.addEventListener('pointerdown', event => {
      if (event.button !== 0) return;
      event.preventDefault(); handle.focus(); handle.setPointerCapture(event.pointerId);
      drag = {pointer: event.pointerId, start: axis === 'x' ? event.clientX : event.clientY, size: sizes[sizeName()], previous: sizes[sizeName()]};
      body.classList.add('flow-resizing');
    });
    handle.addEventListener('pointermove', event => {
      if (!drag || drag.pointer !== event.pointerId) return;
      // Every handle sits on the leading edge of the pane it sizes.
      set(drag.size - ((axis === 'x' ? event.clientX : event.clientY) - drag.start));
    });
    const finish = commit => {
      if (!drag) return;
      if (!commit) set(drag.previous);
      drag = null; body.classList.remove('flow-resizing');
      if (commit) savePrefs();
    };
    handle.addEventListener('pointerup', () => finish(true));
    handle.addEventListener('pointercancel', () => finish(false));
    const reset = () => { set(FLOW_SIZE_DEFAULTS[sizeName()]); savePrefs(); };
    handle.addEventListener('dblclick', reset);
    // Left (or Up) grows the pane after the divider; Shift takes larger steps.
    const grow = axis === 'x' ? {ArrowLeft: 1, ArrowRight: -1} : {ArrowUp: 1, ArrowDown: -1};
    handle.addEventListener('keydown', event => {
      if (event.key === 'Escape' && drag) finish(false);
      else if (event.key === 'Home') reset();
      else if (grow[event.key]) {
        set(sizes[sizeName()] + grow[event.key] * (event.shiftKey ? 50 : 10));
        savePrefs();
      } else return;
      event.preventDefault();
      event.stopPropagation();
    });
  }
  function savePrefs() {
    const {lineage, timeline: dock} = split;
    const entry = {sizes: {...sizes}, panes: {lineage, timeline: dock}, cfgKept, cfgHidden: cfgUserHidden, at: Date.now()};
    prefs.last = entry;
    if (session) {
      prefs.sessions[session] = entry;
      const keys = Object.keys(prefs.sessions);
      if (keys.length > FLOW_WORKSPACE_LIMITS.sessions) {
        keys.sort((a, b) => (prefs.sessions[a]?.at ?? 0) - (prefs.sessions[b]?.at ?? 0));
        for (const key of keys.slice(0, keys.length - FLOW_WORKSPACE_LIMITS.sessions)) delete prefs.sessions[key];
      }
    }
    flowWorkspaceSavePrefs(storage, prefs);
  }
  function loadPrefs(next) {
    const entry = (next && prefs.sessions[next]) || prefs.last;
    sizes = flowWorkspaceSizes(entry);
    split = flowWorkspacePanes(entry);
    cfgKept = split.cfg;
    cfgUserHidden = entry?.cfgHidden === true && !split.cfg;
  }

  // The app's side: the session, its selected request and its request card.
  /** A new session: nothing of the old one's selection, trail or CFG stays,
   * and the app's request in it is a pick of its own. */
  function startSession(next) {
    session = next ? String(next) : null;
    loadPrefs(session);
    forgetCfg();
    history = [];
    cursor = -1;
    requestRevision = null;
    graphInfo = null;
    selection = {...FLOW_EMPTY_SELECTION};
  }
  /** Follows the app's request. A revision the app made while the workspace
   * changed something is that change's own; any other is the app's pick,
   * unless it chose the request the trail already shows. */
  function syncRequest(request, revision) {
    const crumb = requestCrumb(request);
    const fresh = revision !== requestRevision;
    requestRevision = revision;
    if (fresh && !changing && crumb?.id !== selection.request?.id) {
      // Nothing below the old request is a recorded relationship of the new one.
      if (selection.sample) { timeline.clear(); graph.setMark(null); }
      setSelection({...noCrumbs, request: crumb, step: null}, {record: Boolean(crumb)});
      return;
    }
    if (!crumb || crumb.id !== selection.request?.id) return;
    if (crumb.label === selection.request.label && crumb.renderer === selection.request.renderer) return;
    // The same request, named afresh: no pick, so no trail entry; the entry
    // that holds it takes the new name too.
    selection = {...selection, request: crumb};
    if (history[cursor]?.selection.request?.id === crumb.id) history[cursor] = {...history[cursor], selection: {...history[cursor].selection, request: crumb}};
    renderTrail(); renderTabs();
  }
  function renderRequestCard(request) {
    requestTag.hidden = !request;
    const parts = !request ? [] : [request.renderer ? `#${request.renderer.request}` : request.browserRequest ? `browser request ${request.browserRequest}` : null, request.status ? String(request.status) : null, request.renderer ? `renderer ${request.renderer.process}` : null];
    requestMeta.textContent = parts.filter(Boolean).join(' · ');
    requestMeta.hidden = !requestMeta.textContent;
  }

  // The CFG pane, the Related rail and the keys are parts, each a function
  // of `workspace`, made in this order: createFlowCfgPane
  // (flow_workspace_cfg.js), createFlowRelatedRail (flow_workspace_related.js)
  // and createFlowWorkspaceKeys (flow_workspace_keys.js). `workspace` reads,
  // and where a part assigns one writes, this closure's variables, and holds
  // the constants and functions the parts call. They are made here, before
  // the first layout, so nothing runs before every part exists.
  const workspace = {
    get visible() { return visible; },
    get active() { return active; },
    get split() { return split; },
    get cfgUserHidden() { return cfgUserHidden; },
    get timelineOpen() { return timelineOpen; }, set timelineOpen(value) { timelineOpen = value; },
    get selection() { return selection; }, set selection(value) { selection = value; },
    get graphInfo() { return graphInfo; },
    get lineageModels() { return lineageModels; },
    root, findRendererRequest, selectTraceRow, openSource, doc, graph, body, related, cfgHost, cfgEmpty, cfgSamples, cfgMeta, cfgHead, flash,
    timeline, showAppRequest, requestPatch, graphPicked, lineagePicked, setSelection, change, back, forward, renderTrail, follow, openCallee, applyLayout,
    renderTabs, reveal, paneVisible, focusOrReturn, togglePane, focusButton
  };
  const cfgPane = createFlowCfgPane(workspace);
  Object.assign(workspace, cfgPane);
  const {cfg, showCfg, ensureCfg, releaseCfg, forgetCfg, renderCfgChrome, renderCfgSamples} = cfgPane;
  const relatedRail = createFlowRelatedRail(workspace);
  const {renderRelated} = relatedRail;
  createFlowWorkspaceKeys(workspace);

  new ResizeObserver(() => { if (visible) applyLayout(); }).observe(body);
  applyLayout();
  renderTrail(); renderHistoryButtons(); renderCfgChrome();

  return {
    /** Called whenever the Flow screen renders: visibility, session, the
     * app's selected request and how many captured requests a script
     * started, which the graph asks again for when it grows. */
    sync({visible: shown, session: nextSession = null, request = null, revision = null, stacks = null}) {
      const wasVisible = visible;
      visible = Boolean(shown);
      if (visible && !wasVisible) entryPane = request ? 'lineage' : 'graph';
      if (!visible) {
        graph.hide();
        if (wasVisible) releaseCfg();
        return;
      }
      if (String(nextSession ?? '') !== String(session ?? '')) startSession(nextSession);
      syncRequest(request, revision);
      renderRequestCard(request);
      graph.show({session, request: request?.renderer ?? null, unrecorded: request && !request.renderer ? String(request.id) : '', stacks});
      timeline.sync(session, request ? {id: request.id, process: request.process ?? null} : null);
      if (!wasVisible) applyLayout();
      else renderTabs();
    },
    /** The lineage rows renderBacktrace just drew, for the Related rail. */
    setLineage(models) { lineageModels = models; if (!related.hidden) renderRelated(); },
    /** A Lineage row the researcher picked. */
    lineageSelected: lineagePicked,
    reveal
  };
}
