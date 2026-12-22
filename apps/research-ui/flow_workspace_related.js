/* The Flow workspace's Related rail, a part of the workspace
 * (createFlowWorkspace in flow_workspace.js): in focus mode, what is linked
 * to the selection, each entry a jump, and the colour of a lineage link.
 * `workspace` is the workspace's shared state (see flow_workspace.js). */

/* A lineage link's colour says what it is, from the step's relation; its
 * line style says how sure it is, from the confidence, which reads as shared
 * identifiers when unknown, as traceLinkClass does. */
const FLOW_LINK_KINDS = {parent_event: 'call', trace_target: 'request', request_initiator: 'request', request_lifecycle: 'request',
  temporal_adjacency: 'cross', issued_during_invocation: 'tracked', invocation_settlement: 'tracked', invocation_value_flow: 'data', artifact_request: 'plain'};
const FLOW_LINK_LINES = {observed: 'observed', correlated: 'correlated', time_adjacent: 'adjacent'};
/** The `data-kind` and `data-line` of a lineage link's sample; a gap is a cut. */
function flowLinkKind(model) {
  if (!model?.step) return {line: 'cut', kind: 'plain'};
  return {line: FLOW_LINK_LINES[model.step.confidence] ?? 'correlated', kind: FLOW_LINK_KINDS[model.step.relation] ?? 'plain'};
}

