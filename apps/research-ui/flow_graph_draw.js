/* Flow graph drawing, a part of the flow graph view (createFlowGraphPanel in
 * flow_graph.js): the geometry of the laid-out cards and routes, the canvas
 * at each zoom (rows, a sketch, boxes, a block per realm) and the realm
 * labels. `panel` is the view's shared state (see flow_graph.js). */
function createFlowGraphDrawing(panel) {
  const {host, canvas, zoomLabel, minimap, ctx, setPillFont, clearLetterSpacing, pages, ROUTE, requestDraw, miniShown, miniRect, drawMinimap,
    topInset, openEdge} = panel;
  // Made by a later part, so looked up when called.
  const cardKey = (...args) => panel.cardKey(...args);

  // Geometry ---------------------------------------------------------------
  const nodeBox = index => ({x: panel.layout.x[index], y: panel.layout.y[index], w: panel.layout.w[index], h: panel.layout.h[index]});
  const visibleBox = (x, y, w, h) => x < panel.view.x + panel.cssW / panel.view.z && x + w > panel.view.x && y < panel.view.y + panel.cssH / panel.view.z && y + h > panel.view.y;
  /** The top of a card's row slot: its rows in view, then the pager. */
  const slotTop = (box, slot) => box.y + FLOW_GRAPH_CARD.head + FLOW_GRAPH_CARD.location + FLOW_GRAPH_CARD.gap + slot * FLOW_GRAPH_CARD.row;
  /** The first row a card shows, and the top of one of its rows. */
  const firstRow = index => (card(index).paged ? pages.get(cardKey(index)) ?? 0 : 0);
  const rowTop = (index, box, row) => slotTop(box, row - firstRow(index));
  /** Pages a card so `row` shows; says whether its page changed. */
  function showRow(index, row) {
    const item = card(index), page = FLOW_GRAPH_CARD.page;
    if (!item.paged || row < 0) return false;
    const first = firstRow(index);
    if (row >= first && row < first + page) return false;
    setPage(index, Math.floor(row / page) * page);
    return true;
  }
  function setPage(index, first) {
    const total = card(index).rows.length, page = FLOW_GRAPH_CARD.page;
    pages.set(cardKey(index), Math.max(0, Math.min(first, Math.floor((total - 1) / page) * page)));
    requestDraw();
  }
  const screenOf = index => ({x: (panel.layout.x[index] - panel.view.x) * panel.view.z, y: (panel.layout.y[index] - panel.view.y) * panel.view.z});
  const onScreen = index => Number.isFinite(panel.layout?.x[index]) && visibleBox(panel.layout.x[index], panel.layout.y[index], panel.layout.w[index], panel.layout.h[index]);
  /** Moves the view so card `index` is at screen point `at`. */
  function keepOnScreen(index, at) {
    panel.view.x = panel.layout.x[index] - at.x / panel.view.z; panel.view.y = panel.layout.y[index] - at.y / panel.view.z;
    requestDraw();
  }
  /** The card nearest the middle of the view, or -1. */
  function middleCard() {
    const cx = panel.view.x + panel.cssW / panel.view.z / 2, cy = panel.view.y + panel.cssH / panel.view.z / 2;
    let best = -1, distance = Infinity;
    for (let index = 0; index < panel.display.nodes.length; index += 1) {
      if (!onScreen(index)) continue;
      const d = Math.hypot(panel.layout.x[index] + panel.layout.w[index] / 2 - cx, panel.layout.y[index] + panel.layout.h[index] / 2 - cy);
      if (d < distance) { distance = d; best = index; }
    }
    return best;
  }
  /** Drops what was measured from the layout on screen. */
  function invalidateGeometry() {
    panel.edgeBounds = null; panel.edgeFlat = []; edgeOrder = null; panel.overview = null; panel.miniKey = ''; panel.miniHighlightKey = '';
  }
  function boundsOfEdges() {
    if (panel.edgeBounds) return panel.edgeBounds;
    const count = panel.display.edges.length, bounds = new Float32Array(count * 4), P = panel.layout.routes, S = panel.layout.routeStart;
    for (let e = 0; e < count; e += 1) {
      let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
      for (let i = S[e]; i < S[e + 1]; i += 1) { const x = P[2 * i], y = P[2 * i + 1]; if (x < x0) x0 = x; if (x > x1) x1 = x; if (y < y0) y0 = y; if (y > y1) y1 = y; }
      const at = e * 4;
      bounds[at] = x0; bounds[at + 1] = y0; bounds[at + 2] = x1; bounds[at + 3] = y1;
    }
    return (panel.edgeBounds = bounds);
  }
  // A lineage reads left to right: its curves leave and arrive sideways.
  const sideways = () => panel.layout?.direction === 'right';
  /** Points along a route, curves flattened, for hit tests. */
  function flatRoute(e) {
    if (panel.edgeFlat[e]) return panel.edgeFlat[e];
    const P = panel.layout.routes, T = panel.layout.routeTypes, S = panel.layout.routeStart, out = [], across = sideways();
    for (let i = S[e]; i < S[e + 1]; i += 1) {
      const x = P[2 * i], y = P[2 * i + 1];
      if (i > S[e] && T[i] === ROUTE.CURVE) {
        const px = P[2 * i - 2], py = P[2 * i - 1];
        if (across) { const mid = (px + x) / 2; out.push(mid, py, mid, y, x, y); } else { const mid = (py + y) / 2; out.push(px, mid, x, mid, x, y); }
      }
      else out.push(x, y);
    }
    return (panel.edgeFlat[e] = out);
  }
  /** The canvas path of an edge's route: curves with vertical tangents
   * between layers (sideways in a lineage), straight runs past waypoints,
   * rounded corners. */
  function tracePath(e) {
    const P = panel.layout.routes, T = panel.layout.routeTypes, S = panel.layout.routeStart, start = S[e], end = S[e + 1], across = sideways();
    for (let i = start; i < end; i += 1) {
      const x = P[2 * i], y = P[2 * i + 1];
      if (i === start) { ctx.moveTo(x, y); continue; }
      const px = P[2 * i - 2], py = P[2 * i - 1];
      if (T[i] === ROUTE.CURVE) {
        // Down, across at mid-gap and down again, corners rounded: the same
        // shape Triskel's waypoints take; across, down and across sideways.
        if (across) {
          if (Math.abs(y - py) < 0.5) { ctx.lineTo(x, y); continue; }
          const mid = (px + x) / 2, radius = Math.max(0.1, Math.min(12, Math.abs(y - py) / 2, Math.abs(x - px) / 4));
          ctx.arcTo(mid, py, mid, y, radius); ctx.arcTo(mid, y, x, y, radius); ctx.lineTo(x, y);
          continue;
        }
        if (Math.abs(x - px) < 0.5) { ctx.lineTo(x, y); continue; }
        const mid = (py + y) / 2, radius = Math.max(0.1, Math.min(12, Math.abs(x - px) / 2, Math.abs(y - py) / 4));
        ctx.arcTo(px, mid, x, mid, radius); ctx.arcTo(x, mid, x, y, radius); ctx.lineTo(x, y);
      }
      else if (T[i] === ROUTE.CORNER && i + 1 < end) {
        const nx = P[2 * i + 2], ny = P[2 * i + 3];
        const radius = Math.max(0.1, Math.min(10, Math.hypot(x - px, y - py) / 2, Math.hypot(nx - x, ny - y) / 2));
        ctx.arcTo(x, y, nx, ny, radius);
      } else ctx.lineTo(x, y);
    }
  }
  /** The direction an edge arrives in, for its arrowhead. */
  function arrival(e) {
    const P = panel.layout.routes, T = panel.layout.routeTypes, end = panel.layout.routeStart[e + 1] - 1;
    const x = P[2 * end], y = P[2 * end + 1], px = P[2 * end - 2], py = P[2 * end - 1];
    if (T[end] === ROUTE.CURVE) return sideways() ? {x, y, dx: Math.sign(x - px) || 1, dy: 0} : {x, y, dx: 0, dy: Math.sign(y - py) || 1};
    const length = Math.hypot(x - px, y - py) || 1;
    return {x, y, dx: (x - px) / length, dy: (y - py) / length};
  }
  // Drawing ----------------------------------------------------------------
  /** 2: rows; 1: a sketch of them; 0: boxes; -1: a block per realm. */
  const lodNow = () => panel.view.z >= FLOW_GRAPH_TEXT_ZOOM ? 2 : panel.view.z >= FLOW_GRAPH_SKETCH_ZOOM ? 1 : panel.view.z >= FLOW_GRAPH_BAND_ZOOM ? 0 : -1;
  const realmHue = key => panel.tokens.realm[((Number(key) || 0) % FLOW_GRAPH_REALM_HUES + FLOW_GRAPH_REALM_HUES) % FLOW_GRAPH_REALM_HUES] ?? panel.tokens.faint;
  /** A card is drawn undimmed when the lit stack walks it, Find matched it
   * or it is the selection. */
  const dimmed = index => Boolean(panel.highlight) && index !== panel.selected && !panel.highlight.nodes.has(index) && !panel.matchSet.has(index);
  // The cards and edges the last frame drew, which hit tests look through.
  const shownCards = [], shownEdges = [];
  function draw() {
    if (!ctx || !panel.visible) return;
    ctx.setTransform(panel.dpr, 0, 0, panel.dpr, 0, 0); ctx.fillStyle = panel.tokens.bg; ctx.fillRect(0, 0, panel.cssW, panel.cssH);
    shownCards.length = 0; shownEdges.length = 0;
    if (!panel.layout || !panel.display || panel.layout.x.length !== panel.display.nodes.length) return;
    host.toggleAttribute('data-minimap-off', !miniShown());
    ctx.setTransform(panel.dpr * panel.view.z, 0, 0, panel.dpr * panel.view.z, -panel.view.x * panel.view.z * panel.dpr, -panel.view.y * panel.view.z * panel.dpr);
    const lod = lodNow();
    if (lod < 0) drawOverview();
    else {
      drawBands();
      drawEdges();
      // A realm's name sits under the cards at its home corner; pinned under
      // the heading it is drawn at screen size, where no card is under it.
      if (lod === 2) drawBandLabels();
      for (let index = 0; index < panel.display.nodes.length; index += 1) if (visibleBox(panel.layout.x[index] - 8, panel.layout.y[index] - 26, panel.layout.w[index] + 16, panel.layout.h[index] + 34)) shownCards.push(index);
      // A soft lift under each card while few are in view; a dense view skips it.
      const lift = lod === 2 && shownCards.length <= 160;
      for (const index of shownCards) drawCard(index, nodeBox(index), lod, lift);
      ctx.setTransform(panel.dpr, 0, 0, panel.dpr, 0, 0);
      if (lod === 1) drawScreenTitles();
      if (lod === 2) drawPinnedLabels(); else drawScreenBandLabels();
    }
    ctx.setTransform(panel.dpr, 0, 0, panel.dpr, 0, 0);
    const percent = panel.view.z * 100;
    // Two significant digits below 1%, where Fit on a large session goes.
    zoomLabel.textContent = `${percent >= 10 ? Math.round(percent) : percent >= 1 ? percent.toFixed(1) : Number(percent.toPrecision(2))}%`;
    drawMinimap();
  }

  /** Each realm is a full-width band with a faint tint of its own. */
  function drawBands() {
    panel.layout.lanes.forEach(lane => {
      if (!visibleBox(lane.x, lane.y, lane.w, lane.h)) return;
      const hue = realmHue(lane.key);
      ctx.beginPath(); graphRoundedRect(ctx, lane.x, lane.y, lane.w, lane.h, 14);
      ctx.globalAlpha = panel.tokens.alpha.band; ctx.fillStyle = hue; ctx.fill();
      ctx.globalAlpha = panel.tokens.alpha.bandLine; ctx.strokeStyle = hue; ctx.lineWidth = 1 / panel.view.z; ctx.stroke();
      ctx.globalAlpha = 1;
    });
  }

  /** Per band of the drawn layout: its cards and the distinct requests they
   * made, and the calls between bands bundled per pair of bands, heaviest
   * first. A bundle to the next band of its column runs straight down; any
   * other runs along its heaviest call's route, which the layout keeps off
   * every card and on a line of its own. */
  function bandOverview() {
    if (panel.overview?.layout === panel.layout) return panel.overview;
    const lanes = panel.layout.lanes, at = new Map(lanes.map((lane, index) => [lane.key, index]));
    const counts = lanes.map(() => ({cards: 0, requests: new Set()}));
    panel.display.nodes.forEach((node, v) => {
      const lane = counts[at.get(node.context)];
      if (!lane || !Number.isFinite(panel.layout.x[v])) return;
      lane.cards += 1;
      if (node.kind === 'request') lane.requests.add(node.members[0]);
      for (const row of panel.display.sinkRows[v]) if (row.sink.kind === 'request') lane.requests.add(row.sink.members[0]);
    });
    const pairs = new Map();
    panel.display.edges.forEach((edge, e) => {
      if (panel.layout.routeStart[e] === panel.layout.routeStart[e + 1]) return;
      const a = at.get(panel.display.nodes[edge.from].context), b = at.get(panel.display.nodes[edge.to].context);
      if (a === b || a === undefined || b === undefined) return;
      const key = a * lanes.length + b, item = pairs.get(key) ?? {from: a, to: b, edges: 0, count: 0, edge: e, heaviest: -1};
      item.edges += 1; item.count += edge.count;
      if (edge.count > item.heaviest) { item.heaviest = edge.count; item.edge = e; }
      pairs.set(key, item);
    });
    // Bands are packed into columns in band order, and columns never share
    // an x, so the next band of a column is the next band overlapping it.
    const below = (a, b) => b === a + 1 && lanes[a].x < lanes[b].x + lanes[b].w && lanes[b].x < lanes[a].x + lanes[a].w;
    const bundles = [...pairs.values()].sort((x, y) => y.count - x.count), straight = new Uint32Array(lanes.length);
    for (const bundle of bundles) {
      bundle.straight = sideways() || below(bundle.from, bundle.to);
      if (bundle.straight) straight[bundle.from] += 1;
    }
    return (panel.overview = {layout: panel.layout, lanes: counts.map(count => ({cards: count.cards, requests: count.requests.size})), bundles, straight,
      max: bundles.reduce((most, bundle) => Math.max(most, bundle.count), 1)});
  }
  /** Below the box zoom the session is one block per realm, with its name
   * and counts, and the calls between realms bundled. */
  function drawOverview() {
    const data = bandOverview(), lanes = panel.layout.lanes, hair = 1 / panel.view.z, across = sideways();
    lanes.forEach((lane, index) => {
      const hue = realmHue(lane.key);
      ctx.beginPath(); graphRoundedRect(ctx, lane.x, lane.y, lane.w, lane.h, Math.min(10 * hair, lane.w / 2, lane.h / 2));
      ctx.globalAlpha = Math.min(1, panel.tokens.alpha.band * 3); ctx.fillStyle = hue; ctx.fill();
      ctx.globalAlpha = Math.min(1, panel.tokens.alpha.bandLine + 0.25); ctx.strokeStyle = hue; ctx.lineWidth = (panel.hover.band === index ? 2.5 : 1.2) * hair; ctx.stroke();
      ctx.globalAlpha = 1;
    });
    let right = -Infinity, left = Infinity;
    for (const lane of lanes) { right = Math.max(right, lane.x + lane.w); left = Math.min(left, lane.x); }
    const spread = new Uint32Array(lanes.length), log = Math.log(data.max + 1), color = panel.tokens.edge.cross;
    ctx.lineCap = 'round'; ctx.lineJoin = 'round'; ctx.strokeStyle = color; ctx.fillStyle = color;
    for (const bundle of data.bundles) {
      const a = lanes[bundle.from], b = lanes[bundle.to], width = (1.2 + 3 * Math.log(bundle.count + 1) / log) * hair;
      let tip;
      ctx.beginPath();
      if (across) {
        // A lineage's realms are columns in call order.
        const forward = b.x > a.x, x0 = forward ? a.x + a.w : a.x, x1 = forward ? b.x : b.x + b.w, y0 = a.y + a.h / 2, y1 = b.y + b.h / 2, mid = (x0 + x1) / 2;
        ctx.moveTo(x0, y0); ctx.bezierCurveTo(mid, y0, mid, y1, x1, y1);
        tip = {x: x1, y: y1, dx: forward ? 1 : -1, dy: 0};
      } else if (bundle.straight) {
        const lo = Math.max(a.x, b.x), hi = Math.min(a.x + a.w, b.x + b.w), x = lo + (hi - lo) * (spread[bundle.from] + 1) / (data.straight[bundle.from] + 1);
        spread[bundle.from] += 1;
        ctx.moveTo(x, a.y + a.h); ctx.lineTo(x, b.y);
        tip = {x, y: b.y, dx: 0, dy: 1};
      } else {
        const P = panel.layout.routes, first = panel.layout.routeStart[bundle.edge], last = panel.layout.routeStart[bundle.edge + 1] - 1;
        ctx.moveTo(P[2 * first], P[2 * first + 1]);
        for (let i = first + 1; i <= last; i += 1) ctx.lineTo(P[2 * i], P[2 * i + 1]);
        // The arrowhead follows the last run into the card.
        let k = last - 1;
        while (k > first && P[2 * k] === P[2 * last] && P[2 * k + 1] === P[2 * last + 1]) k -= 1;
        const dx = P[2 * last] - P[2 * k], dy = P[2 * last + 1] - P[2 * k + 1], run = Math.hypot(dx, dy) || 1;
        tip = {x: P[2 * last], y: P[2 * last + 1], dx: dx / run, dy: dy / run};
      }
      ctx.globalAlpha = 0.7; ctx.lineWidth = width; ctx.stroke();
      const size = (7 + width * panel.view.z) * hair, half = size * 0.5;
      ctx.beginPath(); ctx.moveTo(tip.x, tip.y); ctx.lineTo(tip.x - tip.dx * size - tip.dy * half, tip.y - tip.dy * size + tip.dx * half); ctx.lineTo(tip.x - tip.dx * size + tip.dy * half, tip.y - tip.dy * size - tip.dx * half); ctx.closePath(); ctx.fill();
    }
    ctx.globalAlpha = 1;
    // Names and counts at screen size, kept under the heading: inside a block
    // wide enough to hold them, else beside the bands, top to bottom, each
    // within its block's height. A label that has no room left there is the
    // band's hover.
    ctx.setTransform(panel.dpr, 0, 0, panel.dpr, 0, 0); ctx.textBaseline = 'alphabetic';
    const inset = topInset(), edge = openEdge();
    const outRight = (right - panel.view.x) * panel.view.z + 14, outLeft = (left - panel.view.x) * panel.view.z - 14;
    const outside = !across && edge - outRight >= 160 ? 'right' : !across && outLeft >= 160 ? 'left' : null;
    let below = inset;
    lanes.forEach((lane, index) => {
      const x = (lane.x - panel.view.x) * panel.view.z, y = (lane.y - panel.view.y) * panel.view.z, w = lane.w * panel.view.z, h = lane.h * panel.view.z;
      if (y > panel.cssH || y + h < inset) return;
      const counts = data.lanes[index], within = w >= 140 && h >= 16;
      // Realms of one origin are told apart by their realm, the detail's first part.
      const label = panel.model.contexts[lane.key]?.label;
      const line = [label?.detail?.split(' · ')[0], `${counts.cards.toLocaleString()} ${counts.cards === 1 ? 'card' : 'cards'}`, `${counts.requests.toLocaleString()} ${counts.requests === 1 ? 'request' : 'requests'}`].filter(Boolean).join(' · ');
      let start, room, top, two;
      if (within) {
        if (x > edge || x + w < 0) return;
        start = Math.max(x + 10, 8); room = Math.min(x + w, edge) - start - 10;
        top = Math.min(Math.max(y + 6, inset), y + h - 16); two = h >= 38 && y + h - top >= 36;
      } else {
        if (!outside) return;
        two = true;
        top = Math.max(y + h / 2 - 16, below, inset);
        if (top > y + h || top + 34 > panel.cssH) return;
        room = outside === 'right' ? edge - outRight - 12 : outLeft - 12;
        start = outside === 'right' ? outRight : outLeft - room;
        below = top + 36;
      }
      ctx.font = `600 12px ${panel.tokens.sans}`;
      const name = fitText(label?.title ?? 'Realm', room - 14);
      ctx.fillStyle = realmHue(lane.key); ctx.beginPath(); ctx.arc(start + 4, top + 8, 3.5, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = panel.tokens.text; ctx.fillText(name, start + 14, top + 12);
      if (!two) return;
      ctx.font = `11px ${panel.tokens.sans}`; ctx.fillStyle = panel.tokens.muted;
      ctx.fillText(fitText(line, room - 14), start + 14, top + 28);
    });
  }

  /** The band label: realm name and its process, frame and realm IDs, in the
   * top corner of the band that no edge crosses (the right one when both are
   * clear), so it never sits on the spine. Sizes are screen pixels at zoom 1. */
  const LABEL = Object.freeze({inset: 18, top: 14, height: 24});
  function bandLabelText(lane) {
    const context = panel.model.contexts[lane.key]?.label;
    return {title: context?.title ?? 'Realm', detail: context?.detail ?? ''};
  }
  function bandLabelWidth(lane) {
    const {title, detail} = bandLabelText(lane);
    ctx.font = `600 12.5px ${panel.tokens.sans}`; const titleW = ctx.measureText(title).width;
    ctx.font = `11px ${panel.tokens.sans}`; const detailW = detail ? ctx.measureText(detail).width + 10 : 0;
    return 16 + titleW + detailW + 4;
  }
  /** Which top corner each band's label takes: the right one unless more
   * routes cross it than the left. Bands are looked up by each route's
   * extent, so this is one pass over the edges. */
  function chooseLabelSides() {
    panel.labelSides = new Map();
    if (!ctx) return;
    const strips = panel.layout.lanes.map(lane => ({lane, y0: lane.y + LABEL.top - 2, y1: lane.y + LABEL.top + LABEL.height + 2, width: Math.min(bandLabelWidth(lane), lane.w - LABEL.inset * 2), right: 0, left: 0}))
      .sort((a, b) => a.y0 - b.y0);
    const bounds = boundsOfEdges();
    // Every strip is as tall as the next, so sorted by top they are sorted by bottom too.
    const crosses = (e, x0, x1, strip) => {
      const points = flatRoute(e);
      for (let i = 2; i < points.length; i += 2) {
        const ax = Math.min(points[i - 2], points[i]), bx = Math.max(points[i - 2], points[i]), ay = Math.min(points[i - 1], points[i + 1]), by = Math.max(points[i - 1], points[i + 1]);
        if (bx >= x0 && ax <= x1 && by >= strip.y0 && ay <= strip.y1) return true;
      }
      return false;
    };
    for (let e = 0; e < panel.display.edges.length; e += 1) {
      const at = e * 4, top = bounds[at + 1], bottom = bounds[at + 3];
      if (!(bottom >= top)) continue;
      let low = 0, high = strips.length;
      while (low < high) { const mid = (low + high) >> 1; if (strips[mid].y1 < top) low = mid + 1; else high = mid; }
      for (let s = low; s < strips.length && strips[s].y0 <= bottom; s += 1) {
        const strip = strips[s], lane = strip.lane, rx1 = lane.x + lane.w - LABEL.inset, rx0 = rx1 - strip.width, lx0 = lane.x + LABEL.inset, lx1 = lx0 + strip.width;
        if (bounds[at + 2] >= rx0 && bounds[at] <= rx1 && crosses(e, rx0, rx1, strip)) strip.right += 1;
        if (bounds[at + 2] >= lx0 && bounds[at] <= lx1 && crosses(e, lx0, lx1, strip)) strip.left += 1;
      }
    }
    for (const strip of strips) panel.labelSides.set(strip.lane.key, strip.right && strip.left < strip.right ? 'left' : 'right');
  }
  /** Where a band's label is pinned on screen, under the heading, while its
   * home corner is scrolled above it, sliding up with the band's end; null
   * while it is at home. */
  function pinnedTop(lane, inset) {
    const home = (lane.y + LABEL.top - panel.view.y) * panel.view.z, want = inset - 4;
    if (home >= want - 0.5) return null;
    return Math.min(want, (lane.y + lane.h - panel.view.y) * panel.view.z - LABEL.height - 10);
  }
  /** Labels at their home corner, in graph space, under the cards. */
  function drawBandLabels() {
    if (!panel.labelSides) chooseLabelSides();
    const inset = topInset(), mini = miniRect(), edge = openEdge();
    panel.layout.lanes.forEach(lane => {
      if (!visibleBox(lane.x, lane.y, lane.w, lane.h) || pinnedTop(lane, inset) !== null) return;
      const top = lane.y + LABEL.top, width = Math.min(bandLabelWidth(lane), lane.w - LABEL.inset * 2);
      // A label level with the minimap stops short of it.
      const screenTop = (top - panel.view.y) * panel.view.z, miniLeft = mini && screenTop + LABEL.height * panel.view.z > mini.top ? Math.min(edge, mini.left - 8) : edge;
      const viewLeft = Math.max(lane.x, panel.view.x), viewRight = Math.min(lane.x + lane.w, panel.view.x + miniLeft / panel.view.z);
      const left = panel.labelSides.get(lane.key) === 'left' ? viewLeft + LABEL.inset : Math.max(lane.x + LABEL.inset, viewRight - LABEL.inset - width);
      paintLabel(lane, left, top, width);
    });
  }
  /** A label pinned under the heading is drawn in screen space at one size,
   * so zooming in never makes it cover more than a row. It never covers a
   * card: while one is under it, the band's hue alone names the realm. */
  function drawPinnedLabels() {
    if (!panel.labelSides) chooseLabelSides();
    const inset = topInset(), mini = miniRect(), edge = openEdge();
    panel.layout.lanes.forEach(lane => {
      if (!visibleBox(lane.x, lane.y, lane.w, lane.h)) return;
      const top = pinnedTop(lane, inset);
      if (top === null) return;
      const miniLeft = mini && top + LABEL.height > mini.top ? Math.min(edge, mini.left - 8) : edge;
      const x0 = Math.max(0, (lane.x - panel.view.x) * panel.view.z), x1 = Math.min(miniLeft, (lane.x + lane.w - panel.view.x) * panel.view.z);
      const width = Math.min(bandLabelWidth(lane), x1 - x0 - LABEL.inset * 2);
      if (width < 40) return;
      const left = panel.labelSides.get(lane.key) === 'left' ? x0 + LABEL.inset : x1 - LABEL.inset - width;
      // The plate's box, in graph space, against the cards drawn this frame.
      const gx0 = panel.view.x + (left - 8) / panel.view.z, gx1 = panel.view.x + (left + width + 8) / panel.view.z, gy0 = panel.view.y + top / panel.view.z, gy1 = panel.view.y + (top + LABEL.height) / panel.view.z;
      if (shownCards.some(index => panel.layout.x[index] < gx1 && panel.layout.x[index] + panel.layout.w[index] > gx0 && panel.layout.y[index] < gy1 && panel.layout.y[index] + panel.layout.h[index] > gy0)) return;
      paintLabel(lane, left, top, width);
    });
  }
  function paintLabel(lane, left, top, width) {
    const {title, detail} = bandLabelText(lane), hue = realmHue(lane.key);
    ctx.textBaseline = 'alphabetic';
    // A plate keeps an edge passing under the name from striking it out.
    ctx.globalAlpha = 0.9; ctx.fillStyle = panel.tokens.bg; ctx.beginPath(); graphRoundedRect(ctx, left - 8, top, width + 16, LABEL.height, 6); ctx.fill(); ctx.globalAlpha = 1;
    ctx.fillStyle = hue; ctx.beginPath(); ctx.arc(left + 4, top + LABEL.height / 2, 4, 0, Math.PI * 2); ctx.fill();
    ctx.font = `600 12.5px ${panel.tokens.sans}`; ctx.fillStyle = panel.tokens.text;
    const titleText = fitText(title, width - 16), titleW = ctx.measureText(titleText).width;
    ctx.fillText(titleText, left + 14, top + 16.5);
    if (detail && width - 16 - titleW > 40) { ctx.font = `11px ${panel.tokens.sans}`; ctx.fillStyle = panel.tokens.muted; ctx.fillText(fitText(detail, width - 26 - titleW), left + 24 + titleW, top + 16.5); }
  }
  /** Zoomed out, each band keeps its realm's name at screen size, on a
   * plate, since its top pad is too small to hold it. */
  function drawScreenBandLabels() {
    ctx.textBaseline = 'alphabetic'; ctx.font = `600 11px ${panel.tokens.sans}`;
    const inset = topInset(), edge = openEdge();
    panel.layout.lanes.forEach(lane => {
      const x = (lane.x - panel.view.x) * panel.view.z, y = (lane.y - panel.view.y) * panel.view.z, w = lane.w * panel.view.z, h = lane.h * panel.view.z;
      if (x > edge || x + w < 0 || y > panel.cssH || y + h < 0 || w < 24 || h < 18) return;
      const left = Math.max(x + 6, 6), base = Math.min(Math.max(y + 14, inset + 8), y + h - 4);
      const text = fitText(panel.model.contexts[lane.key]?.label.title ?? 'Realm', Math.min(x + w, edge) - left - 22), width = ctx.measureText(text).width;
      ctx.globalAlpha = 0.88; ctx.fillStyle = panel.tokens.bg; ctx.beginPath(); graphRoundedRect(ctx, left - 2, base - 12, width + 20, 16, 4); ctx.fill(); ctx.globalAlpha = 1;
      ctx.fillStyle = realmHue(lane.key); ctx.beginPath(); ctx.arc(left + 5, base - 4, 3, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = panel.tokens.muted; ctx.fillText(text, left + 13, base);
    });
  }

  function fitText(text, room) {
    if (!text || room <= 0) return '';
    if (ctx.measureText(text).width <= room) return text;
    let low = 0, high = text.length;
    while (low < high) { const mid = (low + high + 1) >> 1; if (ctx.measureText(`${text.slice(0, mid)}…`).width <= room) low = mid; else high = mid - 1; }
    return low ? `${text.slice(0, low)}…` : '';
  }

  const edgeColor = edge => panel.tokens.edge[flowGraphEdgeFamily(edge)] ?? panel.tokens.edge.call;
  /** Edges off the lit stack first, then on it, per display and highlight;
   * the hovered and chosen edges are drawn last, over both. */
  let edgeOrder = null;
  function drawOrder() {
    if (edgeOrder?.display === panel.display && edgeOrder.highlight === panel.highlight) return edgeOrder.order;
    const count = panel.display.edges.length, order = new Int32Array(count);
    let at = 0;
    if (panel.highlight) for (let e = 0; e < count; e += 1) if (!panel.highlight.edges.has(e)) order[at++] = e;
    for (let e = 0; e < count; e += 1) if (!panel.highlight || panel.highlight.edges.has(e)) order[at++] = e;
    edgeOrder = {display: panel.display, highlight: panel.highlight, order};
    return order;
  }
  /** The edge of a card's row, or -1. */
  const rowEdge = (index, row) => (index >= 0 && row >= 0 ? card(index).rows[row]?.edge ?? -1 : -1);
  function drawEdges() {
    const bounds = boundsOfEdges(), order = drawOrder(), chosen = rowEdge(panel.selected, panel.selectedRow), pointed = rowEdge(panel.hover.node, panel.hover.row);
    // The lit stack glows: a heavier stroke and a soft shadow of its colour.
    // A huge lit set skips the shadow, which costs a blur per edge.
    const style = {casing: panel.view.z >= 0.3, log: Math.log(panel.display.maxCount + 1), glows: Boolean(panel.highlight) && panel.view.z >= 0.25 && panel.highlight.edges.size <= 600};
    ctx.lineCap = 'round'; ctx.lineJoin = 'round';
    for (let i = 0; i < order.length; i += 1) {
      const index = order[i];
      if (index !== panel.hover.edge && index !== pointed && index !== chosen) drawEdge(index, false, bounds, style);
    }
    if (chosen >= 0) drawEdge(chosen, true, bounds, style);
    if (pointed >= 0 && pointed !== chosen) drawEdge(pointed, true, bounds, style);
    if (panel.hover.edge >= 0 && panel.hover.edge !== chosen && panel.hover.edge !== pointed) drawEdge(panel.hover.edge, true, bounds, style);
    ctx.globalAlpha = 1;
  }
  function drawEdge(index, strong, bounds, {casing, log, glows}) {
    const at = index * 4;
    if (!visibleBox(bounds[at] - 6, bounds[at + 1] - 6, bounds[at + 2] - bounds[at] + 12, bounds[at + 3] - bounds[at + 1] + 12)) return;
    shownEdges.push(index);
    const edge = panel.display.edges[index], dim = Boolean(panel.highlight), on = !dim || strong || panel.highlight.edges.has(index), color = edgeColor(edge), family = flowGraphEdgeFamily(edge);
    // Zoomed out to boxes, plain calls recede to hairlines so crossings
    // and tasks carry the picture; dimmed edges stay traceable.
    const boxes = panel.view.z < FLOW_GRAPH_SKETCH_ZOOM && family !== 'cross' && family !== 'async' && !strong;
    const glow = dim && on;
    const weight = boxes ? 1 / panel.view.z : (1.4 + 1.6 * Math.log(edge.count + 1) / log + (strong ? 1.2 : 0) + (glow ? 1 : 0)) * Math.max(1, 0.7 / panel.view.z);
    ctx.globalAlpha = (on ? 1 : family === 'cross' ? 0.4 : 0.26) * (boxes ? 0.6 : 1);
    ctx.beginPath(); tracePath(index);
    if (casing) { ctx.strokeStyle = panel.tokens.bg; ctx.lineWidth = weight + 3.4; ctx.setLineDash([]); ctx.stroke(); }
    if (glow && glows) { ctx.shadowColor = flowGraphAlpha(color, 0.6); ctx.shadowBlur = 9 * panel.dpr; }
    ctx.strokeStyle = color; ctx.lineWidth = weight;
    if (edge.kind === 'omitted') ctx.setLineDash([1.5, 4.5]);
    ctx.stroke();
    if (edge.kind === 'omitted') ctx.setLineDash([]);
    if (glow && glows) { ctx.shadowBlur = 0; ctx.shadowColor = 'transparent'; }
    if (panel.view.z >= 0.25) arrowHead(index, color, Math.max(6.5, 4 + weight * 1.5));
  }
  function arrowHead(index, color, size) {
    const {x, y, dx, dy} = arrival(index), nx = -dy, ny = dx, half = size * 0.48;
    ctx.beginPath(); ctx.moveTo(x, y); ctx.lineTo(x - dx * size + nx * half, y - dy * size + ny * half); ctx.lineTo(x - dx * size - nx * half, y - dy * size - ny * half); ctx.closePath();
    if (panel.view.z >= 0.3) { ctx.strokeStyle = panel.tokens.bg; ctx.lineWidth = 2; ctx.stroke(); }
    ctx.fillStyle = color; ctx.fill();
  }

  /** What card `index` says, built when it is first drawn or asked about. */
  const card = index => (panel.cards[index] ??= flowGraphCard(panel.model, panel.display, index, panel.measure));
  /** The family a row's mnemonic is coloured by: its edge's, or a sink's. */
  const rowFamily = item => item?.family ?? (item?.sink ? 'sink' : 'call');
  /** A row band: the surface, a tint of `hue` and a bar on the left. */
  function rowBand(x, top, w, hue, strength) {
    const C = FLOW_GRAPH_CARD;
    ctx.globalAlpha = 1; ctx.fillStyle = panel.tokens.rowFill; ctx.fillRect(x + 1, top, w - 2, C.row);
    ctx.globalAlpha = panel.tokens.alpha.row * strength; ctx.fillStyle = hue; ctx.fillRect(x + 1, top, w - 2, C.row);
    ctx.globalAlpha = strength; ctx.fillRect(x + 1, top, 2, C.row); ctx.globalAlpha = 1;
  }
  function drawCard(index, box, lod, lift) {
    const node = panel.display.nodes[index], item = card(index), picked = index === panel.selected, C = FLOW_GRAPH_CARD;
    const matched = panel.matchSet.has(index), hue = panel.tokens.kind[node.kind] ?? panel.tokens.faint, ink = panel.tokens.ink[node.kind] ?? panel.tokens.muted;
    // Off the lit stack, a card keeps its place and fill; its tint, outline
    // and colours fade, and its text turns muted (still 4.5:1).
    const dim = dimmed(index), marked = panel.markTarget?.index === index;
    const {x, y, w, h} = box, r = C.radius, hair = 1 / panel.view.z;
    ctx.globalAlpha = 1;
    if (node.kind === 'chain') {
      // A folded chain reads as a stack of cards behind it, down and right.
      ctx.fillStyle = panel.tokens.card; ctx.strokeStyle = hue; ctx.lineWidth = hair;
      for (const offset of [6, 3]) { ctx.beginPath(); graphRoundedRect(ctx, x + offset, y + offset, w, h, r); ctx.fill(); ctx.globalAlpha = dim ? 0.25 : panel.tokens.alpha.border; ctx.stroke(); ctx.globalAlpha = 1; }
    }
    if (node.chain_cut && lod > 0) {
      // Earlier async callers were not recorded: a stub with no edge.
      ctx.strokeStyle = panel.tokens.faint; ctx.lineWidth = 1.4 / Math.max(panel.view.z, 0.5); ctx.setLineDash([3, 3]);
      ctx.beginPath(); ctx.moveTo(x + 16, y - 20); ctx.lineTo(x + 16, y); ctx.stroke(); ctx.setLineDash([]);
    }
    if (picked && lod > 0) {
      // Selected: a soft ring and a glow in the card's colour.
      ctx.globalAlpha = 0.2; ctx.fillStyle = hue; ctx.beginPath(); graphRoundedRect(ctx, x - 4, y - 4, w + 8, h + 8, r + 4); ctx.fill(); ctx.globalAlpha = 1;
      ctx.shadowColor = flowGraphAlpha(hue, 0.35); ctx.shadowBlur = 30 * panel.dpr;
    } else if (lift && !dim) { ctx.shadowColor = panel.tokens.shadow; ctx.shadowBlur = 14 * panel.dpr; ctx.shadowOffsetY = 5 * panel.dpr * panel.view.z; }
    // A dimmed card's fill fades toward its band, so it recedes while its
    // muted text keeps its contrast; no edge runs under a card.
    ctx.globalAlpha = dim ? 0.5 : 1; ctx.fillStyle = panel.tokens.card; ctx.beginPath(); graphRoundedRect(ctx, x, y, w, h, r); ctx.fill(); ctx.globalAlpha = 1;
    ctx.shadowBlur = 0; ctx.shadowOffsetY = 0; ctx.shadowColor = 'transparent';
    if (lod === 0) {
      // Boxes: filled with the kind's colour, like the minimap.
      ctx.globalAlpha = dim ? 0.18 : 0.5; ctx.fillStyle = hue; ctx.fill(); ctx.globalAlpha = 1;
      if (picked || marked) { ctx.strokeStyle = picked ? hue : panel.tokens.mark; ctx.lineWidth = 2 / panel.view.z; ctx.stroke(); }
      return;
    }
    // Header strip, tinted by the kind, ruled off from the body.
    ctx.save(); ctx.beginPath(); graphRoundedRect(ctx, x, y, w, h, r); ctx.clip();
    ctx.globalAlpha = panel.tokens.alpha.head * (dim ? 0.35 : 1); ctx.fillStyle = hue; ctx.fillRect(x, y, w, C.head);
    ctx.globalAlpha = dim ? 0.15 : 0.38; ctx.fillRect(x, y + C.head - hair, w, hair);
    ctx.restore(); ctx.globalAlpha = 1;
    // Outline: the kind's colour, heavier when selected; dashed for an
    // unresolved frame or a match of Find.
    ctx.beginPath(); graphRoundedRect(ctx, x, y, w, h, r);
    ctx.strokeStyle = matched && !picked ? panel.tokens.accent : hue;
    ctx.globalAlpha = picked || matched ? 1 : dim ? 0.3 : panel.highlight ? 0.85 : panel.tokens.alpha.border;
    ctx.lineWidth = (picked ? 2 : matched ? 1.5 : 1) / panel.view.z;
    if ((node.status !== 'resolved' && !picked) || (matched && !picked)) ctx.setLineDash(matched && !picked ? [5 / panel.view.z, 3 / panel.view.z] : [4, 3]);
    ctx.stroke(); ctx.setLineDash([]); ctx.globalAlpha = 1;
    if (marked) {
      // A timeline sample's function: a dashed ring outside the card.
      ctx.strokeStyle = panel.tokens.mark; ctx.lineWidth = 2 / panel.view.z; ctx.setLineDash([6 / panel.view.z, 4 / panel.view.z]);
      ctx.beginPath(); graphRoundedRect(ctx, x - 6, y - 6, w + 12, h + 12, r + 6); ctx.stroke(); ctx.setLineDash([]);
    }
    const first = firstRow(index), shown = item.paged ? Math.min(C.page, item.rows.length - first) : item.rows.length;
    if (lod === 1) {
      // A sketch of the rows, coloured by what each row does; the name is
      // painted at screen size later.
      ctx.globalAlpha = dim ? 0.35 : 0.8;
      for (let slot = -1; slot < shown + (item.paged ? 1 : 0); slot += 1) {
        const entry = slot >= 0 && slot < shown ? item.rows[first + slot] : null;
        ctx.fillStyle = entry ? panel.tokens.rowInk[rowFamily(entry)] ?? panel.tokens.cardLine : panel.tokens.cardLine;
        const top = slot < 0 ? y + C.head + 7 : slotTop(box, slot === shown ? C.page : slot) + 7;
        const width = slot < 0 ? item.location.length * panel.measure.badge : entry ? item.siteW + item.opW + 22 + entry.target.length * panel.measure.row : w / 2;
        ctx.fillRect(slot === shown ? x + w / 4 : x + C.pad, top, Math.min(w - C.pad * 2, width), 5);
      }
      ctx.globalAlpha = 1;
      return;
    }
    ctx.save(); ctx.beginPath(); ctx.rect(x, y, w, h); ctx.clip();
    ctx.textBaseline = 'alphabetic';
    // Header: name, then the stack badge, then the kind pill.
    const pillX = x + w - C.pad - item.pillW, badgeX = pillX - 6 - item.badgeW;
    ctx.fillStyle = panel.tokens.tagFill; ctx.beginPath(); graphRoundedRect(ctx, pillX, y + 8, item.pillW, 16, 4); ctx.fill();
    if (panel.tokens.alpha.tag > 0) { ctx.globalAlpha = panel.tokens.alpha.tag * (dim ? 0.4 : 1); ctx.fillStyle = hue; ctx.fill(); }
    if (panel.tokens.alpha.tagLine > 0) { ctx.globalAlpha = panel.tokens.alpha.tagLine * (dim ? 0.4 : 1); ctx.strokeStyle = hue; ctx.lineWidth = hair; ctx.stroke(); }
    ctx.globalAlpha = 1;
    setPillFont(); ctx.fillStyle = dim ? panel.tokens.muted : ink; ctx.textAlign = 'center';
    ctx.fillText(item.tag.toUpperCase(), pillX + item.pillW / 2, y + 19.5); ctx.textAlign = 'left'; clearLetterSpacing();
    ctx.fillStyle = panel.tokens.badgeFill; ctx.strokeStyle = panel.tokens.badge; ctx.lineWidth = hair; ctx.beginPath(); graphRoundedRect(ctx, badgeX, y + 8, item.badgeW, 16, 4); ctx.fill(); ctx.stroke();
    ctx.font = `10.5px ${panel.tokens.mono}`; ctx.fillStyle = panel.tokens.muted; ctx.fillText(item.badge, badgeX + 5, y + 19.5);
    if (item.fit?.w !== w) item.fit = fitCard(item, w);
    const fit = item.fit;
    ctx.font = `600 12.5px ${panel.tokens.mono}`; ctx.fillStyle = node.status === 'resolved' && !dim ? panel.tokens.text : panel.tokens.muted;
    ctx.fillText(fit.title, x + C.pad, y + 21);
    ctx.font = `11px ${panel.tokens.mono}`; ctx.fillStyle = panel.tokens.site;
    ctx.fillText(fit.location, x + C.pad, y + C.head + 15);
    // A researcher name follows the location in its own italic colour, in the
    // room the card already has, so naming never moves the layout.
    const analyst = flowGraphAnalystName(node);
    if (analyst) {
      const used = ctx.measureText(fit.location).width + 10, room = w - C.pad * 2 - used;
      ctx.font = `italic 500 11px ${panel.tokens.sans}`;
      if (room > 36) { ctx.fillStyle = dim ? panel.tokens.muted : panel.tokens.researcher || panel.tokens.accent; ctx.fillText(fitText(analyst, room), x + C.pad + used, y + C.head + 15); }
    }
    // Rows: site, mnemonic, callee, then the note and the count.
    ctx.font = `11.5px ${panel.tokens.mono}`;
    const opX = x + C.pad + (item.siteW ? item.siteW + 12 : 0), targetX = x + fit.targetX;
    for (let slot = 0; slot < shown; slot += 1) {
      const row = first + slot, top = slotTop(box, slot), base = top + 13.5, entry = item.rows[row];
      const isHover = panel.hover.node === index && panel.hover.row === row, isPicked = picked && panel.selectedRow === row, isMarked = marked && panel.markTarget.row === row;
      if (isPicked) rowBand(x, top, w, hue, 1); else if (isMarked) rowBand(x, top, w, panel.tokens.mark, 1); else if (isHover) rowBand(x, top, w, hue, 0.55);
      const family = rowFamily(entry), tone = dim ? panel.tokens.muted : panel.tokens.rowInk[family] ?? panel.tokens.muted;
      if (panel.highlight && !dim && !isHover && !isPicked && entry.members?.some(member => panel.highlight.originalEdges.has(member))) { ctx.fillStyle = panel.tokens.edge[family] ?? hue; ctx.fillRect(x + 4, top + 4, 2, C.row - 8); }
      ctx.fillStyle = panel.tokens.site; ctx.fillText(entry.site, x + C.pad, base);
      const edge = entry.edge >= 0 ? panel.display.edges[entry.edge] : null;
      ctx.fillStyle = tone; ctx.fillText(entry.op, opX, base);
      const text = fitRow(fit, item, row);
      ctx.fillStyle = dim || (edge && panel.display.nodes[edge.to]?.status !== 'resolved') ? panel.tokens.muted : panel.tokens.text; ctx.fillText(text.target, targetX, base);
      if (text.note) { ctx.fillStyle = family === 'call' || dim ? panel.tokens.note : tone; ctx.fillText(text.note, x + text.noteX, base); }
      if (entry.count) { ctx.fillStyle = panel.tokens.muted; ctx.fillText(entry.count, x + text.countX, base); }
    }
    if (item.paged) drawPager(index, item, box, first, hue, dim);
    ctx.restore();
    ctx.globalAlpha = 1;
  }
  /** A paged card's last row: back on its left half, on on its right, and
   * which of its rows show. Every row is reachable here, by J and K, and in
   * Details. */
  function drawPager(index, item, box, first, hue, dim) {
    const C = FLOW_GRAPH_CARD, top = slotTop(box, C.page), base = top + 13.5, {x, w} = box, half = w / 2, total = item.rows.length;
    const back = first > 0, on = first + C.page < total;
    if (panel.hover.node === index && panel.hover.pager && (panel.hover.pager < 0 ? back : on)) rowBand(panel.hover.pager < 0 ? x : x + half - 1, top, half + 1, hue, 0.55);
    ctx.fillStyle = panel.tokens.cardRule; ctx.fillRect(x + C.pad, top, w - C.pad * 2, 1 / panel.view.z);
    ctx.font = `600 12.5px ${panel.tokens.mono}`;
    ctx.fillStyle = back && !dim ? panel.tokens.text : panel.tokens.faint; ctx.fillText('‹', x + C.pad, base);
    ctx.textAlign = 'right'; ctx.fillStyle = on && !dim ? panel.tokens.text : panel.tokens.faint; ctx.fillText('›', x + w - C.pad, base);
    ctx.textAlign = 'center'; ctx.font = `10.5px ${panel.tokens.mono}`; ctx.fillStyle = panel.tokens.muted;
    ctx.fillText(flowGraphPagerText(first, total), x + half, base); ctx.textAlign = 'left';
  }

  /** A card's header text cut to its width, once per card and font; its
   * rows are cut as their page is first drawn. Positions are from the card's
   * left edge. */
  function fitCard(item, w) {
    const C = FLOW_GRAPH_CARD;
    const targetX = C.pad + (item.siteW ? item.siteW + 12 : 0) + (item.opW ? item.opW + 10 : 0);
    ctx.font = `600 12.5px ${panel.tokens.mono}`;
    const title = fitText(item.title, w - C.pad - item.pillW - 6 - item.badgeW - C.pad - 8);
    ctx.font = `11px ${panel.tokens.mono}`;
    const location = fitText(item.location, w - C.pad * 2);
    return {w, title, location, rows: [], targetX};
  }
  /** Row `row` of a card cut to its room, in the row font. */
  function fitRow(fit, item, row) {
    if (fit.rows[row]) return fit.rows[row];
    const C = FLOW_GRAPH_CARD, entry = item.rows[row], {w, targetX} = fit;
    const countW = entry.count ? ctx.measureText(entry.count).width + 10 : 0, room = w - C.pad - countW - targetX;
    const target = fitText(entry.target, room), used = ctx.measureText(target).width + 10;
    const note = entry.note && room - used > 30 ? fitText(`; ${entry.note}`, room - used) : '';
    return (fit.rows[row] = {target, note, noteX: targetX + used, countX: w - C.pad - countW + 10});
  }

  /** Between the sketch and text zooms, each card keeps a legible name. */
  function drawScreenTitles() {
    ctx.font = `600 10.5px ${panel.tokens.mono}`; ctx.textBaseline = 'middle';
    for (const index of shownCards) {
      const box = nodeBox(index), sx = (box.x - panel.view.x) * panel.view.z, sy = (box.y - panel.view.y) * panel.view.z, sw = box.w * panel.view.z;
      if (sw < 28) continue;
      const node = panel.display.nodes[index];
      ctx.fillStyle = node.status === 'resolved' && !dimmed(index) ? panel.tokens.text : panel.tokens.muted;
      // A name may run a little past a narrow card, into the gap beside it.
      ctx.fillText(fitText(card(index).title, sw - 10 + Math.min(24, 26 * panel.view.z)), sx + 6, sy + Math.max(8, FLOW_GRAPH_CARD.head * panel.view.z / 2));
    }
    ctx.textBaseline = 'alphabetic';
  }

  /** Drops what only drawing needs while the view is hidden: the backing
   * stores, the minimap, the cards' text and the route and label caches.
   * Showing the view again sizes and fills them anew. */
  function releaseDrawing() {
    if (panel.frame) { cancelAnimationFrame(panel.frame); panel.frame = 0; }
    canvas.width = 0; canvas.height = 0;
    minimap.width = 0; minimap.height = 0;
    panel.miniBase = null; panel.miniLit = null; panel.miniKey = ''; panel.miniHighlightKey = '';
    panel.edgeFlat = []; panel.edgeBounds = null; panel.labelSides = null; edgeOrder = null;
    if (panel.cards) panel.cards = new Array(panel.cards.length);
  }

  return {nodeBox, slotTop, firstRow, rowTop, showRow, setPage, screenOf, onScreen, keepOnScreen, middleCard, invalidateGeometry, boundsOfEdges,
    flatRoute, lodNow, realmHue, shownCards, shownEdges, draw, bandOverview, card, releaseDrawing};
}
