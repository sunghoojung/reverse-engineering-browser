/* Flow graph input, a part of the flow graph view (createFlowGraphPanel in
 * flow_graph.js): what is under the pointer, the pointer on the canvas and
 * the canvas's keys. `panel` is the view's shared state (see flow_graph.js). */
function createFlowGraphInput(panel) {
  const {host, open, hostKeys, canvas, filter, tooltip, menu, status, setKey, noHover, requestDraw, setDetails, nodeBox, slotTop, firstRow, rowTop,
    setPage, boundsOfEdges, flatRoute, lodNow, shownCards, shownEdges, card, miniShown, fit, zoomAt, centerOn, showRealm, selectCard, clearSelection,
    setLineage, toggleChain, canOpen, activate, follow, back, toCaller, stepRow, copy, hideTooltip, buildTooltip, placeTooltip, closeMenu, callSite,
    openMenu} = panel;

  // Input ----------------------------------------------------------------------
  const toGraph = (px, py) => [panel.view.x + px / panel.view.z, panel.view.y + py / panel.view.z];
  /** What is under a point: in the overview a band; else a card of the last
   * frame (its row, or its pager's half), else an edge of the last frame. */
  function hitTest(px, py) {
    const miss = noHover();
    if (!panel.layout || !panel.display) return miss;
    const [gx, gy] = toGraph(px, py), lod = lodNow();
    if (lod < 0) {
      const band = panel.layout.lanes.findIndex(lane => gx >= lane.x && gx <= lane.x + lane.w && gy >= lane.y && gy <= lane.y + lane.h);
      return {...miss, band};
    }
    for (let i = shownCards.length - 1; i >= 0; i -= 1) {
      const index = shownCards[i], box = nodeBox(index);
      if (!(gx >= box.x && gx <= box.x + box.w && gy >= box.y && gy <= box.y + box.h)) continue;
      const item = card(index), slot = Math.floor((gy - slotTop(box, 0)) / FLOW_GRAPH_CARD.row);
      if (lod < 2 || slot < 0) return {...miss, node: index};
      if (item.paged && slot === FLOW_GRAPH_CARD.page) return {...miss, node: index, pager: gx < box.x + box.w / 2 ? -1 : 1};
      const row = firstRow(index) + slot, entry = slot < FLOW_GRAPH_CARD.page ? item.rows[row] : null;
      return {...miss, node: index, row: entry && (entry.edge >= 0 || entry.sink) ? row : -1};
    }
    if (panel.view.z < 0.25) return miss;
    const bounds = boundsOfEdges(), tolerance = 5 / panel.view.z;
    let best = -1, bestDistance = tolerance;
    for (const e of shownEdges) {
      const at = e * 4;
      if (gx < bounds[at] - tolerance || gx > bounds[at + 2] + tolerance || gy < bounds[at + 1] - tolerance || gy > bounds[at + 3] + tolerance) continue;
      const points = flatRoute(e);
      for (let i = 2; i < points.length; i += 2) {
        const ax = points[i - 2], ay = points[i - 1], bx = points[i], by = points[i + 1], dx = bx - ax, dy = by - ay, length = dx * dx + dy * dy;
        const t = length ? Math.max(0, Math.min(1, ((gx - ax) * dx + (gy - ay) * dy) / length)) : 0;
        const distance = Math.hypot(gx - ax - t * dx, gy - ay - t * dy);
        if (distance < bestDistance) { bestDistance = distance; best = e; }
      }
    }
    return {...miss, edge: best};
  }
  /** Whether the pointer is over something a press acts on. */
  const pressable = hit => hit.band >= 0 || hit.row >= 0 || hit.edge >= 0
    || (hit.pager !== 0 && (hit.pager < 0 ? firstRow(hit.node) > 0 : firstRow(hit.node) + FLOW_GRAPH_CARD.page < card(hit.node).rows.length));
  const pointer = {down: false, x: 0, y: 0, moved: false};
  const local = event => { const rect = canvas.getBoundingClientRect(); return [event.clientX - rect.left, event.clientY - rect.top]; };
  canvas.addEventListener('pointerdown', event => {
    if (event.button === 2) return;
    pointer.down = true; pointer.x = event.clientX; pointer.y = event.clientY; pointer.moved = false;
    canvas.setPointerCapture?.(event.pointerId); canvas.focus({preventScroll: true}); hideTooltip(); closeMenu(false);
  });
  canvas.addEventListener('pointermove', event => {
    if (!panel.layout) return;
    if (pointer.down) {
      if (Math.abs(event.clientX - pointer.x) + Math.abs(event.clientY - pointer.y) > 2) pointer.moved = true;
      panel.view.x -= (event.clientX - pointer.x) / panel.view.z; panel.view.y -= (event.clientY - pointer.y) / panel.view.z; pointer.x = event.clientX; pointer.y = event.clientY; requestDraw();
      return;
    }
    const [px, py] = local(event), next = hitTest(px, py);
    const changed = next.node !== panel.hover.node || next.row !== panel.hover.row || next.edge !== panel.hover.edge || next.pager !== panel.hover.pager || next.band !== panel.hover.band;
    panel.hover = next;
    canvas.style.cursor = pressable(next) ? 'pointer' : '';
    if (next.node < 0 && next.edge < 0 && next.band < 0) hideTooltip();
    else if (menu.hidden && (changed || tooltip.hidden)) { if (buildTooltip()) placeTooltip(px, py); else hideTooltip(); }
    else if (menu.hidden && next.node < 0) placeTooltip(px, py);
    if (changed) requestDraw();
  });
  canvas.addEventListener('pointerleave', () => { if (pointer.down) return; panel.hover = noHover(); hideTooltip(); requestDraw(); });
  canvas.addEventListener('pointerup', event => {
    if (!pointer.down) return;
    pointer.down = false;
    if (pointer.moved || !panel.layout) return;
    const [px, py] = local(event), hit = hitTest(px, py);
    if (hit.band >= 0) { showRealm(panel.layout.lanes[hit.band].key); return; }
    if (hit.pager) { setPage(hit.node, firstRow(hit.node) + hit.pager * FLOW_GRAPH_CARD.page); return; }
    if (hit.node >= 0) { selectCard(hit.node, {reveal: false, row: hit.row}); return; }
    if (hit.edge >= 0) { const edge = panel.display.edges[hit.edge]; selectCard(edge.from, {reveal: false, row: card(edge.from).rows.findIndex(row => row.edge === hit.edge)}); return; }
    clearSelection();
  });
  canvas.addEventListener('dblclick', event => {
    const [px, py] = local(event), hit = hitTest(px, py);
    if (hit.node < 0 || hit.pager) return;
    if (hit.row >= 0) follow(hit.node, hit.row); else activate(hit.node);
  });
  canvas.addEventListener('contextmenu', event => {
    const [px, py] = local(event), hit = hitTest(px, py);
    if (hit.node < 0) return;
    event.preventDefault();
    openMenu(hit.node, px, py, hit.row);
  });
  canvas.addEventListener('wheel', event => {
    if (!panel.layout) return;
    event.preventDefault(); hideTooltip(); closeMenu(false);
    if (event.ctrlKey || event.metaKey) { const [px, py] = local(event); zoomAt(Math.exp(-event.deltaY * 0.01), px, py); }
    else { panel.view.x += event.deltaX / panel.view.z; panel.view.y += event.deltaY / panel.view.z; requestDraw(); }
  }, {passive: false});
  /** The drawn card at the top left, which the first arrow key selects. */
  function topLeftCard() {
    let first = -1;
    for (let index = 0; index < panel.display.nodes.length; index += 1) {
      if (!Number.isFinite(panel.layout.x[index])) continue;
      if (first < 0 || panel.layout.y[index] < panel.layout.y[first] || (panel.layout.y[index] === panel.layout.y[first] && panel.layout.x[index] < panel.layout.x[first])) first = index;
    }
    return first;
  }
  function move(dx, dy) {
    if (!panel.display?.nodes.length) return;
    if (panel.selected < 0 || !Number.isFinite(panel.layout.x[panel.selected])) { const first = topLeftCard(); if (first >= 0) selectCard(first); return; }
    const from = nodeBox(panel.selected), cx = from.x + from.w / 2, cy = from.y + from.h / 2;
    let best = -1, bestScore = Infinity;
    for (let index = 0; index < panel.display.nodes.length; index += 1) {
      if (index === panel.selected || !Number.isFinite(panel.layout.x[index])) continue;
      const ddx = panel.layout.x[index] + panel.layout.w[index] / 2 - cx, ddy = panel.layout.y[index] + panel.layout.h[index] / 2 - cy;
      const along = dx ? ddx * dx : ddy * dy, across = dx ? Math.abs(ddy) : Math.abs(ddx);
      if (along <= 1) continue;
      const score = along + across * 2.5;
      if (score < bestScore) { bestScore = score; best = index; }
    }
    if (best >= 0) selectCard(best);
  }
  const ARROWS = Object.freeze({ArrowDown: [0, 1], ArrowUp: [0, -1], ArrowLeft: [-1, 0], ArrowRight: [1, 0]});
  function pan(dx, dy) {
    panel.view = {...panel.view, x: panel.view.x + dx * 80 / panel.view.z, y: panel.view.y + dy * 80 / panel.view.z};
    requestDraw();
  }
  /** Enter: follow the chosen call, as in a disassembler; on the card itself,
   * open the function or expand the chain. */
  function followOrActivate() {
    if (panel.selectedRow >= 0 && card(panel.selected).rows[panel.selectedRow]?.edge >= 0) follow(panel.selected, panel.selectedRow);
    else activate(panel.selected);
  }
  function openMenuAtSelection() {
    if (!Number.isFinite(panel.layout.x[panel.selected])) return;
    const box = nodeBox(panel.selected), rowY = panel.selectedRow >= 0 ? rowTop(panel.selected, box, panel.selectedRow) + FLOW_GRAPH_CARD.row : box.y + 24;
    openMenu(panel.selected, (box.x + Math.min(box.w, 140) - panel.view.x) * panel.view.z, (rowY - panel.view.y) * panel.view.z, panel.selectedRow);
  }
  function focusFind() {
    filter.focus();
    filter.select();
  }
  function toggleMinimap() {
    panel.minimapPref = !miniShown();
    host.toggleAttribute('data-minimap-off', !panel.minimapPref);
    requestDraw();
  }
  function clearOrClose() {
    if (panel.selected >= 0 || panel.highlight) clearSelection();
    else setDetails(false);
  }
  /** What a key does on the canvas, or null when it does nothing here and
   * goes on to the host. Letters are the same with Shift; Command, Control
   * and Option belong to the app, except Option+Left. */
  function keyAction(event) {
    const key = event.key, chosen = panel.selected >= 0;
    if (key === 'ArrowLeft' && event.altKey) return back;
    if (key === 'ContextMenu' || (key === 'F10' && event.shiftKey)) return chosen ? openMenuAtSelection : null;
    if (event.metaKey || event.ctrlKey || event.altKey) return null;
    if (ARROWS[key]) return event.shiftKey ? () => pan(...ARROWS[key]) : () => move(...ARROWS[key]);
    switch (key.length === 1 ? key.toLowerCase() : key) {
      case 'Backspace': return back;
      case 'Escape': return chosen || panel.highlight || panel.detailsOpen ? clearOrClose : null;
      case '+': case '=': return () => zoomAt(1.25);
      case '-': case '_': return () => zoomAt(0.8);
      case '0': return fit;
      case '/': return focusFind;
      case 'i': return () => setDetails(!panel.detailsOpen);
      case 'm': return toggleMinimap;
      case 'v': return panel.highlight || panel.lineageOn ? () => setLineage(!panel.lineageOn) : null;
      case ' ': return chosen ? () => toggleChain(panel.selected) : null;
      case 'Enter': return chosen ? followOrActivate : null;
      case 'j': return chosen ? () => stepRow(1) : null;
      case 'k': return chosen ? () => stepRow(-1) : null;
      case 'u': return chosen ? () => toCaller(panel.selected) : null;
      case 'f': return chosen ? () => centerOn(panel.selected) : null;
      case 'o': return chosen && canOpen(panel.display.nodes[panel.selected]) ? () => open(panel.display.nodes[panel.selected]) : null;
      case 's': return chosen && panel.selectedRow >= 0 ? () => copy(callSite(panel.selected, panel.selectedRow), 'Call site') : null;
      case 'c': return chosen ? () => copy(flowGraphNodeName(panel.display.nodes[panel.selected]), 'Name') : null;
      case 'l': return chosen ? () => copy(flowGraphNodeLocation(panel.display.nodes[panel.selected]), 'Location') : null;
      default: return null;
    }
  }
  canvas.addEventListener('keydown', event => {
    // The host's chords are its own, checked before any of the canvas's.
    if (!panel.layout || hostKeys(event)) return;
    hideTooltip();
    // An open key closes before Escape does anything else.
    if (event.key === 'Escape' && status.hasAttribute('data-key-open')) {
      setKey(false);
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    const action = keyAction(event);
    if (!action) return;
    event.preventDefault();
    event.stopPropagation();
    action();
  });
}
