/* Layout for the session flow graph. Runs off the main thread as a Web
 * Worker, and on the page where a shell cannot start one.
 *
 * Each realm is a band, drawn as a layered (Sugiyama) drawing that reads top
 * to bottom like a disassembler's CFG:
 *
 * - Layers. Cycles inside a realm (recursion, re-entrant handlers) are broken
 *   by a depth-first walk over its own calls. Cards are scheduled in
 *   depth-first order from the heaviest roots, each into the first layer
 *   under all its callers that has room, so a chain of calls stays a column.
 *   A layer holds about as many cards as makes the band square (never fewer
 *   than `wrap`); then a card with more callees than callers sinks toward
 *   them, and one with more callers rises, while a layer has room, which
 *   shortens the calls. A call into another realm never pushes a card down.
 * - Order. A call that passes layers is one segment item with a slot in
 *   every layer it passes (Eiglsperger, Siebenhaller and Kaufmann), so the
 *   order and placement cost grows with cards and calls, not with how far
 *   calls reach. Alternating barycentre sweeps keep each layer in an ordered
 *   tree; each sweep is followed by a transpose pass, and the order with the
 *   fewest crossings (counted with Barth, Jünger and Mutzel's accumulator)
 *   is kept.
 * - Placement. A band is bounded at `slack` over its widest layer. A call
 *   is placed as one node per layer it passes; joints are inserted where
 *   the rigid drawing's critical chains of separations pass the bound (jog
 *   insertion, as in VLSI layout compaction), within a fixed amount of work
 *   per node. Brandes and Köpf's four alignments are compacted under the
 *   bound and balanced, a round of coordinate descent shortens the calls
 *   sideways (Gansner, Koutsofios, North and Vo's objective, each layer
 *   solved exactly), and each call is then joined into as few straight runs
 *   as its neighbours leave room for.
 * - Routes. Every call is orthogonal: down from a port on its caller's
 *   bottom, across the gap under the caller's row, down its segment, across
 *   the gap over its callee's row, and down into the callee's top. A port
 *   sits over its call's segment (or its callee) when the order allows, so
 *   the call goes straight down without a jog. Each gap
 *   is a channel: every run in it gets a line of its own, so runs never
 *   share or touch a line and edges never merge, and the lines are ordered
 *   to avoid crossings. A gap grows to fit its lines. Back edges run up the
 *   band's right gutter, also one line each. No route crosses a card.
 *
 * Bands are packed into columns, in call order (callers first, an iframe
 * after its parent), toward the `aspect` the caller asks for. A call between
 * bands leaves its caller along the gap under its row to a corridor beside
 * the band, runs along the corridor (and along the highway over the columns
 * when it passes a column), and enters its callee along the gap over the
 * callee's row. Card sizes come from the caller. No dependency is linked. */
'use strict';

// Its stages load first: the page lists them before this file, and a worker
// loads them here.
if (typeof importScripts === 'function') importScripts('flow_graph_layout_order.js', 'flow_graph_layout_place.js', 'flow_graph_layout_route.js');

