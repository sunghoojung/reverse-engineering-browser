/* The Flow workspace's CFG pane, a part of the workspace (createFlowWorkspace
 * in flow_workspace.js): one Wasm function's basic blocks, read and drawn as
 * Sources does, its samples and its chrome. `workspace` is the workspace's
 * shared state (see flow_workspace.js). */

/** The block of a decoded Wasm graph that holds a module byte offset, or -1. */
function flowBlockAt(graph, offset) {
  if (!graph || !Number.isFinite(offset)) return -1;
  for (let block = 0; block < graph.count; block += 1) if (graph.offsets[block] <= offset && offset < graph.ends[block]) return block;
  return -1;
}
/** The absolute row of that block whose instruction starts at the offset, or -1. */
function flowRowAt(graph, starts, block, offset) {
  if (block < 0 || !graph?.rows || !starts) return -1;
  for (let row = graph.firstRow[block]; row < graph.firstRow[block] + graph.rowCount[block]; row += 1) {
    const text = graph.rows.slice(starts[row], starts[row + 1] - 1);
    if (Number.parseInt(text.slice(0, text.indexOf(' ')), 16) === offset) return row;
  }
  return -1;
}

function createFlowCfgPane(workspace) {
  const {openSource, doc, graph, cfgHost, cfgEmpty, cfgSamples, cfgMeta, cfgHead, timeline, setSelection, renderTrail, applyLayout, renderTabs,
    paneVisible, focusButton, openCallee} = workspace;

  // CFG pane: one Wasm function's basic blocks, read and drawn as Sources
  // does. Each function's read is idle (not in `reads`), loading, ready or
  // failed. A read starts only while the pane is shown, the read of a
  // function already loading is reused, and the last few results are kept,
  // so returning to a function needs no read. A pick from the graph waits a
  // moment first, so moving across cards reads only the card it stops on.
  const cfg = {fn: null, mark: null, reads: new Map(), shown: null, active: false, abort: null, timer: 0, view: null, runner: null, names: new Map()};
  const cfgPane = cfgHost.closest('.flow-pane');
  const cfgKey = fn => `${fn.artifact_id}:${fn.function_index}`;
  function cfgView() {
    if (cfg.view) return cfg.view;
    cfg.view = createBlockGraphView(cfgHost, {
      onSelect: (offset, block, graphDoc) => cfgPicked(offset, block, graphDoc),
      onReveal: (offset, block, graphDoc) => cfgPicked(offset, block, graphDoc),
      retry: () => { cfg.reads.delete(cfgKey(cfg.fn)); ensureCfg(); },
      titleOf: graphDoc => cfg.fn?.name || `func ${graphDoc.functionIndex}`,
      statsPrefix: graphDoc => (cfg.fn?.name ? `func ${graphDoc.functionIndex}` : '')
    });
    cfg.runner = createBlockGraphRunner();
    // The view's own head is the pane head: the identity mark, Sources and focus.
    const head = cfg.view.tools.parentElement;
    head.prepend(flowElement('span', 'flow-pane-mark', '', {'aria-hidden': 'true'}));
    head.dataset.flowHead = 'cfg';
    const open = flowButton('source-tool block-graph-tool flow-cfg-source', 'Sources', 'Open this function in Sources');
    open.title = 'Open the module in Sources at this function';
    open.addEventListener('click', () => { if (cfg.fn) openSource({artifact_id: cfg.fn.artifact_id, offset: cfgFirstByte()}); });
    cfg.view.tools.append(open, focusButton('cfg'));
    renderCfgChrome();
    return cfg.view;
  }
  /** The shown function's laid-out graph while the view draws it, else null. */
  function cfgDrawn() {
    const key = cfg.fn ? cfgKey(cfg.fn) : null;
    return key && cfg.shown === `${key}:ready` ? cfg.reads.get(key).result : null;
  }
  /** The function's first byte: its body's start in the module, which the
   * graph document names, else its lowest block start; null before a read. */
  function cfgFirstByte() {
    const graph = cfgDrawn()?.graph;
    if (!graph) return null;
    if (Number.isSafeInteger(graph.byteOffset)) return graph.byteOffset;
    let first = null;
    for (let block = 0; block < graph.count; block += 1) if (first === null || graph.offsets[block] < first) first = graph.offsets[block];
    return first;
  }
  /** A block the researcher picked: the site is that block, unless it is the
   * block that holds the picked sample, which then stays. */
  function cfgPicked(offset, block, graphDoc) {
    const start = graphDoc?.offsets?.[block] ?? offset;
    const keepSample = workspace.selection.sample && workspace.selection.site && flowBlockAt(graphDoc, workspace.selection.site.offset) === block;
    if (keepSample) {
      setSelection({site: workspace.selection.site, sample: workspace.selection.sample});
    } else {
      setSelection({site: {offset: start, kind: 'block', label: `loc_${Number(start).toString(16)}`}, sample: null});
      graph.setMark(cfg.fn ? {artifact_id: cfg.fn.artifact_id, function_index: cfg.fn.function_index, offset: start} : null);
    }
    renderCfgSamples();
  }
  /** Function names from the module's name section, read once per module as
   * Sources does; a module without names, or a failed read, names nothing. */
  const nameReads = new Map();
  function functionNames(artifactId) {
    if (!nameReads.has(artifactId)) {
      if (nameReads.size >= 8) nameReads.delete(nameReads.keys().next().value);
      nameReads.set(artifactId, readWasmFunctionIndex(artifactId).then(index => index.names, () => new Map()));
    }
    return nameReads.get(artifactId);
  }
  /** Names a Wasm function once its module's names are read; a read from an
   * earlier session names nothing. Resolves when the name is applied. */
  function nameCfgFunction(fn) {
    if (fn.name) return Promise.resolve();
    const names = functionNames(fn.artifact_id);
    return names.then(found => { if (nameReads.get(fn.artifact_id) === names) nameFunction(fn, found.get(fn.function_index)?.slice(0, 128)); });
  }
  function nameFunction(fn, name) {
    if (!name || cfg.names.get(cfgKey(fn)) === name) return;
    cfg.names.set(cfgKey(fn), name);
    if (cfg.fn?.key === fn.key) { cfg.fn = {...cfg.fn, name, label: name}; renderCfgChrome(); }
    // A name changes no selection key, so the trail is redrawn here.
    if (workspace.selection.fn?.key === fn.key) { workspace.selection = {...workspace.selection, fn: {...workspace.selection.fn, name, label: name}}; renderTrail(); renderTabs(); }
  }
  /** Shows a function in the CFG pane, marking the block that holds
   * `offset`. In the split the pane opens beside the graph when `open`,
   * unless the researcher hid it, and is not remembered: only the researcher's
   * own toggle is. `wait` delays the read for a graph pick. */
  function showCfg(fn, offset = null, {open = false, wait = false} = {}) {
    if (!isWasmFn(fn)) return;
    const opened = open && !workspace.cfgUserHidden && !workspace.split.cfg;
    if (opened) workspace.split.cfg = true;
    // Only the shown function's read runs: another one in flight stops.
    if (!cfg.fn || cfgKey(cfg.fn) !== cfgKey(fn)) cancelCfgRead();
    cfg.fn = fn; cfg.mark = Number.isFinite(offset) ? offset : null;
    nameCfgFunction(fn);
    clearTimeout(cfg.timer);
    cfg.timer = wait && !cfgDrawn() ? setTimeout(() => { cfg.timer = 0; ensureCfg(); }, 150) : 0;
    renderCfgChrome(); renderCfgSamples(); renderTabs();
    if (cfgDrawn()) markCfg();
    if (opened) applyLayout(); else ensureCfg();
  }
  /** Draws the shown function while the pane is shown: a kept result, the
   * read in flight or its failure, else a new read. */
  function ensureCfg() {
    if (!cfg.fn || !workspace.visible || !paneVisible('cfg')) return;
    const key = cfgKey(cfg.fn), view = cfgView();
    if (!cfg.active) { view.activate(); cfg.active = true; }
    if (!cfg.reads.has(key) && !cfg.timer) readCfg(key, cfg.fn);
    // A pick still waiting reads as loading.
    const read = cfg.reads.get(key) ?? {status: 'loading'};
    if (cfg.shown === `${key}:${read.status}`) return;
    cfg.shown = `${key}:${read.status}`;
    if (read.status === 'ready') {
      cfg.reads.delete(key); cfg.reads.set(key, read);
      view.setResult(read.result);
      markCfg();
      // The pane held keyboard focus while there was no graph to give it to.
      if (doc.activeElement === cfgPane) view.focus();
      return;
    }
    view.setTitle(cfg.fn.name || `func ${cfg.fn.function_index}`);
    if (read.status === 'error') view.setState('error', read.error, true);
    else view.setState('loading', 'Decoding basic blocks…');
  }
  async function readCfg(key, fn) {
    const read = {status: 'loading'}, abort = new AbortController();
    cfg.reads.set(key, read); cfg.abort = abort;
    try {
      const [result] = await Promise.all([loadWasmFunctionGraph({artifactId: fn.artifact_id, functionIndex: fn.function_index, view: cfg.view, runner: cfg.runner, signal: abort.signal}), nameCfgFunction(fn)]);
      Object.assign(read, {status: 'ready', result});
    } catch (error) {
      Object.assign(read, error?.name === 'AbortError' ? {status: 'aborted'} : {status: 'error', error: graphReadMessage(error)});
    } finally {
      if (cfg.abort === abort) cfg.abort = null;
    }
    // A read cancelled, or forgotten with its session, changes nothing.
    if (cfg.reads.get(key) !== read) return;
    if (read.status === 'aborted') { cfg.reads.delete(key); return; }
    // Keep the last four results and failures, the most recent last.
    const settled = [...cfg.reads.keys()].filter(item => cfg.reads.get(item).status !== 'loading');
    for (const old of settled.slice(0, -4)) cfg.reads.delete(old);
    ensureCfg();
  }
  /** Stops the read in flight and a pick still waiting; neither is kept. */
  function cancelCfgRead() {
    clearTimeout(cfg.timer); cfg.timer = 0;
    cfg.abort?.abort(); cfg.abort = null; cfg.runner?.cancel();
  }
  /** Marks the block (and row) that holds the shown mark, silently. */
  function markCfg() {
    const result = cfgDrawn();
    if (!result || cfg.mark === null) return;
    const block = flowBlockAt(result.graph, cfg.mark);
    if (block >= 0) cfg.view.select(block, flowRowAt(result.graph, result.starts, block, cfg.mark));
  }
  /** Leaves the view: the canvas and drawing resources go, the kept results
   * stay, so returning needs no read. */
  function releaseCfg() {
    cancelCfgRead();
    cfg.view?.release();
    cfg.active = false; cfg.shown = null;
  }
  /** A new session: nothing read in the old one is drawn or reused. */
  function forgetCfg() {
    releaseCfg();
    cfg.reads.clear(); cfg.names.clear(); nameReads.clear();
    cfg.fn = null; cfg.mark = null;
    renderCfgChrome();
  }
  function renderCfgChrome() {
    const hasFn = Boolean(cfg.fn);
    cfgEmpty.hidden = hasFn;
    cfgHost.hidden = !hasFn;
    cfgHead.dataset.hasView = String(hasFn && Boolean(cfg.view));
    cfgMeta.textContent = hasFn ? [cfg.fn.name, `func ${cfg.fn.function_index}`].filter(Boolean).join(' · ') : 'no function';
  }
  /** A picked sample's call, value and sequence. The function a resolved
   * call_indirect entered opens from its name. */
  function sampleLine(chosen) {
    const {sample} = chosen, parts = flowSampleParts(chosen);
    if (sample.kind !== 'call_indirect' || sample.resolution !== 'resolved' || sample.callee === null) return flowElement('span', '', parts.join(' · '));
    const line = flowElement('span', '', `${parts[0]} · ${flowSampleSlot(sample)}, callee `), callee = flowButton('flow-cfg-callee', `func ${sample.callee}`, `Open func ${sample.callee}, which this call entered`);
    callee.title = `Open func ${sample.callee} here`;
    callee.addEventListener('click', () => openCallee(sample));
    line.append(callee, ` · ${parts[2]}`);
    return line;
  }
  /** The sampled sites of the CFG's function, and a stepper for the chosen sample. */
  function renderCfgSamples() {
    const sites = cfg.fn ? timeline.samplesFor(cfg.fn.artifact_id, cfg.fn.function_index) : [];
    const chosen = timeline.selection();
    cfgSamples.hidden = !sites.length;
    delete cfgSamples.dataset.picked;
    if (!sites.length) { cfgSamples.replaceChildren(); return; }
    const nodes = [];
    if (chosen?.type === 'sample' && chosen.sample.function_index === cfg.fn.function_index && chosen.sample.artifact_id === cfg.fn.artifact_id) {
      const sample = chosen.sample;
      cfgSamples.dataset.picked = 'true';
      const text = flowElement('span', 'flow-cfg-sample-text');
      text.append(flowElement('b', '', chosen.count), sampleLine(chosen));
      const keys = flowElement('span', 'flow-keys'); keys.append(flowElement('kbd', '', 'K'), flowElement('kbd', '', 'J'), flowElement('span', '', 'step samples'));
      const previous = flowButton('secondary-button', 'Previous', 'Previous sample at this site'); previous.disabled = sample.ordinal <= 1;
      const next = flowButton('secondary-button', 'Next', 'Next sample at this site'); next.disabled = sample.ordinal >= chosen.site.samples.length;
      previous.addEventListener('click', () => timeline.stepSample(-1));
      next.addEventListener('click', () => timeline.stepSample(1));
      nodes.push(text, keys, previous, next);
    } else {
      nodes.push(flowElement('span', 'flow-cfg-sample-text', 'Sampled here:'));
      for (const site of sites) {
        const jump = flowButton('flow-chip', `${flowHex(site.offset)} ${site.kind} ×${site.samples.length}`, `Pick the first ${site.kind} sample at ${flowHex(site.offset)}`);
        jump.addEventListener('click', () => { const first = site.samples[0]; if (first) timeline.select(`sample:${first.key}`, {silent: false}); });
        nodes.push(jump);
      }
    }
    cfgSamples.replaceChildren(...nodes);
  }

  return {cfg, showCfg, ensureCfg, releaseCfg, forgetCfg, renderCfgChrome, renderCfgSamples};
}
