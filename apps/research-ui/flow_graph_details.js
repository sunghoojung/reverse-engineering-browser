/* Flow graph Details, tooltip and card menu, a part of the flow graph view
 * (createFlowGraphPanel in flow_graph.js). Captured names and URLs are
 * inserted as text. `panel` is the view's shared state (see flow_graph.js). */
function createFlowGraphDetails(panel) {
  const {host, open, make, button, canvas, tooltip, menu, inspector, nameHost, requestDraw, setDetails, nodeBox, rowTop, bandOverview, card, centerOn,
    showRealm, selectCard, drawLineageOf, toggleChain, canOpen, follow, toCaller, copy} = panel;

  // Details -------------------------------------------------------------------
  // A rename redraws the cards and Details; the layout does not change.
  globalThis.RebWasmFunctionNames?.subscribe(() => { if (panel.model) { requestDraw(); renderInspector(); } });
  /** Every item of a Details list, however many: a short list is built
   * whole, a long one only the rows scrolled into view. A row is one line,
   * cut with an ellipsis, its whole text in its title. */
  function longList(items, renderRow, label) {
    const ROW = FLOW_GRAPH_LIST_ROW, shown = 12;
    const scroller = make('div', 'flow-inspector-scroll'), list = make('ul', 'flow-inspector-list flow-inspector-rows');
    list.setAttribute('aria-label', label);
    scroller.append(list);
    const build = index => { const item = renderRow(items[index], index); item.dataset.index = String(index); item.title ||= item.textContent; return item; };
    if (items.length <= shown) { items.forEach((item, index) => list.append(build(index))); return scroller; }
    scroller.dataset.virtual = 'true';
    scroller.style.height = `${shown * ROW}px`; list.style.height = `${items.length * ROW}px`;
    let first = -1, pending = 0;
    const paint = () => {
      pending = 0;
      const top = Math.max(0, Math.floor(scroller.scrollTop / ROW) - 4), end = Math.min(items.length, top + shown + 8);
      if (top === first) return;
      first = top;
      // The row that had focus keeps it when it is still in view.
      const focused = list.contains(document.activeElement) ? document.activeElement.closest('li')?.dataset.index : null;
      const rows = [];
      for (let index = top; index < end; index += 1) {
        const item = build(index);
        item.style.top = `${index * ROW}px`; item.setAttribute('aria-posinset', String(index + 1)); item.setAttribute('aria-setsize', String(items.length));
        rows.push(item);
      }
      list.replaceChildren(...rows);
      if (focused !== null && focused !== undefined) list.querySelector(`li[data-index="${focused}"] button`)?.focus({preventScroll: true});
    };
    scroller.addEventListener('scroll', () => { if (!pending) pending = requestAnimationFrame(paint); }, {passive: true});
    paint();
    return scroller;
  }
  /** A Details row: a card link (or a plain name) and what is known of it. */
  function detailRow(name, meta, onPick = null, className = 'flow-inspector-sink') {
    const item = make('li');
    if (onPick) { const link = make('button', 'flow-inspector-link', name); link.type = 'button'; link.addEventListener('click', onPick); item.append(link); }
    else item.append(make('span', className, name));
    if (meta) item.append(make('span', 'flow-inspector-meta', meta));
    item.title = meta ? `${name} · ${meta}` : name;
    return item;
  }
  function renderInspector() {
    host.toggleAttribute('data-selected', panel.selected >= 0);
    // F2 on the graph renames the selected Wasm function.
    const chosen = panel.selected >= 0 ? panel.display?.nodes[panel.selected] : null;
    // After a save Details is redrawn, so focus returns to its new Rename
    // button, or the canvas when Details is closed.
    if (chosen?.kind === 'wasm' && chosen.sha256) globalThis.RebWasmFunctionNames?.mark(host, chosen.sha256, chosen.function_index, `${flowGraphNodeName(chosen)} · func ${chosen.function_index}`, nameHost,
      () => inspector.querySelector('[data-wasm-rename]') ?? canvas);
    else globalThis.RebWasmFunctionNames?.unmark(host);
    // Details is built only while it is open; opening it builds it.
    if (!panel.detailsOpen) return;
    inspector.replaceChildren();
    if (!panel.model) return;
    const close = button('Close', () => { setDetails(false); canvas.focus({preventScroll: true}); }, 'Hide details', 'flow-graph-tool flow-graph-inspector-close');
    inspector.append(close);
    if (panel.selected < 0 || !panel.display?.nodes[panel.selected]) { renderOverview(); return; }
    const node = panel.display.nodes[panel.selected], context = panel.model.contexts[node.context];
    const titleRow = make('div', 'flow-inspector-head');
    const tag = make('span', 'flow-kind-tag', FLOW_GRAPH_KIND_LABELS[node.kind] ?? node.kind); tag.dataset.kind = node.kind;
    titleRow.append(make('h3', 'flow-inspector-title', flowGraphNodeName(node)), tag);
    inspector.append(titleRow);
    const facts = make('dl', 'flow-inspector-facts');
    const fact = (label, value) => { if (value === undefined || value === null || value === '') return; facts.append(make('dt', '', label), make('dd', '', String(value))); };
    if (node.kind === 'chain') {
      fact('Folded', `${node.members.length.toLocaleString()} pass-through functions in one realm`);
      fact('Realm', `${context?.label.title ?? ''}\n${context?.label.detail ?? ''}`);
      inspector.append(facts);
      inspector.append(longList(node.members, (member, index) => detailRow(`${index + 1}. ${flowGraphNodeName(panel.model.nodes[member])}`, flowGraphNodeDetail(panel.model.nodes[member])), 'Folded functions'));
      const expand = make('button', 'secondary-button', 'Expand chain'); expand.type = 'button'; expand.addEventListener('click', () => { toggleChain(panel.selected); canvas.focus({preventScroll: true}); });
      inspector.append(expand);
      return;
    }
    const foldable = panel.display.foldKey.get(node.members[0]);
    if (!FLOW_GRAPH_SINKS.has(node.kind)) {
      fact('Location', node.url ?? null);
      if (node.line) fact('Line', `${node.line}:${node.column}${node.kind === 'eval' ? ` in VM${node.script_id}` : ''}`);
    }
    fact('Realm', `${context?.label.title ?? ''}\n${context?.label.detail ?? ''}`);
    if (node.kind === 'wasm') fact('Function index', node.function_index);
    const analyst = flowGraphAnalystName(node);
    if (analyst) { const value = make('dd'); value.append(globalThis.RebWasmFunctionNames.nameNode(analyst)); facts.append(make('dt', '', 'Researcher name'), value); }
    if (node.script_id !== undefined) fact('Script ID', node.kind === 'eval' ? `${node.script_id} (eval or new Function)` : node.script_id);
    fact('Records', `${node.hits.toLocaleString()} ${FLOW_GRAPH_SINKS.has(node.kind) ? (node.hits === 1 ? 'occurrence' : 'occurrences') : `stack ${node.hits === 1 ? 'record passes' : 'records pass'} through it`}`);
    fact('Distinct stacks', card(panel.selected).stacks.toLocaleString());
    if (node.entries) fact('Task entry', `${node.entries.toLocaleString()} ${node.entries === 1 ? 'time' : 'times'}`);
    if (node.leaves) fact('Innermost', `${node.leaves.toLocaleString()} ${node.leaves === 1 ? 'time' : 'times'}`);
    if (node.schedules) fact('Scheduled', Object.entries(node.schedules).map(([task, count]) => `${REQUEST_STACK_TASKS[task] ?? task} ×${count.toLocaleString()}`).join(', '));
    if (node.chain_ends) fact('Chain starts', flowGraphChainEnds(node));
    if (node.status !== 'resolved') fact('Unresolved', FLOW_GRAPH_REASONS[node.reason] ?? node.reason);
    inspector.append(facts);
    if (node.chain_cut) inspector.append(make('p', 'flow-inspector-note', 'Earlier async callers were not recorded: a scheduling stack in its task chain was not retained, or a microtask hop names no recorded task.'));
    const actions = make('div', 'flow-inspector-actions');
    if (canOpen(node)) {
      const openButton = make('button', 'secondary-button', 'Open in Sources'); openButton.type = 'button';
      openButton.addEventListener('click', () => open(node)); actions.append(openButton);
    }
    if (node.kind === 'wasm' && node.sha256 && globalThis.RebWasmFunctionNames) {
      const rename = make('button', 'secondary-button', analyst ? 'Rename' : 'Name function'); rename.type = 'button'; rename.dataset.wasmRename = 'true';
      rename.title = 'Rename this Wasm function (F2)';
      rename.addEventListener('click', () => globalThis.RebWasmFunctionNames.beginFrom(host));
      actions.append(rename);
    }
    if (foldable) {
      const fold = make('button', 'secondary-button', 'Fold chain'); fold.type = 'button';
      fold.addEventListener('click', () => { toggleChain(panel.selected); canvas.focus({preventScroll: true}); }); actions.append(fold);
    }
    if (actions.children.length) inspector.append(actions);
    const linked = incoming => (incoming ? panel.display.ins : panel.display.outs)[panel.selected].map(index => panel.display.edges[index]).filter(edge => edge.from !== edge.to);
    for (const [label, incoming] of [['Called by', true], ['Calls', false]]) {
      const items = linked(incoming).sort((a, b) => b.count - a.count);
      if (!items.length) continue;
      inspector.append(make('h4', 'flow-inspector-heading', `${label} · ${items.length.toLocaleString()}`));
      inspector.append(longList(items, edge => {
        const other = incoming ? edge.from : edge.to, sites = flowGraphEdgeSites(panel.model, edge);
        const meta = [edge.kind === 'task' ? REQUEST_STACK_TASKS[edge.task] ?? edge.task : edge.kind, ...edge.crosses.map(cross => ({frame: 'frame boundary', language: 'JS ↔ Wasm', dynamic: 'into eval'})[cross]),
          ...(sites.length ? [`at ${sites.join(', ')}`] : []), `×${edge.count.toLocaleString()}`];
        return detailRow(flowGraphNodeName(panel.display.nodes[other]), meta.join(' · '), () => { selectCard(other); canvas.focus({preventScroll: true}); });
      }, label));
    }
    const made = panel.display.sinkRows?.[panel.selected] ?? [];
    if (made.length) {
      inspector.append(make('h4', 'flow-inspector-heading', `Requests, navigations and cookie writes · ${made.length.toLocaleString()}`));
      inspector.append(longList([...made].sort((a, b) => b.count - a.count), row => {
        const sites = flowGraphEdgeSites(panel.model, row);
        return detailRow(flowGraphNodeName(row.sink), [FLOW_GRAPH_KIND_LABELS[row.sink.kind] ?? row.sink.kind, ...(sites.length ? [`at ${sites.join(', ')}`] : []), `×${row.count.toLocaleString()}`].join(' · '));
      }, 'Requests, navigations and cookie writes'));
    }
  }

  function renderOverview() {
    const doc = panel.model.doc;
    inspector.append(make('h3', 'flow-inspector-title', 'Realms'));
    const list = make('ul', 'flow-inspector-realms');
    panel.model.contexts.forEach(context => {
      const item = make('li');
      const counts = Object.entries(context.counts ?? {}).map(([kind, count]) => `${count.toLocaleString()} ${FLOW_GRAPH_KIND_TAGS[kind] ?? kind}`).join(' · ');
      // A realm jumps to its cluster.
      const name = make('button', 'flow-inspector-link flow-inspector-realm', context.label.title); name.type = 'button';
      name.addEventListener('click', () => showRealm(context.index));
      const engine = panel.sessionLayout?.engine?.realms?.find(entry => entry.key === context.index);
      const laidBy = engine?.engine === 'triskel' ? 'laid out by Triskel' : flowGraphLayoutReason(engine?.reason) ? `layered layout: ${flowGraphLayoutReason(engine.reason)}` : '';
      item.append(name, make('span', '', context.label.detail), make('span', 'flow-inspector-meta', counts));
      if (laidBy) item.append(make('span', 'flow-inspector-meta', laidBy));
      list.append(item);
    });
    inspector.append(list);
    const {frame, language, dynamic} = flowGraphCrossings(panel.display);
    if (frame || language || dynamic) inspector.append(make('p', 'flow-inspector-note', `Crossings: ${frame.toLocaleString()} frame, ${language.toLocaleString()} JS ↔ Wasm, ${dynamic.toLocaleString()} into eval.`));
    const decoded = doc.stacks?.decoded ?? 0, distinct = doc.stacks?.distinct ?? 0;
    inspector.append(make('p', 'flow-inspector-note', `${(doc.stacks?.occurrences ?? 0).toLocaleString()} stack records, ${distinct.toLocaleString()} distinct, ${decoded.toLocaleString()} with retained frames.`));
    const unresolved = Object.entries(doc.stacks?.unresolved ?? {});
    if (unresolved.length) inspector.append(make('p', 'flow-inspector-note', `Not decoded: ${unresolved.map(([reason, count]) => `${count.toLocaleString()} ${reason.replaceAll('_', ' ')}`).join(', ')}.`));
    const notWalked = Object.entries(doc.stacks?.not_walked ?? {});
    if (notWalked.length) inspector.append(make('p', 'flow-inspector-note', `No script on the stack: ${notWalked.map(([reason, count]) => `${count.toLocaleString()} ${reason.replaceAll('_', ' ')}`).join(', ')}.`));
    inspector.append(make('h4', 'flow-inspector-heading', 'Not shown'));
    const missing = make('ul', 'flow-inspector-list'); (doc.not_shown ?? []).forEach(item => missing.append(make('li', '', item))); inspector.append(missing);
    inspector.append(make('p', 'flow-inspector-hint', 'Select a card to light every stack through it, and Lineage (V) to draw them alone. Choose a request above to light its own stack.'));
  }

  // Tooltip -------------------------------------------------------------------
  function hideTooltip() { tooltip.hidden = true; }
  /** The first sites of a list, and how many more there are. */
  const someSites = sites => `${sites.slice(0, 6).join(', ')}${sites.length > 6 ? ` and ${(sites.length - 6).toLocaleString()} more` : ''}`;
  function buildTooltip() {
    const facts = [];
    let heading = '', kind = '';
    if (panel.hover.band >= 0) {
      const lane = panel.layout.lanes[panel.hover.band], context = panel.model.contexts[lane.key]?.label, counts = bandOverview().lanes[panel.hover.band];
      heading = context?.title ?? 'Realm'; kind = '';
      facts.push(['realm', context?.detail ?? '', '']);
      facts.push(['cards', counts.cards.toLocaleString(), 'count']);
      facts.push(['requests', counts.requests.toLocaleString(), 'count']);
      facts.push(['', 'click to show its cards', '']);
    } else if (panel.hover.pager) return false;
    else if (panel.hover.node >= 0 && panel.hover.row < 0) {
      const node = panel.display.nodes[panel.hover.node], context = panel.model.contexts[node.context]?.label;
      heading = flowGraphNodeName(node); kind = node.kind;
      facts.push(['kind', FLOW_GRAPH_KIND_LABELS[node.kind] ?? node.kind, 'kind']);
      const location = flowGraphNodeLocation(node);
      if (location && !FLOW_GRAPH_SINKS.has(node.kind)) facts.push(['at', location, 'location']);
      facts.push(['realm', `${context?.title ?? ''} · ${context?.detail ?? ''}`, '']);
      facts.push(['stacks', `${card(panel.hover.node).stacks.toLocaleString()} distinct`, 'count']);
      facts.push(['records', `${(node.hits ?? 0).toLocaleString()}`, 'count']);
      if (card(panel.hover.node).paged) facts.push(['calls', `${card(panel.hover.node).rows.length.toLocaleString()}, paged on its last row`, 'count']);
      if (node.entries) facts.push(['task entry', node.entries.toLocaleString(), 'count']);
      if (node.status !== 'resolved') facts.push(['unresolved', FLOW_GRAPH_REASONS[node.reason] ?? node.reason ?? '', '']);
      if (node.chain_cut) facts.push(['callers', 'earlier async callers not recorded', '']);
      if (node.chain_ends) facts.push(['chain starts', flowGraphChainEnds(node), '']);
    } else if (panel.hover.row >= 0 && card(panel.hover.node).rows[panel.hover.row]?.sink) {
      const row = card(panel.hover.node).rows[panel.hover.row], sink = row.sink, context = panel.model.contexts[sink.context]?.label;
      heading = flowGraphNodeName(sink); kind = sink.kind;
      facts.push(['kind', FLOW_GRAPH_KIND_LABELS[sink.kind] ?? sink.kind, 'kind']);
      facts.push(['from', flowGraphNodeName(panel.display.nodes[panel.hover.node]), '']);
      if (row.site) facts.push(['site', someSites(flowGraphEdgeSites(panel.model, {members: row.members})), 'location']);
      facts.push(['realm', context?.title ?? '', '']);
      facts.push(['seen', `${(sink.hits ?? 0).toLocaleString()} in this session, ${row.count ? row.count.slice(1) : '1'} from here`, 'count']);
    } else {
      const edgeIndex = panel.hover.row >= 0 ? card(panel.hover.node).rows[panel.hover.row]?.edge : panel.hover.edge, edge = panel.display.edges[edgeIndex];
      if (!edge) { hideTooltip(); return false; }
      heading = `${edge.kind === 'task' ? REQUEST_STACK_TASKS[edge.task] ?? edge.task : edge.kind}`; kind = flowGraphEdgeFamily(edge);
      facts.push(['from', flowGraphNodeName(panel.display.nodes[edge.from]), '']);
      facts.push(['to', flowGraphNodeName(panel.display.nodes[edge.to]), '']);
      const note = flowGraphEdgeNote(panel.model, panel.display, edge);
      if (note) facts.push(['crosses', note, 'cross']);
      const sites = flowGraphEdgeSites(panel.model, edge);
      if (sites.length) facts.push(['site', someSites(sites), 'location']);
      facts.push(['walked', `${edge.count.toLocaleString()} ${edge.count === 1 ? 'time' : 'times'}`, '']);
    }
    tooltip.replaceChildren();
    const head = make('strong', 'flow-graph-tooltip-title', heading); head.dataset.kind = kind; tooltip.append(head);
    const list = make('dl');
    for (const [label, value, tone] of facts) { const dd = make('dd', '', value); if (tone) dd.dataset.tone = tone; list.append(make('dt', '', label), dd); }
    tooltip.append(list);
    tooltip.hidden = false;
    return true;
  }
  /** Beside the card, at the row, so it never covers what it describes or
   * the callee about to be followed; at the pointer for an edge or a band. */
  function placeTooltip(px, py) {
    const tw = tooltip.offsetWidth || 240, th = tooltip.offsetHeight || 100;
    let left = px + 16, top = py + 18;
    if (panel.hover.node >= 0) {
      const box = nodeBox(panel.hover.node), right = (box.x + box.w - panel.view.x) * panel.view.z + 12, leftSide = (box.x - panel.view.x) * panel.view.z - 12 - tw;
      left = right + tw <= panel.cssW - 8 ? right : leftSide >= 8 ? leftSide : left;
      top = ((panel.hover.row >= 0 ? rowTop(panel.hover.node, box, panel.hover.row) : box.y) - panel.view.y) * panel.view.z - 4;
    }
    left = Math.max(8, Math.min(left, panel.cssW - tw - 8)); top = Math.max(8, Math.min(top, panel.cssH - th - 8));
    tooltip.style.left = `${left}px`; tooltip.style.top = `${top}px`;
  }

  // Context menu --------------------------------------------------------------
  let menuItems = [];
  function closeMenu(refocus = true) {
    if (menu.hidden) return;
    menu.hidden = true; menuItems = [];
    if (refocus) canvas.focus({preventScroll: true});
  }
  /** A call site as a researcher pastes it: file:line:column, or the module
   * and its offset. */
  function callSite(index, row) {
    const node = panel.display.nodes[index], item = card(index).rows[row], site = item?.site?.replace(/\+\d+$/, '');
    if (!site) return '';
    const file = flowGraphNodeFile(node);
    return site.startsWith('+0x') ? `${file} ${site}`.trim() : `${file}:${site}`;
  }
  const hasCaller = index => panel.display.ins[index].some(e => panel.display.edges[e].from !== index);
  function openMenu(index, px, py, row = -1) {
    if (!panel.display?.nodes[index]) return;
    if (panel.selected !== index || panel.selectedRow !== row) selectCard(index, {reveal: false, row, focusPaths: panel.selected !== index});
    hideTooltip();
    const node = panel.display.nodes[index], foldable = node.kind === 'chain' || panel.display.foldKey.get(node.members[0]), item = row >= 0 ? card(index).rows[row] : null;
    // Each entry is [label, shortcut, enabled, action]; null is a rule.
    const entries = [];
    if (item) {
      if (item.edge >= 0) entries.push(['Follow call', '↩', true, () => follow(index, row)]);
      entries.push(['Copy call site', 'S', Boolean(callSite(index, row)), () => copy(callSite(index, row), 'Call site')], null);
    }
    entries.push(['Open in Sources', item ? 'O' : '↩', canOpen(node), () => open(node)]);
    if (foldable) entries.push([node.kind === 'chain' ? 'Expand chain' : 'Fold chain', 'Space', true, () => toggleChain(index)]);
    entries.push(null,
      ['Go to caller', 'U', hasCaller(index), () => toCaller(index)],
      ['Center on card', 'F', true, () => centerOn(index)],
      ['Draw its lineage', 'V', true, () => drawLineageOf(index)],
      ['Show details', 'I', true, () => setDetails(true)],
      null,
      ['Copy name', 'C', true, () => copy(flowGraphNodeName(node), 'Name')],
      ['Copy location', 'L', Boolean(flowGraphNodeLocation(node)), () => copy(flowGraphNodeLocation(node), 'Location')]);
    menu.replaceChildren(); menuItems = [];
    for (const entry of entries) {
      if (!entry) { const rule = make('div', 'flow-graph-menu-rule'); rule.setAttribute('role', 'separator'); menu.append(rule); continue; }
      const [label, shortcut, enabled, action] = entry;
      const menuItem = make('button', 'flow-graph-menu-item'); menuItem.type = 'button'; menuItem.setAttribute('role', 'menuitem'); menuItem.tabIndex = -1; menuItem.disabled = !enabled;
      menuItem.append(make('span', '', label), make('kbd', '', shortcut));
      menuItem.addEventListener('click', () => { closeMenu(); action(); });
      menu.append(menuItem);
      if (enabled) menuItems.push({item: menuItem, shortcut, action});
    }
    menu.hidden = false;
    const mw = menu.offsetWidth || 220, mh = menu.offsetHeight || 220;
    menu.style.left = `${Math.max(6, Math.min(px, panel.cssW - mw - 6))}px`; menu.style.top = `${Math.max(6, Math.min(py, panel.cssH - mh - 6))}px`;
    menuItems[0]?.item.focus({preventScroll: true});
  }
  menu.addEventListener('keydown', event => {
    const at = menuItems.findIndex(entry => entry.item === document.activeElement);
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); const next = (at + (event.key === 'ArrowDown' ? 1 : -1) + menuItems.length) % menuItems.length; menuItems[next]?.item.focus(); }
    else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); menuItems[event.key === 'Home' ? 0 : menuItems.length - 1]?.item.focus(); }
    else if (event.key === 'Escape' || event.key === 'Tab') { event.preventDefault(); event.stopPropagation(); closeMenu(); }
    else if (event.key.length === 1 && !event.metaKey && !event.ctrlKey) {
      const entry = menuItems.find(item => item.shortcut.toLowerCase() === event.key.toLowerCase());
      if (entry) { event.preventDefault(); closeMenu(); entry.action(); }
    }
  });
  menu.addEventListener('focusout', event => { if (!menu.contains(event.relatedTarget)) closeMenu(false); });

  return {renderInspector, hideTooltip, buildTooltip, placeTooltip, closeMenu, callSite, openMenu};
}