function createFlowRelatedRail(workspace) {
  const {findRendererRequest, selectTraceRow, graph, body, related, flash, cfg, showCfg, timeline, showAppRequest, requestPatch, graphPicked,
    lineagePicked, setSelection, change, reveal} = workspace;

  // Related rail (focus mode): what is linked to the selection, each entry a
  // jump. It is rebuilt only when what it lists changes, so an evidence poll
  // neither redraws it nor moves keyboard focus out of it.
  let relatedKey = null;
  function renderRelated() {
    if (related.hidden) { relatedKey = null; return; }
    const key = JSON.stringify([workspace.lineageModels.map(model => model.key), flowSelectionKey(workspace.selection), workspace.selection.request?.label ?? null, workspace.graphInfo,
      timeline.selection()?.key ?? null, timeline.selection()?.count ?? null, timeline.summary(), cfg.fn?.key ?? null, cfg.fn?.label ?? null]);
    if (key === relatedKey) return;
    relatedKey = key;
    const title = workspace.selection.sample?.label ? `${workspace.selection.site?.label ?? ''} ${workspace.selection.sample.label}`.trim() : workspace.selection.site?.label ?? workspace.selection.fn?.label ?? workspace.selection.request?.label ?? 'nothing yet';
    const heading = flowElement('p', 'flow-related-title', 'Related to ');
    heading.append(flowElement('b', '', title));
    const sections = [relatedLineage(), relatedSamples(), relatedSites(), relatedCard()].filter(Boolean);
    // Related to nothing, the rail gives its column to the focused pane.
    body.toggleAttribute('data-related-empty', !sections.length);
    related.replaceChildren(heading, ...sections);
  }
  /** One section of the rail: its pane's mark and title, an Open button
   * that shows the pane, and its entries. */
  function relatedSection(title, pane, entries, {label = 'Open', key, aria}) {
    const block = flowElement('section', 'flow-related-section');
    block.dataset.pane = pane;
    const name = flowElement('h3', '', title);
    name.prepend(flowElement('span', 'flow-pane-mark'));
    const open = flowButton('flow-related-open', label, aria);
    open.append(flowElement('kbd', '', key));
    open.addEventListener('click', () => {
      if (pane === 'timeline') workspace.timelineOpen = true;
      reveal(pane, {focus: true});
    });
    const head = flowElement('div', 'flow-related-head');
    head.append(name, open);
    // Every entry is listed; a long section scrolls in place.
    const list = flowElement('div', 'flow-related-list');
    list.append(...entries);
    block.append(head, list);
    return block;
  }
  function relatedEntry(text, note, run, className = '') {
    const item = flowButton(`flow-related-item ${className}`.trim());
    item.append(flowElement('span', 'flow-related-text', text));
    if (note) item.append(flowElement('span', 'flow-related-note', note));
    item.addEventListener('click', run);
    return item;
  }
  /** The trail's request's lineage links; each is picked as its row is. A
   * trail that let go of the app's request has none. */
  function relatedLineage() {
    if (!workspace.selection.request || !workspace.lineageModels.length) return null;
    const links = workspace.lineageModels.filter(model => model.step);
    const entries = links.map(model => {
      const item = relatedEntry(model.title, model.confidence, () => {
        if (selectTraceRow(model)) lineagePicked(model);
        reveal('lineage', {focus: true});
      }, 'flow-related-link');
      const sample = flowElement('span', 'flow-link-line', '', {'aria-hidden': 'true'});
      Object.assign(sample.dataset, flowLinkKind(model));
      item.prepend(sample);
      return item;
    });
    return relatedSection(`Lineage${workspace.selection.request?.renderer ? ` · #${workspace.selection.request.renderer}` : ''}`, 'lineage', entries, {key: '3', aria: 'Open Lineage'});
  }
  /** The samples at the picked sample's site, or of the picked call. */
  function relatedSamples() {
    const chosen = timeline.selection();
    const samples = chosen?.type === 'sample' ? chosen.site.samples : chosen?.track ? chosen.track.samples : [];
    if (!samples.length) return null;
    const strip = flowElement('div', 'flow-related-strip');
    strip.setAttribute('role', 'group');
    strip.setAttribute('aria-label', 'Samples');
    for (const sample of samples) {
      const br = sample.kind === 'br_table';
      const dot = flowButton('flow-related-sample', br ? String(sample.selector ?? '?') : 'ci', `Sample ${sample.ordinal}${br ? `, selector ${sample.selector}` : ''}${sample.invocation ? `, call #${sample.invocation}` : ''}`);
      dot.setAttribute('aria-pressed', String(chosen.sample?.key === sample.key));
      dot.addEventListener('click', () => timeline.select(`sample:${sample.key}`, {silent: false}));
      strip.append(dot);
    }
    return relatedSection(`Timeline · ${chosen.type === 'sample' ? chosen.count : chosen.label}`, 'timeline', [strip], {key: '4', aria: 'Open Timeline'});
  }
  /** The sampled sites of the CFG's function; each marks its block. */
  function relatedSites() {
    if (!cfg.fn) return null;
    const sites = timeline.samplesFor(cfg.fn.artifact_id, cfg.fn.function_index);
    if (!sites.length) return null;
    const entries = sites.map(site => {
      const label = `${flowHex(site.offset)} ${site.kind}`;
      return relatedEntry(label, `×${site.samples.length}`, () => {
        setSelection({site: {offset: site.offset, kind: site.kind, label}});
        showCfg(cfg.fn, site.offset);
        reveal('cfg', {focus: true});
      });
    });
    return relatedSection(`CFG · ${cfg.fn.label}`, 'cfg', entries, {key: '2', aria: 'Open CFG'});
  }
  /** The graph's card: its row, its callers and callees when the graph
   * says, and the request it made. The graph can still show a card the trail
   * let go of, so it is listed only when it is the trail's own: the picked
   * card, or one the trail's request's stack walks. */
  function relatedCard() {
    const {graphInfo, selection} = workspace;
    if (!graphInfo || !(graphInfo.key === selection.graphKey || (selection.request && graphInfo.on_request))) return null;
    const entries = [relatedEntry(graphInfo.name || graphInfo.kind || 'card', [graphInfo.kind, graphInfo.location].filter(Boolean).join(' · '), () => pickCard(graphInfo.key))];
    if (graphInfo.row) entries.push(relatedEntry(`${graphInfo.row.op ?? 'call'} ${graphInfo.row.target ?? ''}`.trim(), graphInfo.row.site ?? '', () => reveal('graph', {focus: true})));
    for (const [label, list] of [['called by', graphInfo.callers], ['calls', graphInfo.callees]]) {
      for (const item of list ?? []) entries.push(relatedEntry(`${label} ${item.name ?? item.key ?? ''}`.trim(), item.note ?? '', () => pickCard(item.key)));
    }
    if (graphInfo.request) {
      const known = findRendererRequest(graphInfo.request.process, graphInfo.request.request);
      entries.push(relatedEntry(known?.label ?? `request #${graphInfo.request.request}`, known ? 'trace its lineage' : 'not in the request list', () => {
        if (!known) { flash('This request is not in the captured request list.'); return; }
        // The card made this request, so its crumbs stay beside it.
        change(() => {
          setSelection(requestPatch(showAppRequest(known.id), known.id));
          reveal('lineage', {focus: true});
        });
      }));
    }
    return relatedSection('Graph', 'graph', entries, {label: 'In graph', key: '1', aria: 'Open the graph'});
  }
  /** A card entry is a pick: the graph selects the card and the workspace
   * follows. A graph still laying out selects it once drawn, as the host's. */
  function pickCard(key) {
    change(() => {
      const info = key ? graph.select(key) : null;
      if (info) graphPicked(info);
      else if (key) flash('The graph has not drawn this card yet; it is selected once the graph is drawn.');
      reveal('graph', {focus: true});
    });
  }

  return {renderRelated};
}