const flowGraphLayout = (() => {
  const METRICS = {nodeW: 220, nodeH: 34, gapX: 30, gapY: 64, segGap: 14, trackGap: 8, trackPad: 20, runGap: 24, laneGap: 56,
    lanePadX: 22, lanePadTop: 52, lanePadBottom: 26, margin: 40, top: 0, wrap: 5, bandAspect: 1, aspect: 1.6, portGap: 18, portInset: 14,
    gutter: 18, loop: 20, sweeps: 12, transpose: true, slack: 1, refine: 1, straighten: 3, jogWork: 16, centre: true};
  const now = () => (typeof performance === 'object' ? performance.now() : Date.now());

  // Ordering, placement and routing are stages of their own, in
  // flow_graph_layout_order.js, flow_graph_layout_place.js and
  // flow_graph_layout_route.js.
  const {layerCards, laneOrder, BACK, LOOP, CROSS, buildItems, treap, orderBand} = flowGraphLayoutOrder;
  const {placeBand} = flowGraphLayoutPlace;
  const {MOVE, CURVE, LINE, CORNER, runSet, assignTracks, lineY, routeBand, orthogonal, freeSpace, escape, packColumns, corridorLines} = flowGraphLayoutRoute;

  // Engine -------------------------------------------------------------------

  /** The layered layout of every band, before the bands are placed. The
   * bands are in call order, or in `order`, which names every lane. */
  function layered(graph, m, order = null) {
    const t0 = now(), {count, from, to} = graph;
    const w = Float32Array.from({length: count}, (_, v) => graph.w?.[v] ?? m.nodeW);
    const h = Float32Array.from({length: count}, (_, v) => graph.h?.[v] ?? m.nodeH);
    const layer = layerCards(graph, w, h, m);
    const keys = order ?? laneOrder(count, graph, from, to, layer);
    const I = buildItems(graph, w, h, layer, keys, m);
    const t1 = now();
    const tree = treap(I.total), largest = I.bands.reduce((max, band) => Math.max(max, band.items.length), 0);
    const scratch = {pos: new Float64Array(I.total), measure: new Float64Array(I.total), slot: new Int32Array(I.total), next: new Int32Array(I.total), prev: new Int32Array(I.total),
      fenA: new Int32Array(largest + 1), fenB: new Int32Array(largest + 1), keys: new Float64Array(1024), pair: new Int32Array(2)};
    const stats = {cards: count, edges: from.length, segments: I.segments, crossings: 0, sweeps: 0, swaps: 0, jogs: 0, rounds: 0, stopped: 0, tracks: 0, broken: 0, ms: {}};
    for (const band of I.bands) {
      const result = orderBand(I, band, tree, scratch, graph.weight, m);
      stats.crossings += result.crossings; stats.sweeps = Math.max(stats.sweeps, result.sweeps); stats.swaps += result.swaps;
    }
    const t2 = now();
    I.marked = new Uint8Array(I.upper.length);
    I.pieceAt = new Int32Array(I.segments); I.pieceCount = new Int32Array(I.segments); I.pieceLo = []; I.pieceX = [];
    for (const band of I.bands) {
      band.width = placeBand(I, band, m);
      stats.jogs += band.jogs ?? 0; stats.rounds = Math.max(stats.rounds, band.rounds ?? 0); stats.stopped += band.stopped ? 1 : 0;
    }
    const t3 = now();
    stats.ms.layers = Math.round(t1 - t0); stats.ms.order = Math.round(t2 - t1); stats.ms.place = Math.round(t3 - t2);
    return {I, w, h, keys, stats};
  }

  /** Per-edge route state shared by the band routes and the corridors. */
  function routeState(I) {
    return {outX: new Float64Array(I.edges), inX: new Float64Array(I.edges), jog: new Int32Array(2 * I.edges).fill(-1), joint: new Int32Array(I.pieceX.length).fill(-1), cardY: new Float64Array(I.count),
      routes: new Array(I.edges).fill(null), exit: new Array(I.edges).fill(null), entry: new Array(I.edges).fill(null),
      exitDir: new Int8Array(I.edges).fill(1), entryDir: new Int8Array(I.edges).fill(-1)};
  }

  /**
   * The calls between bands, given each band's column: which side of its
   * band a call leaves and enters by, which corridors it runs along, and
   * whether it takes the highway over the columns.
   */
  function crossPlan(I, colOf, rowOf, out) {
    const {from, to, bandOf, kind, x} = I, plan = new Map();
    for (let e = 0; e < I.edges; e += 1) {
      if (kind[e] !== CROSS) continue;
      const A = bandOf[from[e]], B = bandOf[to[e]], ca = colOf[A], cb = colOf[B];
      let exitSide, entrySide, highway = false;
      if (ca === cb) {
        // Down a column: the nearer corridor; up it: the right one.
        const below = rowOf[B] > rowOf[A];
        const lean = (x[from[e]] / Math.max(1, I.bandWidth[A]) + x[to[e]] / Math.max(1, I.bandWidth[B])) / 2;
        exitSide = entrySide = below && lean < 0.5 ? -1 : 1;
      } else if (cb > ca) { exitSide = 1; entrySide = -1; highway = cb > ca + 1; }
      else { exitSide = -1; entrySide = 1; highway = cb < ca - 1; }
      const exitCorridor = exitSide < 0 ? ca : ca + 1, entryCorridor = entrySide < 0 ? cb : cb + 1;
      plan.set(e, {exitSide, entrySide, highway, exitCorridor, entryCorridor});
      out.exitDir[e] = highway || (ca === cb && rowOf[B] < rowOf[A]) ? -1 : 1;
      out.entryDir[e] = highway || ca !== cb || rowOf[B] > rowOf[A] ? -1 : 1;
    }
    return plan;
  }

  /** Side of each call between bands at each of its ends. */
  function sidesOf(I, plan) {
    const outSide = new Int8Array(I.edges), inSide = new Int8Array(I.edges);
    for (const [e, p] of plan) { outSide[e] = p.exitSide; inSide[e] = p.entrySide; }
    return {outSide, inSide};
  }

  /**
   * Places each band from its Triskel result or the layered layout, packs
   * the bands into columns, and routes the calls between bands. `outcomes`
   * holds per band {result} or {reason}.
   */
  function assemble(graph, state, outcomes, report, m) {
    const {I, w, keys, stats} = state, {count, from, to, edges, bandOf, kind} = I, bandsN = I.bands.length;
    const started = now();
    // Bands Triskel lays out take its drawing; a band whose calls to other
    // bands cannot leave it cleanly keeps the layered one.
    const triskel = outcomes.map(outcome => outcome.result ?? null);
    const reasons = outcomes.map(outcome => outcome.reason ?? null);
    I.bandWidth = new Float64Array(bandsN);
    let out = null, info = null, plan = null, colOf = null, rowOf = null, columns = null;
    for (let attempt = 0; attempt < 3; attempt += 1) {
      out = routeState(I);
      info = new Array(bandsN);
      // First pass: sides from band order, to size the bands.
      const guess = new Int8Array(edges);
      for (let e = 0; e < edges; e += 1) if (kind[e] === CROSS) guess[e] = bandOf[to[e]] > bandOf[from[e]] ? 1 : -1;
      const sizeBands = (outSide, inSide) => {
        for (const band of I.bands) {
          const b = band.index;
          if (triskel[b]) { info[b] = triskelBand(I, band, triskel[b], out, m); I.bandWidth[b] = info[b].contentW; continue; }
          const side = new Int8Array(edges);
          for (const e of band.crossOut) side[e] = outSide[e];
          for (const e of band.crossIn) side[e] = inSide[e];
          info[b] = routeBand(I, band, side, out, m);
          I.bandWidth[b] = info[b].contentW;
        }
      };
      const firstGuess = {outSide: guess, inSide: Int8Array.from(guess, value => -value)};
      for (let e = 0; e < edges; e += 1) if (kind[e] === CROSS) { out.exitDir[e] = 1; out.entryDir[e] = -1; }
      sizeBands(firstGuess.outSide, firstGuess.inSide);
      columns = packColumns(info.map(band => ({w: band.w, h: band.h})), m);
      colOf = new Int32Array(bandsN); rowOf = new Int32Array(bandsN);
      columns.forEach((column, c) => column.bands.forEach((band, r) => { colOf[band] = c; rowOf[band] = r; }));
      out = routeState(I);
      plan = crossPlan(I, colOf, rowOf, out);
      const sides = sidesOf(I, plan);
      sizeBands(sides.outSide, sides.inSide);
      // Triskel bands route their calls between bands through free space.
      let failed = false;
      for (const band of I.bands) {
        const b = band.index;
        if (!triskel[b] || !(band.crossOut.length || band.crossIn.length)) continue;
        if (!triskelEscapes(I, band, info[b], sides, out, m)) { triskel[b] = null; reasons[b] = {code: 'cross_route'}; failed = true; }
      }
      if (!failed) break;
    }
    // Columns: each as wide as its widest band; bands stacked in it.
    for (const column of columns) column.w = 0;
    for (const band of I.bands) {
      const b = band.index;
      columns[colOf[b]].w = Math.max(columns[colOf[b]].w, info[b].w);
    }
    // Corridors: corridor c is left of column c (corridor C right of the last).
    const C = columns.length, corridorUses = Array.from({length: C + 1}, () => []), highwayRuns = [];
    // Heights first with no highway: the corridor lines only need the order.
    const bandY = new Float64Array(bandsN);
    for (const column of columns) {
      let y = m.margin + m.top;
      for (const b of column.bands) { bandY[b] = y; y += info[b].h + m.laneGap; }
    }
    for (const [e, p] of plan) {
      const ex = out.exit[e], en = out.entry[e], A = bandOf[from[e]], B = bandOf[to[e]];
      const exitLo = bandY[A] + ex.lo, exitHi = bandY[A] + ex.hi, entryLo = bandY[B] + en.lo, entryHi = bandY[B] + en.hi;
      const groupOf = (corridor, a, b) => (a === corridor - 1 && b === corridor - 1 ? 0 : a === corridor && b === corridor ? 2 : 1);
      // The heights of its runs from the columns left and right of the corridor.
      const exitY = bandY[A] + ex.y, entryY = bandY[B] + en.y;
      const sideY = (use, corridor) => {
        use.leftY = use.rightY = NaN;
        if (use.end !== 'entry') { if (colOf[A] < corridor) use.leftY = exitY; else use.rightY = exitY; }
        if (use.end !== 'exit') { if (colOf[B] < corridor) use.leftY = entryY; else use.rightY = entryY; }
        return use;
      };
      if (!p.highway) {
        const use = sideY({edge: e, lo: Math.min(exitLo, entryLo), hi: Math.max(exitHi, entryHi), group: groupOf(p.exitCorridor, colOf[A], colOf[B]), end: 'both'}, p.exitCorridor);
        corridorUses[p.exitCorridor].push(use); p.uses = [use];
      } else {
        const a = sideY({edge: e, lo: -Infinity, hi: exitHi, group: 1, end: 'exit'}, p.exitCorridor), b = sideY({edge: e, lo: -Infinity, hi: entryHi, group: 1, end: 'entry'}, p.entryCorridor);
        corridorUses[p.exitCorridor].push(a); corridorUses[p.entryCorridor].push(b); p.uses = [a, b];
      }
    }
    const corridorLined = corridorUses.map(uses => corridorLines(uses, m)), corridorTracks = corridorLined.map(lined => lined.tracks);
    const corridorW = corridorTracks.map((t, c) => {
      const need = t ? 2 * m.trackPad + (t - 1) * m.trackGap : 0;
      return c === 0 || c === C ? need : Math.max(m.laneGap, need);
    });
    const corridorX = new Float64Array(C + 1), colX = new Float64Array(C);
    let cursor = m.margin;
    for (let c = 0; c <= C; c += 1) { corridorX[c] = cursor; cursor += corridorW[c]; if (c < C) { colX[c] = cursor; cursor += columns[c].w; } }
    const width = cursor + m.margin;
    const corridorLineX = (c, line) => corridorX[c] + (corridorW[c] - (corridorTracks[c] - 1) * m.trackGap) / 2 + line * m.trackGap;
    for (const [, p] of plan) for (const use of p.uses) use.x = corridorLineX(use.end === 'entry' ? p.entryCorridor : p.exitCorridor, use.line);
    // The highway over the columns, for calls that pass a column.
    const H = runSet();
    for (const [e, p] of plan) if (p.highway) p.run = H.add(0, p.uses[0].x, 1, p.uses[1].x, 1, 0, e, 0);
    const highway = assignTracks(H, Array.from({length: H.length}, (_, i) => i), m);
    const highwayH = highway.tracks ? 2 * m.trackPad + (highway.tracks - 1) * m.trackGap : 0;
    for (let b = 0; b < bandsN; b += 1) bandY[b] += highwayH;
    const highwayY = i => lineY(m.margin + m.top, highwayH, highway.tracks, H.track[i], m);
    // Card boxes and lanes.
    const x = new Float32Array(count), y = new Float32Array(count), lanes = new Array(bandsN), offsetX = new Float64Array(bandsN);
    let height = m.margin + m.top + highwayH;
    for (const band of I.bands) {
      const b = band.index, c = colOf[b], own = info[b];
      // A band keeps its own width, centred in its column, or at its start
      // without `centre`, as a lineage's columns read from their tops.
      const laneX = colX[c] + (m.centre ? (columns[c].w - own.w) / 2 : 0);
      offsetX[b] = laneX + m.lanePadX;
      for (const v of band.cards) {
        x[v] = offsetX[b] + (triskel[b] ? own.lx[v] : I.x[v] - w[v] / 2);
        y[v] = bandY[b] + (triskel[b] ? own.ly[v] : out.cardY[v]);
      }
      lanes[b] = {key: keys[b], x: laneX, y: bandY[b], w: own.w, h: own.h, gutter: offsetX[b] + own.contentW + m.lanePadX / 2, top: bandY[b] + m.lanePadTop};
      height = Math.max(height, bandY[b] + own.h + m.margin);
    }
    // Routes: the bands' own, moved into place, then the calls between bands.
    const routes = new Array(edges).fill(null);
    for (let e = 0; e < edges; e += 1) {
      const local = out.routes[e];
      if (!local) continue;
      const b = bandOf[from[e]], dx = offsetX[b], dy = bandY[b], points = local.points.slice();
      for (let i = 0; i < points.length; i += 2) { points[i] += dx; points[i + 1] += dy; }
      routes[e] = {points, types: local.types.slice()};
    }
    for (const [e, p] of plan) {
      const A = bandOf[from[e]], B = bandOf[to[e]], ex = out.exit[e], en = out.entry[e];
      const sx = offsetX[A] + ex.x, sy0 = bandY[A] + ex.y0, sy = bandY[A] + ex.y, tx = offsetX[B] + en.x, ty = bandY[B] + en.y, ty1 = bandY[B] + en.y1;
      const flat = [sx, sy0, sx, sy];
      if (p.highway) { const hy = highwayY(p.run); flat.push(p.uses[0].x, sy, p.uses[0].x, hy, p.uses[1].x, hy, p.uses[1].x, ty); }
      else flat.push(p.uses[0].x, sy, p.uses[0].x, ty);
      flat.push(tx, ty, tx, ty1);
      routes[e] = orthogonal(flat);
    }
    const points = [], kinds = [], routeStart = new Uint32Array(edges + 1);
    for (let e = 0; e < edges; e += 1) {
      routeStart[e] = kinds.length;
      const route = routes[e];
      for (let i = 0; i < route.points.length; i += 1) points.push(route.points[i]);
      for (const type of route.types) kinds.push(type);
      for (let i = 1; i < route.points.length; i += 2) height = Math.max(height, route.points[i] + m.margin);
    }
    routeStart[edges] = kinds.length;
    const back = new Uint8Array(edges);
    for (let e = 0; e < edges; e += 1) back[e] = kind[e] === BACK || kind[e] === LOOP || (kind[e] === CROSS && bandOf[to[e]] < bandOf[from[e]]) ? 1 : 0;
    stats.tracks = info.reduce((sum, band) => sum + (band.tracks ?? 0), 0) + corridorTracks.reduce((sum, t) => sum + t, 0) + highway.tracks;
    stats.broken = info.reduce((sum, band) => sum + (band.broken ?? 0), 0) + corridorLined.reduce((sum, lined) => sum + lined.broken, 0) + highway.broken;
    stats.columns = C;
    stats.ms.route = Math.round(now() - started);
    const laid = triskel.filter(Boolean).length;
    const realmReport = keys.map((key, b) => ({key, engine: triskel[b] ? 'triskel' : 'layered', reason: triskel[b] ? null : reasons[b] ?? null}));
    return {x, y, w, h: state.h, layer: I.layer, back, lanes, width, height, top: m.margin, routes: Float32Array.from(points), routeTypes: Uint8Array.from(kinds), routeStart, stats,
      engine: {name: laid ? 'triskel' : 'layered', revision: report.revision, triskel: laid, realms: realmReport, failure: report.failure}};
  }

  /** A band laid out by Triskel: its card boxes and the routes inside it,
   * band-local like a layered band's. Its drawing starts at 0, 0
   * (graph-layout-v1), its waypoints included. */
  function triskelBand(I, band, result, out, m) {
    const {from, to, w, h} = I;
    const lx = new Map(), ly = new Map();
    let right = result.width, cards = 0, bottom = result.height;
    band.cards.forEach((v, i) => {
      lx.set(v, result.nodes[i][0]); ly.set(v, result.nodes[i][1] + m.lanePadTop);
      cards = Math.max(cards, result.nodes[i][0] + w[v]); bottom = Math.max(bottom, result.nodes[i][1] + h[v]);
    });
    const inner = [...band.forward, ...band.backs, ...band.loops].sort((a, b) => a - b);
    const local = band.triskelEdges ?? inner;
    local.forEach((e, i) => {
      if (from[e] === to[e]) {
        // Recursion: a tight loop on the card's right edge, not Triskel's
        // loop around the whole row.
        const v = from[e], edge = lx.get(v) + w[v], low = ly.get(v) + Math.max(30, h[v] - 14);
        out.routes[e] = {points: [edge, low, edge + 16, low, edge + 16, ly.get(v) + 15, edge, ly.get(v) + 15], types: [MOVE, CORNER, CORNER, LINE]};
        right = Math.max(right, edge + 16);
        return;
      }
      out.routes[e] = orthogonal(result.edges[i], 0);
      const points = out.routes[e].points;
      for (let k = 0; k < points.length; k += 2) { points[k + 1] += m.lanePadTop; right = Math.max(right, points[k]); bottom = Math.max(bottom, points[k + 1] - m.lanePadTop); }
    });
    const contentW = Math.max(right, cards), boxes = {lx: new Float64Array(I.count), ly: new Float64Array(I.count)};
    for (const v of band.cards) { boxes.lx[v] = lx.get(v); boxes.ly[v] = ly.get(v); }
    return {triskel: true, lx: boxes.lx, ly: boxes.ly, contentW, contentH: bottom, gutterW: 0, w: 2 * m.lanePadX + contentW, h: m.lanePadTop + bottom + m.lanePadBottom, tracks: 0, broken: 0};
  }

  /** Ways out of and into a Triskel band for its calls between bands. */
  function triskelEscapes(I, band, own, sides, out, m) {
    const {from, to, w, h} = I;
    const space = freeSpace(own.lx, own.ly, w, h, band.cards, [...band.forward, ...band.backs, ...band.loops].map(e => out.routes[e]));
    const edgeX = s => (s < 0 ? -m.lanePadX : own.contentW + m.lanePadX);
    for (const e of band.crossOut) {
      const v = from[e], found = escape(space, v, [own.lx[v], own.ly[v], own.lx[v] + w[v], own.ly[v] + h[v]], true, sides.outSide[e], edgeX(sides.outSide[e]), m);
      if (!found) return false;
      out.exit[e] = {x: found.x, y0: own.ly[v] + h[v], y: found.y, lo: found.y - m.trackGap, hi: found.y + m.trackGap};
    }
    for (const e of band.crossIn) {
      const v = to[e], found = escape(space, v, [own.lx[v], own.ly[v], own.lx[v] + w[v], own.ly[v] + h[v]], false, sides.inSide[e], edgeX(sides.inSide[e]), m);
      if (!found) return false;
      out.entry[e] = {x: found.x, y1: own.ly[v], y: found.y, lo: found.y - m.trackGap, hi: found.y + m.trackGap};
    }
    return true;
  }

  /** The layered layout, then Triskel for the realms the client keeps when
   * `engine` is triskel. The engine report says why each other realm
   * stayed: Triskel would draw it much wider (a wide fan of calls, which
   * Triskel does not stack) or taller, it is past the size Triskel runs on
   * unasked (`all` asks), it was stopped, or the route is missing or fails.
   * `progress` hears {stage: 'triskel'} once a request is sent; `signal`
   * stops it and keeps the layered layout. */
  async function runAsync({graph, metrics = METRICS, engine, all = false}, {signal = null, progress = null} = {}) {
    const m = {...METRICS, ...metrics}, state = layered(graph, m), {I} = state;
    const outcomes = I.bands.map(band => ({reason: {code: band.cards.length < 2 ? 'one_card' : 'not_served'}}));
    const report = {revision: null, failure: null};
    if (engine === 'triskel') {
      const sized = realmGraphs(graph, state, m);
      const answer = await graphLayoutClient.layOut(sized.map(item => item.graph), {all, signal, onSend: () => progress?.({stage: 'triskel'})});
      sized.forEach((item, index) => { outcomes[item.lane] = answer.outcomes[index]; });
      report.revision = answer.revision;
      report.failure = answer.failure;
    }
    return assemble(graph, state, outcomes, report, m);
  }

  /** Triskel's input: each band of two or more cards as graph-layout-v1
   * takes it, sized as its layered drawing with its calls between bands on
   * their usual sides, {lane, key, graph}. Each band keeps its calls in the
   * order Triskel answers them (`triskelEdges`). */
  function realmGraphs(graph, state, m = state.m) {
    const {I} = state, probe = routeState(I), sized = [];
    for (const band of I.bands) {
      if (band.cards.length < 2) continue;
      const side = new Int8Array(I.edges);
      for (const e of band.crossOut) side[e] = 1;
      for (const e of band.crossIn) side[e] = -1;
      const own = routeBand(I, band, side, probe, m);
      const localIndex = new Map(band.cards.map((v, i) => [v, i]));
      band.triskelEdges = [...band.forward, ...band.backs, ...band.loops].sort((a, b) => a - b);
      sized.push({lane: band.index, key: band.key, graph: {nodes: band.cards.map(v => [state.w[v], state.h[v]]),
        edges: band.triskelEdges.map(e => [localIndex.get(graph.from[e]), localIndex.get(graph.to[e])]), width: own.contentW + own.gutterW, height: own.contentH}});
    }
    return sized;
  }

  /* The Graph pane's band interface (flow_graph_worker.js): the layered
   * layout is drawn first, each realm's Triskel answer is swapped in when it
   * comes, a refold keeps the band order and each unchanged band's answer,
   * and a lineage is laid out on its own, left to right. A state is
   * `layered`'s with the metrics (`m`) and each band's outcome and the
   * report; it stays where the layout was made. */

  /** The layered layout and its state: every band layered, or with the
   * outcome `kept` gives its key. `order` keeps a band order. */
  function layeredBands(graph, metrics = METRICS, order = null, kept = () => null, report = {revision: null, failure: null}) {
    const m = {...METRICS, ...metrics}, state = layered(graph, m, order);
    state.m = m;
    state.outcomes = state.I.bands.map(band => kept(band.key) ?? {reason: {code: band.cards.length < 2 ? 'one_card' : 'not_served'}});
    state.report = report;
    return {layout: assemble(graph, state, state.outcomes, state.report, m), state};
  }
  /** The layout with `outcomes` per band ({result}, Triskel's, or {reason});
   * the state keeps them for the next call. */
  function withRealms(graph, state, outcomes, report) {
    state.outcomes = outcomes; state.report = report;
    return assemble(graph, state, outcomes, report, state.m);
  }
  /** A refold's layout: the bands keep `previous`'s order, and each lane in
   * `keep` its outcome, so Triskel is not asked again for it. A kept lane
   * must hold the same cards and calls inside it, in the same order, in both
   * graphs. Layers, order and placement are a band's own, so a kept band
   * whose calls to other bands also stayed draws as it did. A lane new to
   * the graph takes call order again. */
  function relayout(graph, previous, keep, metrics = previous.m) {
    const index = new Map(previous.keys.map((key, band) => [key, band]));
    for (let v = 0; v < graph.count; v += 1) if (!index.has(graph.lane[v])) return layeredBands(graph, metrics);
    const present = new Set(graph.lane), order = previous.keys.filter(key => present.has(key));
    return layeredBands(graph, metrics, order, key => (keep.has(key) ? previous.outcomes[index.get(key)] : null), previous.report);
  }
  /** A lineage: the layered layout turned to read left to right, so realms
   * are columns in call order, each from its top, and causes sit left of
   * what they led to (`direction` right). */
  function lineage(graph, metrics = METRICS) {
    const m = {...METRICS, ...metrics};
    // A band's side pads become its top and bottom: the top holds its name.
    // One column turned is one row of realms.
    const {layout: local} = layeredBands({...graph, w: graph.h, h: graph.w},
      {...m, lanePadX: m.lanePadTop, lanePadTop: m.lanePadX, lanePadBottom: m.lanePadX, aspect: 0, centre: false});
    const routes = Float32Array.from(local.routes);
    for (let i = 0; i < routes.length; i += 2) { const x = routes[i]; routes[i] = routes[i + 1]; routes[i + 1] = x; }
    return {x: local.y, y: local.x, w: local.h, h: local.w, layer: local.layer, back: local.back, routes, routeTypes: local.routeTypes, routeStart: local.routeStart,
      lanes: local.lanes.map(lane => ({key: lane.key, x: lane.y, y: lane.x, w: lane.h, h: lane.w})), width: local.height, height: local.width, direction: 'right',
      engine: {name: 'layered', revision: null, triskel: false, realms: [], failure: null}};
  }
  const transfer = layout => [layout.x.buffer, layout.y.buffer, layout.w.buffer, layout.h.buffer, layout.layer.buffer, layout.back.buffer,
    layout.routes.buffer, layout.routeTypes.buffer, layout.routeStart.buffer];
  return {METRICS, ROUTE: {MOVE, CURVE, LINE, CORNER}, runAsync, transfer, layered: layeredBands, realmGraphs, withRealms, relayout, lineage};
})();

if (typeof importScripts === 'function') {
  importScripts('graph_layout_client.js');
  // The block graph worker's protocol: {cancel: id} stops Triskel for that
  // job, and {id, progress} reports a stage before the answer.
  const running = new Map();
  self.onmessage = async event => {
    const {id, cancel} = event.data;
    if (cancel !== undefined) { running.get(cancel)?.abort(); return; }
    const controller = new AbortController();
    running.set(id, controller);
    try {
      const result = await flowGraphLayout.runAsync(event.data, {signal: controller.signal, progress: stage => self.postMessage({id, progress: stage})});
      self.postMessage({id, ok: true, result}, flowGraphLayout.transfer(result));
    } catch (error) {
      self.postMessage({id, ok: false, error: error?.message ?? 'Layout failed.'});
    } finally {
      running.delete(id);
    }
  };
}
