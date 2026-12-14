/* Flow graph minimap and viewport, a part of the flow graph view
 * (createFlowGraphPanel in flow_graph.js): the minimap, and where the view
 * starts, fits, zooms and centres. `panel` is the view's shared state (see
 * flow_graph.js). */
function createFlowGraphViewport(panel) {
  const {host, canvas, heading, tools, minimap, miniCtx, requestDraw, drawerWidth} = panel;
  // Made by a later part, so looked up when called.
  const nodeBox = (...args) => panel.nodeBox(...args);
  const realmHue = (...args) => panel.realmHue(...args);
  const hideTooltip = (...args) => panel.hideTooltip(...args);

  // Minimap ----------------------------------------------------------------
  const miniShown = () => panel.minimapPref ?? panel.cssW >= FLOW_GRAPH_MINIMAP_MIN_W;
  /** The minimap's box on the stage, while it shows. */
  const miniRect = () => (miniShown() && !host.hasAttribute('data-all-in-view') && minimap.offsetWidth
    ? {left: minimap.offsetLeft ?? panel.cssW, top: minimap.offsetTop ?? panel.cssH, w: minimap.offsetWidth, h: minimap.offsetHeight} : null);
  /** A canvas the size of the minimap's backing store. */
  function miniLayer(previous) {
    const layer = previous ?? document.createElement('canvas');
    layer.width = minimap.width; layer.height = minimap.height;
    return layer;
  }
  /** Strokes each route of `edges` (indexes, all when null) as its points,
   * one path per edge family. */
  function miniRoutes(g, edges, scale, ox, oy) {
    const P = panel.layout.routes, S = panel.layout.routeStart, paths = new Map();
    const add = e => {
      if (S[e] === S[e + 1]) return;
      const family = flowGraphEdgeFamily(panel.display.edges[e]);
      if (!paths.has(family)) paths.set(family, []);
      paths.get(family).push(e);
    };
    if (edges) for (const e of edges) add(e); else for (let e = 0; e < panel.display.edges.length; e += 1) add(e);
    paths.forEach((list, family) => {
      g.strokeStyle = panel.tokens.edge[family] ?? panel.tokens.edge.call; g.beginPath();
      for (const e of list) for (let i = S[e]; i < S[e + 1]; i += 1) { const px = ox + P[2 * i] * scale, py = oy + P[2 * i + 1] * scale; if (i === S[e]) g.moveTo(px, py); else g.lineTo(px, py); }
      g.stroke();
    });
  }
  function miniCards(g, indexes, scale, ox, oy) {
    for (const index of indexes) {
      if (!Number.isFinite(panel.layout.x[index])) continue;
      g.fillStyle = panel.tokens.kind[panel.display.nodes[index].kind] ?? panel.tokens.faint;
      g.fillRect(ox + panel.layout.x[index] * scale, oy + panel.layout.y[index] * scale, Math.max(1.5, panel.layout.w[index] * scale), Math.max(1.5, panel.layout.h[index] * scale));
    }
  }
  function drawMinimap() {
    // The minimap is for a graph larger than the view.
    const inView = panel.view.x <= 0 && panel.view.y <= 0 && panel.view.x + panel.cssW / panel.view.z >= panel.layout.width && panel.view.y + panel.cssH / panel.view.z >= panel.layout.height;
    host.toggleAttribute('data-all-in-view', inView);
    if (!miniCtx || !miniShown() || inView) return;
    // The minimap takes the graph's shape: a tall graph gets a tall column,
    // like a disassembler's overview, a wide one a short strip.
    const shape = panel.layout.width / Math.max(1, panel.layout.height), maxW = Math.max(72, Math.min(170, panel.cssW * 0.16)), maxH = Math.max(80, Math.min(440, panel.cssH * 0.55, panel.cssH - topInset() - 40));
    const wantW = Math.round(Math.max(72, Math.min(maxW, maxH * shape))), wantH = Math.round(Math.max(60, Math.min(maxH, wantW / shape)));
    if (minimap.style.width !== `${wantW}px`) minimap.style.width = `${wantW}px`;
    if (minimap.style.height !== `${wantH}px`) minimap.style.height = `${wantH}px`;
    const mw = minimap.clientWidth || wantW, mh = minimap.clientHeight || wantH;
    if (!mw || !mh) return;
    const ratio = Math.min(window.devicePixelRatio || 1, 2);
    if (minimap.width !== Math.round(mw * ratio) || minimap.height !== Math.round(mh * ratio)) { minimap.width = Math.round(mw * ratio); minimap.height = Math.round(mh * ratio); panel.miniKey = ''; }
    const scale = Math.min((mw - 12) / panel.layout.width, (mh - 12) / panel.layout.height), ox = (mw - panel.layout.width * scale) / 2, oy = (mh - panel.layout.height * scale) / 2;
    panel.miniFit = {scale, ox, oy};
    // The base (bands, routes, cards) changes with the layout, the theme and
    // the size; what the lit stack, Find and the mark show is a layer over
    // it; the selection and the view box are drawn each frame.
    const key = `${mw}x${mh}@${ratio}`;
    if (key !== panel.miniKey || panel.miniBase?.layout !== panel.layout || panel.miniBase?.tokens !== panel.tokens) {
      panel.miniKey = key; panel.miniHighlightKey = '';
      const canvasLayer = miniLayer(panel.miniBase?.canvas), g = canvasLayer.getContext?.('2d');
      if (!g) return;
      panel.miniBase = {canvas: canvasLayer, layout: panel.layout, tokens: panel.tokens};
      g.setTransform(ratio, 0, 0, ratio, 0, 0); g.clearRect(0, 0, mw, mh);
      panel.layout.lanes.forEach(lane => {
        const hue = realmHue(lane.key);
        g.globalAlpha = Math.min(1, panel.tokens.alpha.band * 2); g.fillStyle = hue; g.fillRect(ox + lane.x * scale, oy + lane.y * scale, lane.w * scale, lane.h * scale);
        g.globalAlpha = Math.min(1, panel.tokens.alpha.bandLine + 0.1); g.strokeStyle = hue; g.lineWidth = 1; g.strokeRect(ox + lane.x * scale, oy + lane.y * scale, lane.w * scale, lane.h * scale);
      });
      g.globalAlpha = 0.5; g.lineWidth = 1;
      miniRoutes(g, null, scale, ox, oy);
      miniCards(g, panel.display.nodes.keys(), scale, ox, oy);
      g.globalAlpha = 1;
    }
    const lit = panel.highlight || panel.matches.length || panel.markTarget;
    if (lit && (panel.miniHighlightKey !== key || panel.miniLit?.highlight !== panel.highlight || panel.miniLit?.matchSet !== panel.matchSet || panel.miniLit?.markTarget !== panel.markTarget || panel.miniLit?.base !== panel.miniBase)) {
      panel.miniHighlightKey = key;
      const canvasLayer = miniLayer(panel.miniLit?.canvas), g = canvasLayer.getContext?.('2d');
      panel.miniLit = {canvas: canvasLayer, highlight: panel.highlight, matchSet: panel.matchSet, markTarget: panel.markTarget, base: panel.miniBase};
      if (g) {
        g.setTransform(ratio, 0, 0, ratio, 0, 0); g.clearRect(0, 0, mw, mh);
        if (panel.highlight) {
          // Off the lit stack everything recedes under a veil.
          g.globalAlpha = 0.62; g.fillStyle = panel.tokens.bg; g.fillRect(0, 0, mw, mh);
          g.globalAlpha = 0.95; g.lineWidth = 1.6; miniRoutes(g, panel.highlight.edges, scale, ox, oy);
          g.globalAlpha = 0.85; miniCards(g, panel.highlight.nodes, scale, ox, oy);
        }
        g.globalAlpha = 1; g.lineWidth = 1.2;
        const ring = (index, color) => {
          if (!Number.isFinite(panel.layout.x[index])) return;
          g.strokeStyle = color; g.strokeRect(ox + panel.layout.x[index] * scale - 1, oy + panel.layout.y[index] * scale - 1, Math.max(1.5, panel.layout.w[index] * scale) + 2, Math.max(1.5, panel.layout.h[index] * scale) + 2);
        };
        for (const index of panel.matches) ring(index, panel.tokens.accent);
        if (panel.markTarget) ring(panel.markTarget.index, panel.tokens.mark);
      }
    }
    miniCtx.setTransform(1, 0, 0, 1, 0, 0); miniCtx.clearRect(0, 0, minimap.width, minimap.height); miniCtx.drawImage(panel.miniBase.canvas, 0, 0);
    if (lit && panel.miniLit) miniCtx.drawImage(panel.miniLit.canvas, 0, 0);
    miniCtx.setTransform(ratio, 0, 0, ratio, 0, 0);
    if (panel.selected >= 0 && Number.isFinite(panel.layout.x[panel.selected])) {
      miniCtx.globalAlpha = 1; miniCtx.strokeStyle = panel.tokens.kind[panel.display.nodes[panel.selected].kind] ?? panel.tokens.accent; miniCtx.lineWidth = 1.6;
      miniCtx.strokeRect(ox + panel.layout.x[panel.selected] * scale - 1.5, oy + panel.layout.y[panel.selected] * scale - 1.5, Math.max(1.5, panel.layout.w[panel.selected] * scale) + 3, Math.max(1.5, panel.layout.h[panel.selected] * scale) + 3);
    }
    // The view box, clipped to the graph so a view wider or taller than the
    // graph still shows as a box.
    const x0 = Math.max(ox - 3, ox + panel.view.x * scale), y0 = Math.max(oy - 3, oy + panel.view.y * scale);
    const x1 = Math.min(ox + panel.layout.width * scale + 3, ox + (panel.view.x + panel.cssW / panel.view.z) * scale), y1 = Math.min(oy + panel.layout.height * scale + 3, oy + (panel.view.y + panel.cssH / panel.view.z) * scale);
    const vx = Math.min(x0, x1 - 4), vy = Math.min(y0, y1 - 4), vw = Math.max(4, x1 - x0), vh = Math.max(4, y1 - y0);
    miniCtx.fillStyle = panel.tokens.viewport; miniCtx.globalAlpha = 0.08; miniCtx.fillRect(vx, vy, vw, vh); miniCtx.globalAlpha = 1;
    miniCtx.strokeStyle = panel.tokens.viewport; miniCtx.lineWidth = 1.5; miniCtx.strokeRect(vx + 0.75, vy + 0.75, Math.max(2, vw - 1.5), Math.max(2, vh - 1.5));
  }
  const miniPointer = {down: false};
  const miniJump = event => {
    if (!panel.miniFit || !panel.layout) return;
    const rect = minimap.getBoundingClientRect(), gx = (event.clientX - rect.left - panel.miniFit.ox) / panel.miniFit.scale, gy = (event.clientY - rect.top - panel.miniFit.oy) / panel.miniFit.scale;
    panel.view.x = gx - panel.cssW / panel.view.z / 2; panel.view.y = gy - panel.cssH / panel.view.z / 2; requestDraw();
  };
  minimap.addEventListener('pointerdown', event => { miniPointer.down = true; minimap.setPointerCapture?.(event.pointerId); miniJump(event); event.preventDefault(); });
  minimap.addEventListener('pointermove', event => { if (miniPointer.down) miniJump(event); });
  minimap.addEventListener('pointerup', () => { miniPointer.down = false; canvas.focus({preventScroll: true}); });

  // View -------------------------------------------------------------------
  /** Screen room the floating heading and tools take at the top. */
  const topInset = () => Math.max(56, (tools.offsetTop ?? 0) + (tools.offsetHeight ?? 0), (heading.offsetTop ?? 0) + (heading.offsetHeight ?? 0)) + 12;
  /** The zoom and position that show the whole graph under the heading,
   * centred: as small as that takes, since below the box zoom the session
   * is drawn as one block per realm. */
  function fitted(cap = 1) {
    const inset = topInset(), room = Math.max(40, panel.cssH - inset - 16);
    const z = Math.min(cap, (panel.cssW - 32) / panel.layout.width, room / panel.layout.height);
    return {z, x: (panel.layout.width - panel.cssW / z) / 2, y: (panel.layout.height - room / z) / 2 - inset / z};
  }
  /** The least zoom: the shared floor, or below it what fits the graph. */
  const zoomFloor = () => Math.min(GRAPH_ZOOM.min, panel.layout && panel.cssW > 1 ? fitted().z * 0.8 : GRAPH_ZOOM.min);
  /** The canvas's right edge short of a Details drawer over it, which a
   * label stops at instead of running under. */
  const openEdge = () => freeArea().right + 8;
  /** The part of the stage a card can be shown in: under the heading, above
   * a Details sheet, and clear of the minimap. */
  function freeArea() {
    const drawer = drawerWidth(), box = miniRect(), mini = box ? {w: box.w + 14, h: box.h + 14} : null;
    return {top: topInset(), bottom: panel.cssH - 8, left: 8, right: panel.cssW - drawer - 8, mini: drawer ? null : mini};
  }
  /** First view: the whole graph when its rows stay legible; else reading
   * size at the top of the first band, the full width in view when it fits,
   * so a tall session reads from its top down like a CFG. A card the left
   * edge would cut is shown whole. */
  function start() {
    if (!panel.layout || panel.cssW <= 1) { panel.needsStart = true; return; }
    const whole = fitted();
    if (whole.z >= FLOW_GRAPH_TEXT_ZOOM) { panel.view = whole; requestDraw(); return; }
    const room = Math.max(120, panel.cssW - 32 - (miniShown() ? Math.max(72, Math.min(170, panel.cssW * 0.16)) + 14 : 0)), first = panel.layout.lanes[0];
    panel.view.z = Math.min(1, room / panel.layout.width);
    if (panel.view.z >= FLOW_GRAPH_START_ZOOM) panel.view.x = panel.layout.width / 2 - (16 + room / 2) / panel.view.z;
    else {
      panel.view.z = FLOW_GRAPH_START_ZOOM;
      let best = -1;
      panel.display.nodes.forEach((node, index) => {
        if (node.context !== first?.key || panel.layout.layer[index] !== 0 || !Number.isFinite(panel.layout.x[index])) return;
        if (best < 0 || (node.hits ?? 0) > (panel.display.nodes[best].hits ?? 0)) best = index;
      });
      const at = best >= 0 ? panel.layout.x[best] + panel.layout.w[best] / 2 : panel.layout.width / 2;
      panel.view.x = Math.max(-16, Math.min(at - (16 + room / 2) / panel.view.z, panel.layout.width - panel.cssW / panel.view.z));
    }
    panel.view.y = (first ? first.y : 0) - (topInset() + 4) / panel.view.z;
    const edge = panel.view.x + 8 / panel.view.z, bottom = panel.view.y + panel.cssH / panel.view.z;
    let left = Infinity;
    for (let index = 0; index < panel.display.nodes.length; index += 1) {
      const x = panel.layout.x[index];
      if (x < edge && x + panel.layout.w[index] > edge && panel.layout.y[index] < bottom && panel.layout.y[index] + panel.layout.h[index] > panel.view.y) left = Math.min(left, x);
    }
    if (left < Infinity) panel.view.x = left - 16 / panel.view.z;
    requestDraw();
  }

  function zoomAt(factor, cx = panel.cssW / 2, cy = panel.cssH / 2) {
    const z = Math.min(GRAPH_ZOOM.max, Math.max(zoomFloor(), panel.view.z * factor)), gx = panel.view.x + cx / panel.view.z, gy = panel.view.y + cy / panel.view.z;
    panel.view = {x: gx - cx / z, y: gy - cy / z, z};
    hideTooltip();
    requestDraw();
  }
  function centerOn(index) {
    if (!Number.isFinite(panel.layout?.x[index])) return;
    const box = nodeBox(index), area = freeArea();
    if (panel.view.z < FLOW_GRAPH_TEXT_ZOOM) panel.view.z = 0.95;
    const midX = (area.left + area.right - (area.mini ? area.mini.w : 0)) / 2, midY = (area.top + area.bottom) / 2;
    panel.view.x = box.x + box.w / 2 - midX / panel.view.z; panel.view.y = box.y + Math.min(box.h, (area.bottom - area.top) / panel.view.z * 0.6) / 2 - midY / panel.view.z; requestDraw();
  }
  function ensureVisible(index) {
    if (!Number.isFinite(panel.layout?.x[index])) return;
    const box = nodeBox(index), area = freeArea(), margin = 24;
    const sx = (box.x - panel.view.x) * panel.view.z, sy = (box.y - panel.view.y) * panel.view.z, sw = box.w * panel.view.z, sh = Math.min(box.h, 120) * panel.view.z;
    const underMini = area.mini && sx + sw > panel.cssW - area.mini.w && sy + sh > area.bottom - area.mini.h;
    if (sx - margin < area.left || sy - margin < area.top || sx + sw + margin > area.right || sy + sh + margin > area.bottom || underMini || panel.view.z < FLOW_GRAPH_SKETCH_ZOOM) centerOn(index);
    else requestDraw();
  }
  function showRealm(key) {
    const members = panel.display ? panel.display.nodes.map((node, index) => (node.context === key && Number.isFinite(panel.layout.x[index]) ? index : -1)).filter(index => index >= 0) : [];
    if (members.length) { showCards(members); canvas.focus({preventScroll: true}); }
  }
  /** Fits a set of cards when they fit at a legible zoom and says so; else
   * shows the top of the set at reading size and returns false, so a caller
   * can centre the card that matters instead. */
  function showCards(indexes) {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const index of indexes) {
      if (!Number.isFinite(panel.layout.x[index])) continue;
      const box = nodeBox(index); x0 = Math.min(x0, box.x); y0 = Math.min(y0, box.y); x1 = Math.max(x1, box.x + box.w); y1 = Math.max(y1, box.y + box.h);
    }
    if (x0 === Infinity) return false;
    const area = freeArea(), roomW = area.right - area.left - 32 - (area.mini ? area.mini.w : 0), roomH = area.bottom - area.top - 24;
    const z = Math.min(1, roomW / (x1 - x0 + 40), roomH / (y1 - y0 + 40));
    if (z >= 0.66) { panel.view.z = z; panel.view.x = (x0 + x1) / 2 - (area.left + roomW / 2 + 16) / z; panel.view.y = (y0 + y1) / 2 - (area.top + roomH / 2 + 12) / z; requestDraw(); return true; }
    panel.view.z = FLOW_GRAPH_START_ZOOM; panel.view.x = (x0 + x1) / 2 - (area.left + roomW / 2 + 16) / panel.view.z; panel.view.y = y0 - (area.top + 24) / panel.view.z;
    requestDraw();
    return false;
  }

  return {miniShown, miniRect, drawMinimap, topInset, fitted, openEdge, freeArea, start, zoomAt, centerOn, ensureVisible, showRealm, showCards};
}
