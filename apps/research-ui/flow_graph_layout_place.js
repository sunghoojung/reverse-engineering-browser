/* Placement for the session flow graph's layout (flowGraphLayout in
 * flow_graph_layout.js): each band's x coordinates under its width bound,
 * with joints, Brandes and Köpf's alignments, refinement and straightening. */
'use strict';

const flowGraphLayoutPlace = (() => {
  const {fenAdd, fenRange} = flowGraphLayoutOrder;

  // Placement ----------------------------------------------------------------

  /**
   * Coordinates for one band. A call that passes layers is ordered as one
   * segment but placed as one node per layer it passes, so placement can
   * bend it where keeping it straight would push its neighbours sideways.
   * Kept straight everywhere, as Brandes and Köpf keep inner segments, the
   * calls of a busy band push each other into a staircase many times wider
   * than its widest layer; so the band gets a width bound, `slack` over its
   * widest layer, and each layer packed on its own says how far from the
   * band's near edge each of its nodes can go and still leave room for the
   * rest of the layer.
   *
   * Joints are found first (cutJoints), then Brandes and Köpf's four
   * alignments are compacted under the bound (alignPass) and balanced, the
   * calls are shortened sideways (refine), and each call is joined into as
   * few straight runs as its neighbours leave room for (straighten).
   * Returns the band's width.
   */
  function placeBand(I, band, m) {
    if (!band.items.length) return 0;
    const P = placementNodes(I, band, m), T = P.widest * (1 + m.slack), {total} = P;
    const cut = cutJoints(band, P, T, m);
    const W = {root: new Int32Array(total), above: new Int32Array(total), below: new Int32Array(total), indegree: new Int32Array(total), order: new Int32Array(total),
      outStart: new Int32Array(total + 1), outTo: new Int32Array(total), fill: new Int32Array(total), members: new Int32Array(total), groupStart: new Int32Array(total + 1),
      x: new Float64Array(total)};
    const coords = [];
    for (let pass = 0; pass < 4; pass += 1) {
      const coord = new Float64Array(total);
      alignPass(I, band, P, cut.joint, T, pass < 2, pass % 2 === 0, W, coord);
      coords.push(coord);
    }
    band.rounds = cut.rounds; band.stopped = cut.stopped;
    const x = balance(P, coords);
    refine(I, band, P, x, m);
    return straighten(I, band, P, x, m);
  }

  /**
   * Placement nodes for one band: item i's nodes are spanAt[i] .. spanAt[i +
   * 1] - 1, one per layer from first[item]. Each layer lists its nodes in
   * position order, so a node has one neighbour on each side and keeps
   * sepLeft from the one on its left; head and tail are its distances from
   * the two ends of its layer packed tight. Also sorts each item's
   * neighbours by position, for medians, and marks the calls alignment
   * skips.
   */
  function placementNodes(I, band, m) {
    const {gx, upStart, upList, upper, downStart, downList, lower, first, last, left, right, isCard, marked} = I, {items, L} = band, n = items.length;
    const posOf = new Int32Array(n), localAt = new Int32Array(n);
    for (let i = 0; i < n; i += 1) { posOf[i] = gx[items[i]]; localAt[posOf[i]] = i; }
    const sortSlice = (start, list, end, v) => {
      const a = start[v], b = start[v + 1];
      if (b - a > 1) list.subarray(a, b).sort((p, q) => gx[end[p]] - gx[end[q]]);
    };
    for (const v of items) { sortSlice(upStart, upList, upper, v); sortSlice(downStart, downList, lower, v); }
    // Type 1 conflicts: a call that crosses a segment passing both its
    // layers is not aligned, so segments stay straight where they can.
    {
      const passing = new Int32Array(n + 1);
      for (let t = 1; t < L; t += 1) {
        for (const s of band.segFirstAt[t - 1]) if (last[s] >= t) fenAdd(passing, n, gx[s], 1);
        for (const s of band.segLastAt[t - 1]) if (first[s] < t - 1) fenAdd(passing, n, gx[s], -1);
        for (const v of band.enterDown[t]) for (let i = upStart[v]; i < upStart[v + 1]; i += 1) {
          const k = upList[i], u = gx[upper[k]], g = gx[v];
          if (fenRange(passing, Math.min(u, g) + 1, Math.max(u, g) - 1) > 0) marked[k] = 1;
        }
      }
    }
    const spanAt = new Int32Array(n + 1);
    for (let i = 0; i < n; i += 1) spanAt[i + 1] = spanAt[i] + last[items[i]] - first[items[i]] + 1;
    const total = spanAt[n];
    const owner = new Int32Array(total), layerOf = new Int32Array(total);
    for (let i = 0; i < n; i += 1) for (let k = spanAt[i], l = first[items[i]]; k < spanAt[i + 1]; k += 1, l += 1) { owner[k] = i; layerOf[k] = l; }
    const layerStart = new Int32Array(L + 1), layerList = new Int32Array(total);
    for (let i = 0; i < n; i += 1) { layerStart[first[items[i]] + 1] += 1; if (last[items[i]] + 2 <= L) layerStart[last[items[i]] + 2] -= 1; }
    for (let l = 1; l <= L; l += 1) layerStart[l] += layerStart[l - 1];
    for (let l = 0; l < L; l += 1) layerStart[l + 1] += layerStart[l];
    {
      const fill = layerStart.slice(0, L);
      for (let g = 0; g < n; g += 1) { const i = localAt[g]; for (let k = spanAt[i]; k < spanAt[i + 1]; k += 1) layerList[fill[layerOf[k]]++] = k; }
    }
    const leftOf = new Int32Array(total).fill(-1), rightOf = new Int32Array(total).fill(-1), sepLeft = new Float64Array(total);
    const lw = new Float64Array(total), rw = new Float64Array(total), head = new Float64Array(total), tail = new Float64Array(total);
    let widest = 0;
    for (let l = 0; l < L; l += 1) {
      const a = layerStart[l], b = layerStart[l + 1];
      let xs = 0;
      for (let k = a; k < b; k += 1) {
        const v = layerList[k], it = items[owner[v]];
        lw[v] = left[it]; rw[v] = right[it];
        if (k > a) {
          const u = layerList[k - 1], ut = items[owner[u]];
          leftOf[v] = u; rightOf[u] = v;
          sepLeft[v] = rw[u] + lw[v] + (isCard[ut] && isCard[it] ? m.gapX : isCard[ut] || isCard[it] ? m.segGap : m.trackGap);
          xs += sepLeft[v];
        } else xs = lw[v];
        head[v] = xs;
      }
      const width = b > a ? xs + rw[layerList[b - 1]] : 0;
      widest = Math.max(widest, width);
      for (let k = a; k < b; k += 1) tail[layerList[k]] = width - head[layerList[k]];
    }
    return {posOf, localAt, spanAt, total, owner, layerOf, layerStart, layerList, leftOf, rightOf, sepLeft, lw, rw, head, tail, widest};
  }

  /** How far left the rigid piece a .. e - 1 can sit, given the nodes on its
   * left; via[a] is the node whose left neighbour holds it there, or -1. */
  function leftmost(a, e, leftOf, sepLeft, lw, x, via) {
    let want = lw[a], from = -1;
    for (let k = a; k < e; k += 1) {
      const u = leftOf[k];
      if (u >= 0 && x[u] + sepLeft[k] > want) { want = x[u] + sepLeft[k]; from = k; }
    }
    via[a] = from;
    return want;
  }

  /**
   * Where each call may bend: joint[k] starts a new piece of its call at
   * node k. With nothing aligned and every piece rigid, every piece is
   * placed in position order as far left as its neighbours allow. Then,
   * while a layer ends past the bound, the chains of separations that put
   * those layer ends there are walked back, farthest first: a piece a chain
   * enters in one layer and leaves in another is what makes the chain
   * longer than any layer, so each such piece gets a joint between the two
   * layers, nearest the middle, and the pieces whose place that moves are
   * placed again, in position order. This is the jog insertion of symbolic
   * VLSI layout compaction.
   *
   * It stops when the rigid drawing fits, when no chain has a piece to
   * split, or after placing pieces of `jogWork` times the band's nodes in
   * all; a band stopped that way keeps the rest of its width rather than
   * taking time that grows with its depth. Returns {joint, rounds, stopped}.
   */
  function cutJoints(band, P, T, m) {
    const {L} = band, {posOf, localAt, spanAt, total, owner, layerOf, layerStart, layerList, leftOf, rightOf, sepLeft, lw, rw} = P, n = posOf.length;
    const joint = new Uint8Array(total), pieceOf = new Int32Array(total), pieceEnd = new Int32Array(total), via = new Int32Array(total);
    const queued = new Uint8Array(total), pending = new Uint8Array(n), bridges = new Int32Array(total), walked = new Uint8Array(total), x = new Float64Array(total);
    for (let i = 0; i < n; i += 1) {
      const a = spanAt[i], b = spanAt[i + 1];
      joint[a] = 1; pieceEnd[a] = b;
      for (let k = a; k < b; k += 1) pieceOf[k] = a;
    }
    for (let g = 0; g < n; g += 1) {
      const a = spanAt[localAt[g]], e = pieceEnd[a], want = leftmost(a, e, leftOf, sepLeft, lw, x, via);
      for (let k = a; k < e; k += 1) x[k] = want;
    }
    const budget = m.jogWork * total, ends = [];
    let rounds = 0, work = 0, fits = false;
    while (work <= budget) {
      ends.length = 0;
      for (let l = 0; l < L; l += 1) {
        if (layerStart[l + 1] === layerStart[l]) continue;
        const k = layerList[layerStart[l + 1] - 1];
        if (x[k] + rw[k] > T) ends.push(k);
      }
      if (!ends.length) { fits = true; break; }
      ends.sort((p, q) => x[q] + rw[q] - x[p] - rw[p]);
      let found = 0;
      for (const end of ends) for (let c = end; ;) {
        const piece = pieceOf[c], k = via[piece];
        if (k < 0 || walked[piece]) break;
        walked[piece] = 1;
        const lc = layerOf[c], lk = layerOf[k];
        if (lc !== lk) bridges[found++] = piece + Math.round((Math.min(lc, lk) + 1 + Math.max(lc, lk)) / 2) - layerOf[piece];
        c = leftOf[k];
      }
      for (const end of ends) for (let c = end; ;) {
        const piece = pieceOf[c], k = via[piece];
        if (!walked[piece]) break;
        walked[piece] = 0;
        if (k < 0) break;
        c = leftOf[k];
      }
      if (!found) break;
      rounds += 1;
      let from = n;
      for (let f = 0; f < found; f += 1) {
        const j = bridges[f], a = pieceOf[j], e = pieceEnd[a], g = posOf[owner[a]];
        joint[j] = 1; pieceEnd[a] = j; pieceEnd[j] = e;
        for (let k = j; k < e; k += 1) pieceOf[k] = j;
        queued[a] = 1; queued[j] = 1; pending[g] = 1;
        if (g < from) from = g;
      }
      // A piece moves only when a neighbour on its left did, and that
      // neighbour is earlier in position order.
      for (let g = from; g < n; g += 1) {
        if (!pending[g]) continue;
        pending[g] = 0;
        const i = localAt[g];
        for (let a = spanAt[i], b = spanAt[i + 1]; a < b; a = pieceEnd[a]) {
          if (!queued[a]) continue;
          queued[a] = 0;
          const e = pieceEnd[a], want = leftmost(a, e, leftOf, sepLeft, lw, x, via);
          work += e - a;
          if (want === x[a]) continue;
          for (let k = a; k < e; k += 1) {
            x[k] = want;
            const r = rightOf[k];
            if (r >= 0 && !queued[pieceOf[r]]) { queued[pieceOf[r]] = 1; pending[posOf[owner[r]]] = 1; }
          }
        }
      }
    }
    return {joint, rounds, stopped: !fits && work > budget};
  }

  /**
   * One of Brandes and Köpf's four alignments, `upward` to the median
   * neighbour above (else below) and `leftward` from the left (else the
   * right), never across a joint; compacted over its blocks in an order
   * where a block's near neighbours come first. A block sits as far toward
   * the near edge as they allow and, where that is past a member's limit
   * (the bound less the room the rest of its layer needs), it is cut there
   * into groups that fit, though never between two nodes of one piece. Each
   * group is then pulled toward its far neighbours where there is room.
   * Writes the centres into coord; W holds scratch arrays.
   */
  function alignPass(I, band, P, joint, T, upward, leftward, W, coord) {
    const {upStart, upList, upper, downStart, downList, lower, isCard, localOf, marked} = I, {items, L} = band;
    const {posOf, spanAt, total, owner, layerStart, layerList, leftOf, rightOf, sepLeft, lw, rw, head, tail} = P;
    const {root, above, below, indegree, order, outStart, outTo, fill, members, groupStart, x} = W, n = posOf.length;
    for (let v = 0; v < total; v += 1) { root[v] = v; above[v] = -1; below[v] = -1; }
    const start = upward ? upStart : downStart, list = upward ? upList : downList, end = upward ? upper : lower, step = leftward ? 1 : -1;
    for (let s = 0; s < L; s += 1) {
      const l = upward ? s : L - 1 - s, a0 = layerStart[l], a1 = layerStart[l + 1];
      let r = leftward ? -1 : n;
      for (let j = leftward ? a0 : a1 - 1; j >= a0 && j < a1; j += step) {
        const v = layerList[j], i = owner[v], it = items[i];
        let u = -1;
        if (!isCard[it] && (upward ? v > spanAt[i] : v < spanAt[i + 1] - 1)) {
          // The node above (or below) on its own call, unless a joint is
          // between them.
          const w = upward ? v - 1 : v + 1, g = posOf[i];
          if (!joint[upward ? v : w] && (leftward ? r < g : r > g)) u = w;
        } else {
          const a = start[it], d = start[it + 1] - a;
          if (!d) continue;
          const mLo = a + ((d - 1) >> 1), mHi = a + (d >> 1);
          for (let t = 0; t < 2; t += 1) {
            const k = list[leftward === (t === 0) ? mLo : mHi], far = end[k], f = localOf[far];
            // A card's neighbour is the far card, or the near end of a
            // segment.
            const w = upward && !isCard[far] ? spanAt[f + 1] - 1 : spanAt[f], g = posOf[f];
            if (!marked[k] && (leftward ? r < g : r > g)) { u = w; break; }
            if (mLo === mHi) break;
          }
        }
        if (u < 0) continue;
        root[v] = root[u]; r = posOf[owner[u]];
        if (upward) { above[v] = u; below[u] = v; } else { below[v] = u; above[u] = v; }
      }
    }
    // Blocks in an order where every block's near neighbours come first.
    const nearOf = leftward ? leftOf : rightOf, farOf = leftward ? rightOf : leftOf;
    outStart.fill(0); indegree.fill(0);
    for (let v = 0; v < total; v += 1) if (farOf[v] >= 0) { outStart[root[v] + 1] += 1; indegree[root[farOf[v]]] += 1; }
    for (let v = 0; v < total; v += 1) outStart[v + 1] += outStart[v];
    fill.set(outStart.subarray(0, total));
    for (let v = 0; v < total; v += 1) if (farOf[v] >= 0) outTo[fill[root[v]]++] = root[farOf[v]];
    let headAt = 0, blocks = 0;
    for (let v = 0; v < total; v += 1) if (root[v] === v && !indegree[v]) order[blocks++] = v;
    while (headAt < blocks) {
      const a = order[headAt++];
      for (let k = outStart[a]; k < outStart[a + 1]; k += 1) if (--indegree[outTo[k]] === 0) order[blocks++] = outTo[k];
    }
    // Compaction, each block top member down; x is measured from the near
    // edge, on the mirror image going right.
    const nearW = leftward ? lw : rw, limitW = leftward ? tail : head;
    let groups = 0, filled = 0;
    for (let b = 0; b < blocks; b += 1) {
      let top = order[b];
      while (above[top] >= 0) top = above[top];
      let first = filled, want = -Infinity, room = Infinity;
      for (let v = top; v >= 0; v = below[v]) {
        const near = nearOf[v], lim = T - limitW[v];
        const need = near >= 0 ? Math.max(nearW[v], x[near] + (leftward ? sepLeft[v] : sepLeft[near])) : nearW[v];
        if (filled > first && owner[above[v]] !== owner[v] && Math.max(want, need) > Math.min(room, lim)) {
          groupStart[groups++] = first;
          for (let k = first; k < filled; k += 1) x[members[k]] = want;
          first = filled; want = -Infinity; room = Infinity;
        }
        members[filled++] = v;
        if (need > want) want = need;
        if (lim < room) room = lim;
      }
      groupStart[groups++] = first;
      for (let k = first; k < filled; k += 1) x[members[k]] = want;
    }
    groupStart[groups] = filled;
    // Last placed first, so a group's far neighbours are already pulled.
    for (let gi = groups - 1; gi >= 0; gi -= 1) {
      let room = Infinity, any = false;
      for (let k = groupStart[gi]; k < groupStart[gi + 1]; k += 1) {
        const v = members[k], w = farOf[v];
        room = Math.min(room, T - limitW[v]);
        if (w >= 0) { any = true; room = Math.min(room, x[w] - (leftward ? sepLeft[w] : sepLeft[v])); }
      }
      if (any && room > x[members[groupStart[gi]]]) for (let k = groupStart[gi]; k < groupStart[gi + 1]; k += 1) x[members[k]] = room;
    }
    for (let v = 0; v < total; v += 1) coord[v] = leftward ? x[v] : T - x[v];
  }

  /** Brandes and Köpf's balance: the four alignments lined up on the
   * narrowest (left ones by their left edge, right ones by their right
   * edge), and each node at the mean of its two middle values, which keeps
   * every separation. */
  function balance(P, coords) {
    const {total, lw, rw} = P, low = new Float64Array(4), high = new Float64Array(4);
    let narrowest = 0;
    for (let p = 0; p < 4; p += 1) {
      const c = coords[p];
      let a = Infinity, b = -Infinity;
      for (let v = 0; v < total; v += 1) { if (c[v] - lw[v] < a) a = c[v] - lw[v]; if (c[v] + rw[v] > b) b = c[v] + rw[v]; }
      low[p] = a; high[p] = b;
      if (b - a < high[narrowest] - low[narrowest]) narrowest = p;
    }
    const [c0, c1, c2, c3] = coords, x = new Float64Array(total);
    const s0 = low[narrowest] - low[0], s1 = high[narrowest] - high[1], s2 = low[narrowest] - low[2], s3 = high[narrowest] - high[3];
    for (let v = 0; v < total; v += 1) {
      const a = c0[v] + s0, b = c1[v] + s1, c = c2[v] + s2, d = c3[v] + s3;
      // The middle two of four: the larger pair minimum and the smaller
      // pair maximum.
      x[v] = (Math.max(Math.min(a, b), Math.min(c, d)) + Math.min(Math.max(a, b), Math.max(c, d))) / 2;
    }
    return x;
  }

  /**
   * Calls shortened sideways: `refine` rounds of coordinate descent, each
   * layer down and then up, on the weighted horizontal length of the calls,
   * the objective of Gansner, Koutsofios, North and Vo's placement, with
   * their weights: 1 between cards, 2 from a card to a segment, 8 along a
   * segment, so segments stay straight. With the other layers held, a
   * layer's best positions keep its order and separations and the band's
   * extent; in q = x - (the separations to the layer's left end) that is
   * isotonic regression under absolute cost, solved exactly. Each step only
   * shortens the calls, and under absolute cost a node lands exactly over a
   * neighbour, so a call it straightens stays straight; BK's balance leaves
   * a card with callees on both sides between its alignments, and this
   * moves it over them where its layer has room. Moves x in place.
   */
  function refine(I, band, P, x, m) {
    const {upStart, upList, upper, downStart, downList, lower, isCard, localOf} = I, {items, L} = band;
    const {spanAt, total, owner, layerStart, layerList, sepLeft, lw, rw} = P, rounds = m.refine;
    if (!(rounds > 0) || !total) return;
    // Each node's neighbours in the layers above and below, and their weights.
    const start = new Int32Array(total + 1);
    for (let v = 0; v < total; v += 1) {
      const it = items[owner[v]];
      start[v + 1] = start[v] + (isCard[it] ? upStart[it + 1] - upStart[it] + downStart[it + 1] - downStart[it] : 2);
    }
    const near = new Int32Array(start[total]), weight = new Uint8Array(start[total]);
    for (let v = 0, o = 0; v < total; v += 1) {
      const i = owner[v], it = items[i];
      if (isCard[it]) {
        for (let k = upStart[it]; k < upStart[it + 1]; k += 1) {
          const far = upper[upList[k]], f = localOf[far];
          near[o] = isCard[far] ? spanAt[f] : spanAt[f + 1] - 1; weight[o++] = isCard[far] ? 1 : 2;
        }
        for (let k = downStart[it]; k < downStart[it + 1]; k += 1) {
          const far = lower[downList[k]];
          near[o] = spanAt[localOf[far]]; weight[o++] = isCard[far] ? 1 : 2;
        }
      } else {
        const caller = spanAt[localOf[upper[upList[upStart[it]]]]], callee = spanAt[localOf[lower[downList[downStart[it]]]]];
        near[o] = v > spanAt[i] ? v - 1 : caller; weight[o++] = v > spanAt[i] ? 8 : 2;
        near[o] = v < spanAt[i + 1] - 1 ? v + 1 : callee; weight[o++] = v < spanAt[i + 1] - 1 ? 8 : 2;
      }
    }
    let minL = Infinity, maxR = -Infinity, widest = 0, entries = 0;
    for (let v = 0; v < total; v += 1) { if (x[v] - lw[v] < minL) minL = x[v] - lw[v]; if (x[v] + rw[v] > maxR) maxR = x[v] + rw[v]; }
    for (let l = 0; l < L; l += 1) {
      const a = layerStart[l], b = layerStart[l + 1];
      let size = b - a;
      for (let j = a; j < b; j += 1) size += start[layerList[j] + 1] - start[layerList[j]];
      widest = Math.max(widest, b - a); entries = Math.max(entries, size);
    }
    const off = new Float64Array(widest), best = new Float64Array(widest), heapX = new Float64Array(entries), heapW = new Float64Array(entries);
    const stackX = new Float64Array(entries), stackW = new Float64Array(entries);
    let size = 0, depth = 0;
    // The breakpoints of the layer's cost so far, each with the slope it
    // adds: those that came in rising sit on a stack, the rest in a
    // max-heap, so the usual case, a node right of the one before, costs no
    // heap work.
    const add = (value, w) => {
      if (depth ? value >= stackX[depth - 1] : !size || value >= heapX[0]) { stackX[depth] = value; stackW[depth++] = w; }
      else push(value, w);
    };
    const push = (value, w) => {
      let i = size++;
      while (i > 0) {
        const p = (i - 1) >> 1;
        if (heapX[p] >= value) break;
        heapX[i] = heapX[p]; heapW[i] = heapW[p]; i = p;
      }
      heapX[i] = value; heapW[i] = w;
    };
    const popTop = () => {
      const value = heapX[--size], w = heapW[size];
      let i = 0;
      for (;;) {
        let c = 2 * i + 1;
        if (c >= size) break;
        if (c + 1 < size && heapX[c + 1] > heapX[c]) c += 1;
        if (heapX[c] <= value) break;
        heapX[i] = heapX[c]; heapW[i] = heapW[c]; i = c;
      }
      if (size) { heapX[i] = value; heapW[i] = w; }
    };
    // One layer, the others held: the slope trick for isotonic regression
    // under absolute cost. Each node adds |q - t| per neighbour (and a
    // little toward where it is, so a tie keeps its place); the prefix
    // minimum drops the slope past the largest breakpoints, and the best q
    // runs back from the right end.
    const place = l => {
      const a = layerStart[l], b = layerStart[l + 1];
      size = 0; depth = 0;
      for (let j = 0; j < b - a; j += 1) {
        const v = layerList[a + j];
        off[j] = j ? off[j - 1] + sepLeft[v] : 0;
        // Targets at one place (a straight segment's node and both its
        // neighbours) go in as one breakpoint.
        let drop = 1e-3, at = x[v], w = 1e-3;
        for (let k = start[v]; k < start[v + 1]; k += 1) {
          const t = x[near[k]];
          drop += weight[k];
          if (t === at) { w += weight[k]; continue; }
          add(at - off[j], 2 * w);
          at = t; w = weight[k];
        }
        add(at - off[j], 2 * w);
        // Drop `drop` of slope off the largest breakpoints.
        while (drop > 0) {
          if (depth && (!size || stackX[depth - 1] >= heapX[0])) {
            if (stackW[depth - 1] > drop) { stackW[depth - 1] -= drop; break; }
            drop -= stackW[--depth];
          } else {
            if (heapW[0] > drop) { heapW[0] -= drop; break; }
            drop -= heapW[0]; popTop();
          }
        }
        best[j] = depth && (!size || stackX[depth - 1] >= heapX[0]) ? stackX[depth - 1] : heapX[0];
      }
      const lo = minL + lw[layerList[a]], hi = maxR - rw[layerList[b - 1]] - off[b - a - 1];
      let q = Infinity;
      for (let j = b - a - 1; j >= 0; j -= 1) {
        q = Math.min(q, best[j]);
        x[layerList[a + j]] = Math.min(hi, Math.max(lo, q)) + off[j];
      }
    };
    for (let round = 0; round < rounds; round += 1) {
      for (let l = 0; l < L; l += 1) if (layerStart[l + 1] > layerStart[l]) place(l);
      for (let l = L - 1; l >= 0; l -= 1) if (layerStart[l + 1] > layerStart[l]) place(l);
    }
  }

  /**
   * Each call joined into as few straight runs as its neighbours leave room
   * for: top down, a run goes on while some line fits every layer it passes
   * (the fewest stabbing points of the call's per-layer intervals), and
   * takes the line nearest the run above it (the caller's centre for the
   * first, the callee's for the last when it fits). `straighten` rounds,
   * since a call that straightens can free room for its neighbours. Writes
   * band-local centres (left edge 0) into I.x and each segment's runs into
   * I.pieceAt, pieceCount, pieceLo and pieceX, and returns the band's width.
   */
  function straighten(I, band, P, x, m) {
    const {upStart, upList, upper, downStart, downList, lower, isCard, localOf} = I, {items} = band, n = items.length;
    const {spanAt, total, layerOf, leftOf, rightOf, sepLeft, lw, rw} = P, rounds = Math.max(1, m.straighten);
    let minL = Infinity, maxR = -Infinity, jogs = 0;
    for (let v = 0; v < total; v += 1) { if (x[v] - lw[v] < minL) minL = x[v] - lw[v]; if (x[v] + rw[v] > maxR) maxR = x[v] + rw[v]; }
    for (let round = 0; round < rounds; round += 1) {
      const final = round === rounds - 1;
      for (let i = 0; i < n; i += 1) {
        const it = items[i];
        if (isCard[it]) continue;
        const a = spanAt[i], b = spanAt[i + 1], s = it - I.count;
        const caller = x[spanAt[localOf[upper[upList[upStart[it]]]]]], callee = x[spanAt[localOf[lower[downList[downStart[it]]]]]];
        if (final) I.pieceAt[s] = I.pieceX.length;
        let from = -Infinity, to = Infinity, startAt = a, anchor = caller;
        for (let k = a; k <= b; k += 1) {
          let lo = 0, hi = 0;
          if (k < b) {
            lo = leftOf[k] >= 0 ? x[leftOf[k]] + sepLeft[k] : minL + lw[k];
            hi = rightOf[k] >= 0 ? x[rightOf[k]] - sepLeft[rightOf[k]] : maxR - rw[k];
            if (k === a || Math.max(from, lo) <= Math.min(to, hi)) { from = Math.max(from, lo); to = Math.min(to, hi); continue; }
          }
          const line = k === b && callee >= from && callee <= to ? callee : Math.min(to, Math.max(from, anchor));
          for (let q = startAt; q < k; q += 1) x[q] = line;
          if (final) { I.pieceLo.push(layerOf[startAt]); I.pieceX.push(line - minL); }
          anchor = line; startAt = k; from = lo; to = hi;
        }
        if (final) { I.pieceCount[s] = I.pieceX.length - I.pieceAt[s]; jogs += I.pieceCount[s] - 1; }
      }
    }
    for (let i = 0; i < n; i += 1) { const it = items[i]; I.x[it] = isCard[it] ? x[spanAt[i]] - minL : I.pieceX[I.pieceAt[it - I.count]]; }
    band.jogs = jogs;
    return maxR - minL;
  }
  return {placeBand};
})();
