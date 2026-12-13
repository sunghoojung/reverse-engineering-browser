/* Routing for the session flow graph's layout (flowGraphLayout in
 * flow_graph_layout.js): the route point types, the channels in each gap
 * with a line for every run, orthogonal routes, and the corridors and
 * columns that calls between bands take. */
'use strict';

const flowGraphLayoutRoute = (() => {
  const {minHeap, SHORT, LONG, BACK, CROSS} = flowGraphLayoutOrder;

  /* Route point types: the segment that arrives at the point. A corner is
   * rounded toward the next point. */
  const MOVE = 0, CURVE = 1, LINE = 2, CORNER = 3;
  /* The far end of a run that leaves a band for a corridor, in band units. */
  const FAR = 1e7;

  // Channels -----------------------------------------------------------------

  /** A growable set of horizontal runs: x1 < x2, the direction each end's
   * vertical leaves the run's line (-1 up, +1 down), whether an end is far
   * (in a corridor, so it meets no other end), the edge and which of its
   * runs it is. */
  function runSet() {
    let capacity = 64;
    const R = {length: 0};
    const fields = {x1: Float64Array, x2: Float64Array, key: Float64Array, d1: Int8Array, d2: Int8Array, far: Uint8Array, gap: Int32Array, edge: Int32Array, which: Uint8Array, track: Int32Array};
    for (const [name, Type] of Object.entries(fields)) R[name] = new Type(capacity);
    R.add = (gap, xa, da, xb, db, far, edge, which) => {
      if (R.length === capacity) {
        capacity *= 2;
        for (const [name, Type] of Object.entries(fields)) { const grown = new Type(capacity); grown.set(R[name]); R[name] = grown; }
      }
      const i = R.length++;
      const swap = xb < xa;
      R.x1[i] = swap ? xb : xa; R.x2[i] = swap ? xa : xb; R.d1[i] = swap ? db : da; R.d2[i] = swap ? da : db;
      R.far[i] = swap ? ((far & 1) << 1) | ((far & 2) >> 1) : far;
      R.gap[i] = gap; R.edge[i] = edge; R.which[i] = which;
      return i;
    };
    return R;
  }

  let treeMax = new Int32Array(0), treeLazy = new Int32Array(0);
  function treeQuery(node, l, r, ql, qr) {
    if (qr < l || r < ql) return -1;
    if (ql <= l && r <= qr) return treeMax[node];
    treePush(node);
    const mid = (l + r) >> 1;
    return Math.max(treeQuery(2 * node, l, mid, ql, qr), treeQuery(2 * node + 1, mid + 1, r, ql, qr));
  }
  function treeSet(node, l, r, ql, qr, value) {
    if (qr < l || r < ql) return;
    if (ql <= l && r <= qr) { treeMax[node] = value; treeLazy[node] = value; return; }
    treePush(node);
    const mid = (l + r) >> 1;
    treeSet(2 * node, l, mid, ql, qr, value); treeSet(2 * node + 1, mid + 1, r, ql, qr, value);
    treeMax[node] = Math.max(treeMax[2 * node], treeMax[2 * node + 1]);
  }
  function treePush(node) {
    const value = treeLazy[node];
    if (value < 0) return;
    treeMax[2 * node] = treeMax[2 * node + 1] = treeLazy[2 * node] = treeLazy[2 * node + 1] = value;
    treeLazy[node] = -1;
  }

  /**
   * Lines for the runs `list` of one channel, top first. Each run takes the
   * line under the lowest earlier run it overlaps (a skyline over a segment
   * tree), so overlapping runs never share a line and runs on one line keep
   * `runGap` apart. The order avoids crossings: runs whose two verticals go
   * up come first, inner ones first; then runs that come down from above
   * and go on down, a rightward one higher the further right it starts and
   * a leftward one higher the further left it starts (either way its
   * verticals then miss the other runs); then runs whose verticals both go
   * down, outer ones first. Whatever that order says, a run with a vertical
   * coming down from above within trackGap / 2 of another run's vertical
   * going on down is above that run, so the two never overlap; a cycle of
   * such constraints (two calls that swap places) is broken and counted.
   * Returns {tracks, broken}.
   */
  function assignTracks(R, list, m) {
    const k = list.length;
    if (!k) return {tracks: 0, broken: 0};
    for (const i of list) {
      const up1 = R.d1[i] < 0, up2 = R.d2[i] < 0, length = R.x2[i] - R.x1[i];
      R.key[i] = up1 && up2 ? length : !up1 && !up2 ? 2e9 - length : 1e9 + (up1 ? -R.x1[i] : R.x2[i]);
    }
    const ordered = list.slice().sort((a, b) => R.key[a] - R.key[b] || a - b);
    // Constraints between ends that meet: up end above down end.
    const ends = [];
    for (const i of list) {
      if (!(R.far[i] & 1)) ends.push([R.x1[i], R.d1[i], i]);
      if (!(R.far[i] & 2)) ends.push([R.x2[i], R.d2[i], i]);
    }
    ends.sort((a, b) => a[0] - b[0]);
    const tolerance = m.trackGap / 2, after = new Map();
    let constraints = 0;
    for (let a = 0, lo = 0; a < ends.length; a += 1) {
      if (ends[a][1] >= 0) continue;
      while (ends[lo][0] < ends[a][0] - tolerance) lo += 1;
      for (let b = lo; b < ends.length && ends[b][0] <= ends[a][0] + tolerance; b += 1) {
        if (ends[b][1] <= 0 || ends[b][2] === ends[a][2]) continue;
        if (!after.has(ends[a][2])) after.set(ends[a][2], []);
        after.get(ends[a][2]).push(ends[b][2]); constraints += 1;
      }
    }
    let sequence = ordered, broken = 0;
    if (constraints) {
      const waiting = new Map();
      for (const targets of after.values()) for (const b of targets) waiting.set(b, (waiting.get(b) ?? 0) + 1);
      const rank = new Map(ordered.map((i, r) => [i, r]));
      const ready = minHeap((a, b) => rank.get(a) < rank.get(b)), done = new Set();
      for (const i of ordered) if (!waiting.get(i)) ready.push(i);
      sequence = [];
      let cursor = 0;
      while (sequence.length < k) {
        let i;
        if (ready.size) i = ready.pop();
        else {
          // A cycle: force the first run left in the preferred order.
          while (done.has(ordered[cursor])) cursor += 1;
          i = ordered[cursor]; broken += 1;
        }
        if (done.has(i)) continue;
        done.add(i); sequence.push(i);
        for (const b of after.get(i) ?? []) {
          const left = waiting.get(b) - 1;
          waiting.set(b, left);
          if (left === 0 && !done.has(b)) ready.push(b);
        }
      }
    }
    // Skyline over the runs' padded extents.
    const coords = new Float64Array(2 * k);
    list.forEach((i, j) => { coords[2 * j] = R.x1[i] - m.runGap / 2; coords[2 * j + 1] = R.x2[i] + m.runGap / 2; });
    coords.sort();
    let unique = 0;
    for (let j = 0; j < coords.length; j += 1) if (!j || coords[j] !== coords[unique - 1]) coords[unique++] = coords[j];
    const index = value => { let lo = 0, hi = unique - 1; while (lo < hi) { const mid = (lo + hi) >> 1; if (coords[mid] < value) lo = mid + 1; else hi = mid; } return lo; };
    if (treeMax.length < 4 * unique) { treeMax = new Int32Array(4 * unique); treeLazy = new Int32Array(4 * unique); }
    treeMax.fill(-1, 0, 4 * unique); treeLazy.fill(-1, 0, 4 * unique);
    let tracks = 0;
    for (const i of sequence) {
      const lo = index(R.x1[i] - m.runGap / 2), hi = index(R.x2[i] + m.runGap / 2);
      const track = treeQuery(1, 0, unique - 1, lo, hi) + 1;
      treeSet(1, 0, unique - 1, lo, hi, track);
      R.track[i] = track;
      tracks = Math.max(tracks, track + 1);
    }
    return {tracks, broken};
  }

  /** Height of a gap with `tracks` lines, and the y of line t in it. */
  const gapHeight = (tracks, inner, m) => {
    const need = tracks ? 2 * m.trackPad + (tracks - 1) * m.trackGap : 0;
    return inner ? Math.max(m.gapY, need) : need;
  };
  const lineY = (top, height, tracks, t, m) => top + (height - (tracks - 1) * m.trackGap) / 2 + t * m.trackGap;

  /**
   * Ports along one side of a card, in list order and `step` apart within
   * [lo, hi + (k - 1) * step], each as near `want[i]` as the order allows. A
   * port that can make its call straight (`straight[i]`) is moved only by
   * another such port, and the rest fan around them. In q = port - i * step
   * order and spacing are q nondecreasing, so this pools adjacent violators
   * (isotonic regression): a pool sits at the lower median of its straight
   * ports, so one of two that collide stays straight, or at the mean of the
   * rest when it has none.
   */
  function fitPorts(want, straight, k, step, lo, hi, port) {
    const start = new Int32Array(k), value = new Float64Array(k), sum = new Float64Array(k), count = new Int32Array(k), medians = [];
    let n = 0;
    for (let i = 0; i < k; i += 1) {
      const q = want[i] - i * step;
      start[n] = i; value[n] = q;
      medians[n] = straight[i] ? [q] : null; sum[n] = straight[i] ? 0 : q; count[n] = straight[i] ? 0 : 1;
      n += 1;
      while (n > 1 && value[n - 2] > value[n - 1]) {
        const a = medians[n - 2], b = medians[n - 1];
        const merged = !a ? b : !b ? a : mergeSorted(a, b);
        medians[n - 2] = merged; sum[n - 2] += sum[n - 1]; count[n - 2] += count[n - 1];
        value[n - 2] = merged ? merged[(merged.length - 1) >> 1] : sum[n - 2] / count[n - 2];
        n -= 1;
      }
    }
    for (let b = 0; b < n; b += 1) {
      const q = Math.min(hi, Math.max(lo, value[b])), end = b + 1 < n ? start[b + 1] : k;
      for (let i = start[b]; i < end; i += 1) port[i] = q + i * step;
    }
  }
  const mergeSorted = (a, b) => {
    const merged = new Array(a.length + b.length);
    let i = 0, j = 0, o = 0;
    while (i < a.length && j < b.length) merged[o++] = a[i] <= b[j] ? a[i++] : b[j++];
    while (i < a.length) merged[o++] = a[i++];
    while (j < b.length) merged[o++] = b[j++];
    return merged;
  };

  /**
   * Ports, runs, lines and rows of one layered band, and the routes of the
   * calls inside it, band-local (x from the band content's left edge, y from
   * the band's top). `side[e]` is where a call between bands leaves or
   * enters this band: -1 left, +1 right. A call between bands is routed to
   * the band's edge here: its exit and entry are recorded for the corridors.
   */
  function routeBand(I, band, side, out, m) {
    const {from, to, w, h, layer, kind, segOf, x} = I, {L} = band;
    // Rows and the gutter.
    const rowH = new Float64Array(L);
    for (const v of band.cards) rowH[layer[v]] = Math.max(rowH[layer[v]], h[v]);
    const contentW = band.width ?? 0, {pieceAt, pieceCount, pieceLo, pieceX} = I;
    const topX = e => pieceX[pieceAt[segOf[e] - I.count]], bottomX = e => pieceX[pieceAt[segOf[e] - I.count] + pieceCount[segOf[e] - I.count] - 1];
    // Gutter lines for the back edges: inner lines for the shorter ones, so a
    // back edge nested in another never crosses it; lines are shared only by
    // back edges that share no gap.
    const gutterTrack = new Map(), lines = [];
    const backs = band.backs.slice().sort((a, b) => (layer[from[a]] - layer[to[a]]) - (layer[from[b]] - layer[to[b]]) || layer[to[a]] - layer[to[b]] || a - b);
    for (const e of backs) {
      const lo = layer[to[e]], hi = layer[from[e]] + 1;
      let t = 0;
      while (t < lines.length && lines[t].some(([a, b]) => lo <= b && a <= hi)) t += 1;
      if (t === lines.length) lines.push([]);
      lines[t].push([lo, hi]); gutterTrack.set(e, t);
    }
    const gutterW = lines.length ? m.gutter + (lines.length - 1) * m.trackGap : 0;
    const gutterX = e => contentW + m.gutter + gutterTrack.get(e) * m.trackGap;
    // Ports: a card's calls leave its bottom and enter its top in the order
    // of where their other end goes, so bundles do not cross at the card. A
    // call that can be drawn straight (its piece, or for a call to the next
    // layer the card at its other end, over or under the card's ports) takes
    // that place and the others fan out from the centre around it; back edges
    // take the right end, toward the gutter, and calls between bands the end
    // on their side.
    const nextX = e => (kind[e] === LONG ? topX(e) : kind[e] === BACK ? gutterX(e) : kind[e] === CROSS ? side[e] * FAR + e * 1e-3 : x[to[e]]);
    const prevX = e => (kind[e] === LONG ? bottomX(e) : kind[e] === BACK ? gutterX(e) : kind[e] === CROSS ? side[e] * FAR + e * 1e-3 : x[from[e]]);
    const reachOf = v => Math.max(0, w[v] / 2 - m.portInset);
    // Where a call to the next layer runs straight: over both cards' ports,
    // nearest the middle of their centres; NaN when they do not overlap.
    const straightShort = e => {
      const a = from[e], b = to[e], lo = Math.max(x[a] - reachOf(a), x[b] - reachOf(b)), hi = Math.min(x[a] + reachOf(a), x[b] + reachOf(b));
      return lo <= hi ? Math.min(hi, Math.max(lo, (x[a] + x[b]) / 2)) : NaN;
    };
    const outs = new Map(), ins = new Map();
    const listOf = (map, v) => { let list = map.get(v); if (!list) map.set(v, list = []); return list; };
    for (const e of band.forward) { listOf(outs, from[e]).push(e); listOf(ins, to[e]).push(e); }
    for (const e of band.backs) { listOf(outs, from[e]).push(e); listOf(ins, to[e]).push(e); }
    for (const e of band.crossOut) listOf(outs, from[e]).push(e);
    for (const e of band.crossIn) listOf(ins, to[e]).push(e);
    let want = new Float64Array(16), straight = new Uint8Array(16), port = new Float64Array(16);
    const spread = (v, list, key, target) => {
      const k = list.length, cx = x[v], half = reachOf(v);
      const straightAt = e => {
        const at = kind[e] === LONG ? key(e) : kind[e] === SHORT ? straightShort(e) : NaN;
        return Math.abs(at - cx) <= half ? at : NaN;
      };
      if (k === 1) { const at = straightAt(list[0]); target[list[0]] = at === at ? at : cx; return; }
      list.sort((a, b) => key(a) - key(b) || a - b);
      if (want.length < k) { want = new Float64Array(2 * k); straight = new Uint8Array(2 * k); port = new Float64Array(2 * k); }
      const step = Math.min(m.portGap, 2 * half / (k - 1));
      for (let i = 0; i < k; i += 1) {
        const at = straightAt(list[i]);
        straight[i] = at === at ? 1 : 0;
        want[i] = at === at ? at : cx + (i - (k - 1) / 2) * step;
      }
      fitPorts(want, straight, k, step, cx - half, cx + half - (k - 1) * step, port);
      for (let i = 0; i < k; i += 1) target[list[i]] = port[i];
    };
    outs.forEach((list, v) => spread(v, list, nextX, out.outX));
    ins.forEach((list, v) => spread(v, list, prevX, out.inX));
    // Runs per gap: gap g is over layer g (gap L under the last layer).
    const R = runSet();
    const jog = (gap, xa, da, xb, db, far, e, which) => {
      if (!far && Math.abs(xa - xb) < 0.5) { out.jog[2 * e + which] = -1; return; }
      out.jog[2 * e + which] = R.add(gap, xa, da, xb, db, far, e, which);
    };
    for (const e of band.forward) {
      const a = from[e], b = to[e];
      if (kind[e] === SHORT) jog(layer[a] + 1, out.outX[e], -1, out.inX[e], 1, 0, e, 0);
      else {
        // Down the call's pieces, jogging between them in the gap over each.
        const k0 = pieceAt[segOf[e] - I.count], k1 = k0 + pieceCount[segOf[e] - I.count] - 1;
        jog(layer[a] + 1, out.outX[e], -1, pieceX[k0], 1, 0, e, 0);
        for (let k = k0 + 1; k <= k1; k += 1) out.joint[k] = R.add(pieceLo[k], pieceX[k - 1], -1, pieceX[k], 1, 0, e, 2);
        jog(layer[b], pieceX[k1], -1, out.inX[e], 1, 0, e, 1);
      }
    }
    for (const e of band.backs) { jog(layer[from[e]] + 1, out.outX[e], -1, gutterX(e), -1, 0, e, 0); jog(layer[to[e]], gutterX(e), 1, out.inX[e], 1, 0, e, 1); }
    for (const e of band.crossOut) jog(layer[from[e]] + 1, out.outX[e], -1, side[e] * FAR, out.exitDir[e], 2, e, 0);
    for (const e of band.crossIn) jog(layer[to[e]], side[e] * FAR, out.entryDir[e], out.inX[e], 1, 1, e, 1);
    const byGap = Array.from({length: L + 1}, () => []);
    for (let i = 0; i < R.length; i += 1) byGap[R.gap[i]].push(i);
    const gapTracks = new Int32Array(L + 1), gapTop = new Float64Array(L + 1), gapH = new Float64Array(L + 1), rowTop = new Float64Array(L);
    let broken = 0, tracksTotal = 0;
    for (let g = 0; g <= L; g += 1) { const result = assignTracks(R, byGap[g], m); gapTracks[g] = result.tracks; broken += result.broken; tracksTotal += result.tracks; }
    let cursor = m.lanePadTop;
    for (let g = 0; g <= L; g += 1) {
      gapTop[g] = cursor; gapH[g] = gapHeight(gapTracks[g], g > 0 && g < L, m); cursor += gapH[g];
      if (g < L) { rowTop[g] = cursor; cursor += rowH[g]; }
    }
    const height = cursor + m.lanePadBottom;
    const runY = i => lineY(gapTop[R.gap[i]], gapH[R.gap[i]], gapTracks[R.gap[i]], R.track[i], m);
    for (const v of band.cards) out.cardY[v] = rowTop[layer[v]];
    // Routes inside the band; the band's own frame, shifted when placed.
    const route = (e, flat) => { out.routes[e] = orthogonal(flat); };
    for (const e of band.forward) {
      const a = from[e], b = to[e], sx = out.outX[e], tx = out.inX[e], sy = rowTop[layer[a]] + h[a], ty = rowTop[layer[b]];
      // A run skipped as under half a pixel keeps the vertical where it is.
      const flat = [sx, sy];
      let cx = sx;
      const along = (run, nx) => { if (run >= 0) { const y = runY(run); flat.push(cx, y, nx, y); cx = nx; } };
      if (kind[e] === SHORT) along(out.jog[2 * e], tx);
      else {
        const k0 = pieceAt[segOf[e] - I.count], k1 = k0 + pieceCount[segOf[e] - I.count] - 1;
        along(out.jog[2 * e], pieceX[k0]);
        for (let k = k0 + 1; k <= k1; k += 1) along(out.joint[k], pieceX[k]);
        along(out.jog[2 * e + 1], tx);
      }
      flat.push(cx, ty);
      route(e, flat);
    }
    for (const e of band.backs) {
      const a = from[e], b = to[e], gx = gutterX(e), down = runY(out.jog[2 * e]), up = runY(out.jog[2 * e + 1]);
      route(e, [out.outX[e], rowTop[layer[a]] + h[a], out.outX[e], down, gx, down, gx, up, out.inX[e], up, out.inX[e], rowTop[layer[b]]]);
    }
    // Recursion: out of the right edge low, through the room kept beside the
    // card, and back in at its right edge under the header; a second self
    // call loops outside the first.
    const loopIndex = new Map();
    for (const e of band.loops) {
      const v = from[e], k = loopIndex.get(v) ?? 0, edge = x[v] + w[v] / 2, reach = m.loop + k * m.trackGap;
      loopIndex.set(v, k + 1);
      const y0 = rowTop[layer[v]], low = y0 + Math.max(30, h[v] - 14) - k * 3, high = y0 + 15 + k * 3;
      out.routes[e] = {points: [edge, low, edge + reach, low, edge + reach, high, edge, high], types: [MOVE, CORNER, CORNER, LINE]};
    }
    for (const e of band.crossOut) {
      const a = from[e], i = out.jog[2 * e], g = R.gap[i];
      out.exit[e] = {x: out.outX[e], y0: rowTop[layer[a]] + h[a], y: runY(i), lo: gapTop[g], hi: gapTop[g] + gapH[g]};
    }
    for (const e of band.crossIn) {
      const b = to[e], i = out.jog[2 * e + 1], g = R.gap[i];
      out.entry[e] = {x: out.inX[e], y1: rowTop[layer[b]], y: runY(i), lo: gapTop[g], hi: gapTop[g] + gapH[g]};
    }
    return {contentW, contentH: height - m.lanePadTop - m.lanePadBottom, gutterW, w: 2 * m.lanePadX + contentW + gutterW, h: height, tracks: tracksTotal, broken};
  }

  /** A route through corner points (graphLayoutClient.routePoints drops
   * repeats and straight-through points): the first point moves, the last is
   * a line, the rest are rounded corners. */
  function orthogonal(flat, dx = 0) {
    const points = graphLayoutClient.routePoints(flat, dx), last = points.length / 2 - 1;
    return {points, types: Array.from({length: last + 1}, (_, k) => (k === 0 ? MOVE : k === last ? LINE : CORNER))};
  }

  // Triskel bands --------------------------------------------------------------

  /** A Triskel band's segments and card boxes, to route calls between bands
   * out of it without touching a card or running along one of its lines. */
  function freeSpace(lx, ly, w, h, members, routes) {
    const boxes = members.map(v => [lx[v], ly[v], lx[v] + w[v], ly[v] + h[v], v]), horizontal = [], vertical = [];
    for (const route of routes) {
      if (!route) continue;
      const p = route.points;
      for (let i = 2; i < p.length; i += 2) {
        if (Math.abs(p[i + 1] - p[i - 1]) < 0.01) horizontal.push([p[i - 1], Math.min(p[i - 2], p[i]), Math.max(p[i - 2], p[i])]);
        else if (Math.abs(p[i] - p[i - 2]) < 0.01) vertical.push([p[i], Math.min(p[i - 1], p[i + 1]), Math.max(p[i - 1], p[i + 1])]);
      }
    }
    return {boxes, horizontal, vertical};
  }

  /** A way out of (or into) a card of a Triskel band to the band's `side`:
   * a vertical from the card's bottom (or to its top) at a port, and a run
   * along the free height under (or over) it to the band's edge, with no
   * card in the way and clear of the band's lines and earlier ways out.
   * Returns {x, y} (the port and the run's height) or null. */
  function escape(space, v, box, exit, side, edgeX, m) {
    const [x0, y0, x1, y1] = box, clear = m.trackGap / 2, pad = 6;
    const blocked = (ax, ay, bx, by) => {
      const lx = Math.min(ax, bx), hx = Math.max(ax, bx), ly = Math.min(ay, by), hy = Math.max(ay, by);
      for (const [cx0, cy0, cx1, cy1, u] of space.boxes) if (u !== v && hx > cx0 - pad && lx < cx1 + pad && hy > cy0 - pad && ly < cy1 + pad) return true;
      if (Math.abs(ay - by) < 0.01) { for (const [y, a, b] of space.horizontal) if (Math.abs(y - ay) < clear && hx > a - clear && lx < b + clear) return true; }
      else for (const [x, a, b] of space.vertical) if (Math.abs(x - ax) < clear && hy > a - clear && ly < b + clear) return true;
      return false;
    };
    const ports = [0];
    for (let k = 1; k * m.portGap < (x1 - x0) / 2 - m.portInset; k += 1) ports.push(k * m.portGap, -k * m.portGap);
    for (let step = 0; step < 24; step += 1) {
      const y = exit ? y1 + m.trackPad + step * m.trackGap : y0 - m.trackPad - step * m.trackGap;
      for (const offset of ports) {
        const px = (x0 + x1) / 2 + offset;
        if (blocked(px, exit ? y1 : y0, px, y) || blocked(px, y, edgeX, y)) continue;
        space.vertical.push([px, Math.min(y, exit ? y1 : y0), Math.max(y, exit ? y1 : y0)]);
        space.horizontal.push([y, Math.min(px, edgeX), Math.max(px, edgeX)]);
        return {x: px, y};
      }
    }
    return null;
  }

  // Bands, columns and corridors ---------------------------------------------

  /** Columns of bands, in band order, as tall as makes the whole drawing
   * nearest `aspect` (width over height); the next band starts a new column
   * when the current one would grow past that height. */
  function packColumns(sizes, m) {
    const n = sizes.length;
    if (!n) return [];
    let tallest = 0, total = 0;
    for (const {h} of sizes) { tallest = Math.max(tallest, h); total += h; }
    total += (n - 1) * m.laneGap;
    const columnsFor = limit => {
      const columns = [];
      let current = null;
      sizes.forEach(({h}, band) => {
        if (!current || current.h + m.laneGap + h > limit + 0.5) columns.push(current = {bands: [], h: -m.laneGap, w: 0});
        current.bands.push(band); current.h += m.laneGap + h; current.w = Math.max(current.w, sizes[band].w);
      });
      return columns;
    };
    // An aspect of 0 asks for one column: a lineage, read sideways, is one
    // row of realms.
    if (!(m.aspect > 0)) return columnsFor(Infinity);
    const score = columns => {
      let width = 2 * m.margin + (columns.length - 1) * m.laneGap, height = 0;
      for (const column of columns) { width += column.w; height = Math.max(height, column.h); }
      height += 2 * m.margin;
      return Math.abs(Math.log(width / height / m.aspect)) + 1e-9 * width * height;
    };
    let best = null, bestScore = Infinity;
    const candidates = new Set([tallest, total]);
    if (n <= 48) for (let i = 0; i < n; i += 1) { let sum = -m.laneGap; for (let j = i; j < n; j += 1) { sum += m.laneGap + sizes[j].h; if (sum >= tallest) candidates.add(sum); } }
    else for (let k = 0; k <= 256; k += 1) candidates.add(tallest * Math.pow(total / tallest, k / 256));
    for (const limit of candidates) {
      const columns = columnsFor(limit), value = score(columns);
      if (value < bestScore) { bestScore = value; best = columns; }
    }
    return best;
  }

  /** Corridor lines for the calls between bands that run along one corridor:
   * calls whose two runs come from the column on its left take the inner
   * lines on that side (shorter ones nearer), calls from the right column
   * the lines on the right, and the rest the lines between; one line holds
   * calls whose heights keep `runGap` apart. A run from the left column
   * ends at its line and a run from the right column starts at its own, so
   * where two of the middle calls have such runs at one height (within
   * trackGap / 2), the line of the run from the left goes left of the other
   * line, or the two runs would overlap; a cycle of those is broken and
   * counted. Returns {tracks, broken}. */
  function corridorLines(uses, m) {
    const groups = [[], [], []];
    for (const use of uses) groups[use.group].push(use);
    const assign = (list, order) => {
      list.sort(order);
      const lines = [];
      for (const use of list) {
        let t = 0;
        while (t < lines.length && lines[t].some(([a, b]) => use.lo <= b + m.runGap && a <= use.hi + m.runGap)) t += 1;
        if (t === lines.length) lines.push([]);
        lines[t].push([use.lo, use.hi]); use.line = t;
      }
      return lines.length;
    };
    const byLength = (a, b) => (a.hi - a.lo) - (b.hi - b.lo) || a.lo - b.lo || a.edge - b.edge;
    const leftLines = assign(groups[0], byLength), middleLines = assign(groups[1], (a, b) => a.lo - b.lo || a.hi - b.hi || a.edge - b.edge), rightLines = assign(groups[2], byLength);
    const ends = [];
    for (const use of groups[1]) {
      if (!Number.isNaN(use.leftY)) ends.push([use.leftY, -1, use.line]);
      if (!Number.isNaN(use.rightY)) ends.push([use.rightY, 1, use.line]);
    }
    ends.sort((a, b) => a[0] - b[0]);
    const after = Array.from({length: middleLines}, () => []), waiting = new Int32Array(middleLines), tolerance = m.trackGap / 2;
    for (let a = 0, lo = 0; a < ends.length; a += 1) {
      if (ends[a][1] > 0) continue;
      while (ends[lo][0] < ends[a][0] - tolerance) lo += 1;
      for (let b = lo; b < ends.length && ends[b][0] <= ends[a][0] + tolerance; b += 1) {
        if (ends[b][1] < 0 || ends[b][2] === ends[a][2]) continue;
        after[ends[a][2]].push(ends[b][2]); waiting[ends[b][2]] += 1;
      }
    }
    // Lines in their first order where no constraint says otherwise.
    const place = new Int32Array(middleLines), done = new Uint8Array(middleLines), ready = minHeap((a, b) => a < b);
    for (let t = 0; t < middleLines; t += 1) if (!waiting[t]) ready.push(t);
    let placed = 0, cursor = 0, broken = 0;
    while (placed < middleLines) {
      let t;
      if (ready.size) t = ready.pop();
      else { while (done[cursor]) cursor += 1; t = cursor; broken += 1; }
      if (done[t]) continue;
      done[t] = 1; place[t] = placed++;
      for (const b of after[t]) if (--waiting[b] === 0 && !done[b]) ready.push(b);
    }
    for (const use of groups[1]) use.line = leftLines + place[use.line];
    for (const use of groups[2]) use.line = leftLines + middleLines + rightLines - 1 - use.line;
    return {tracks: leftLines + middleLines + rightLines, broken};
  }
  return {MOVE, CURVE, LINE, CORNER, runSet, assignTracks, lineY, routeBand, orthogonal, freeSpace, escape, packColumns, corridorLines};
})();
