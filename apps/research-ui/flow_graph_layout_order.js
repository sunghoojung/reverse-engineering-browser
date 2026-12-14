/* Layers and order for the session flow graph's layout (flowGraphLayout in
 * flow_graph_layout.js, which describes the whole method): compressed
 * adjacency, back edges broken by a depth-first walk, cards scheduled into
 * layers, segment items for calls that pass layers, and the barycentre
 * sweeps and transposes that order each layer with the fewest crossings.
 * Also the heap and Fenwick tree the later stages share. */
'use strict';

const flowGraphLayoutOrder = (() => {
  /** Out and in adjacency as compressed rows over edge indexes. */
  function adjacency(count, from, to) {
    const outStart = new Uint32Array(count + 1), inStart = new Uint32Array(count + 1);
    for (let e = 0; e < from.length; e += 1) { outStart[from[e] + 1] += 1; inStart[to[e] + 1] += 1; }
    for (let v = 0; v < count; v += 1) { outStart[v + 1] += outStart[v]; inStart[v + 1] += inStart[v]; }
    const outEdges = new Uint32Array(from.length), inEdges = new Uint32Array(from.length);
    const outFill = outStart.slice(0, count), inFill = inStart.slice(0, count);
    for (let e = 0; e < from.length; e += 1) { outEdges[outFill[from[e]]++] = e; inEdges[inFill[to[e]]++] = e; }
    return {outStart, outEdges, inStart, inEdges};
  }

  /** Marks the edges a depth-first walk finds closing a cycle, iteratively,
   * so a deep chain cannot overflow the stack. Roots go first, by weight. */
  function backEdges(count, from, to, adj, weight) {
    const back = new Uint8Array(from.length), color = new Uint8Array(count), cursor = new Uint32Array(count);
    const order = [...Array(count).keys()].sort((a, b) => {
      const ra = adj.inStart[a + 1] === adj.inStart[a], rb = adj.inStart[b + 1] === adj.inStart[b];
      return ra !== rb ? (ra ? -1 : 1) : (weight?.[b] ?? 0) - (weight?.[a] ?? 0) || a - b;
    });
    const stack = new Uint32Array(count);
    for (const start of order) {
      if (color[start]) continue;
      let depth = 0; stack[depth++] = start; color[start] = 1; cursor[start] = adj.outStart[start];
      while (depth) {
        const v = stack[depth - 1];
        if (cursor[v] < adj.outStart[v + 1]) {
          const e = adj.outEdges[cursor[v]++], w = to[e];
          if (w === v || color[w] === 1) back[e] = 1;
          else if (!color[w]) { color[w] = 1; cursor[w] = adj.outStart[w]; stack[depth++] = w; }
        } else { color[v] = 2; depth -= 1; }
      }
    }
    return back;
  }

  /** A binary min-heap of ids ordered by `less`. */
  function minHeap(less) {
    const items = [];
    const swap = (i, j) => { const t = items[i]; items[i] = items[j]; items[j] = t; };
    return {
      get size() { return items.length; },
      push(v) {
        items.push(v);
        for (let i = items.length - 1; i > 0;) { const p = (i - 1) >> 1; if (!less(items[i], items[p])) break; swap(i, p); i = p; }
      },
      pop() {
        const top = items[0], last = items.pop();
        if (items.length) {
          items[0] = last;
          for (let i = 0; ;) {
            const l = 2 * i + 1, r = l + 1;
            let s = i;
            if (l < items.length && less(items[l], items[s])) s = l;
            if (r < items.length && less(items[r], items[s])) s = r;
            if (s === i) break;
            swap(i, s); i = s;
          }
        }
        return top;
      },
    };
  }

  /* Fenwick trees over positions 0..n-1, in Int32Arrays of n + 1. */
  const fenAdd = (tree, n, i, d) => { for (i += 1; i <= n; i += i & -i) tree[i] += d; };
  const fenSum = (tree, i) => { let s = 0; for (i += 1; i > 0; i -= i & -i) s += tree[i]; return s; };
  const fenRange = (tree, lo, hi) => (hi < lo ? 0 : fenSum(tree, hi) - (lo > 0 ? fenSum(tree, lo - 1) : 0));
  /** The position of the k-th (from 1) counted position. */
  function fenSelect(tree, n, k) {
    let pos = 0;
    for (let mask = 1 << (31 - Math.clz32(Math.max(1, n))); mask; mask >>= 1) {
      const next = pos + mask;
      if (next <= n && tree[next] < k) { pos = next; k -= tree[next]; }
    }
    return pos;
  }

  // Layers -------------------------------------------------------------------

  /** Cards per layer in each band: as many as make the band `bandAspect`
   * wide for its height once card sizes and gaps count, and at least `wrap`. */
  function layerCaps(graph, w, h, m) {
    const sums = new Map();
    for (let v = 0; v < graph.count; v += 1) {
      const key = graph.lane[v];
      let sum = sums.get(key);
      if (!sum) sums.set(key, sum = {n: 0, w: 0, h: 0});
      sum.n += 1; sum.w += w[v]; sum.h += h[v];
    }
    const caps = new Map();
    for (const [key, sum] of sums) {
      const row = sum.h / sum.n + m.gapY, column = sum.w / sum.n + m.gapX;
      caps.set(key, Math.max(m.wrap, Math.round(Math.sqrt(sum.n * row * m.bandAspect / column))));
    }
    return caps;
  }

  /** Each card's layer in its band, from the calls inside its realm. */
  function layerCards(graph, w, h, m) {
    const {count, from, to, lane} = graph;
    const intra = [];
    for (let e = 0; e < from.length; e += 1) if (lane[from[e]] === lane[to[e]]) intra.push(e);
    const F = Int32Array.from(intra, e => from[e]), T = Int32Array.from(intra, e => to[e]);
    const adj = adjacency(count, F, T), back = backEdges(count, F, T, adj, graph.weight);
    const waiting = new Uint32Array(count);
    for (let i = 0; i < F.length; i += 1) if (!back[i]) waiting[T[i]] += 1;
    // Depth-first preorder from the heaviest roots: the scheduling priority.
    const pre = new Int32Array(count).fill(-1), stack = [], roots = [];
    let next = 0;
    for (let v = 0; v < count; v += 1) if (!waiting[v]) roots.push(v);
    roots.sort((a, b) => (graph.weight?.[b] ?? 0) - (graph.weight?.[a] ?? 0) || a - b);
    for (const root of roots) {
      stack.push(root);
      while (stack.length) {
        const v = stack.pop();
        if (pre[v] >= 0) continue;
        pre[v] = next++;
        for (let k = adj.outStart[v + 1]; k > adj.outStart[v]; k -= 1) { const i = adj.outEdges[k - 1]; if (!back[i] && pre[T[i]] < 0) stack.push(T[i]); }
      }
    }
    const caps = layerCaps(graph, w, h, m), fill = new Map([...caps.keys()].map(key => [key, []]));
    const used = (key, l) => fill.get(key)[l] ?? 0;
    const add = (key, l, d) => { const list = fill.get(key); list[l] = (list[l] ?? 0) + d; };
    const layer = new Int32Array(count), topo = new Int32Array(count), ready = minHeap((a, b) => pre[a] < pre[b]);
    for (const root of roots) ready.push(root);
    let placed = 0;
    while (ready.size) {
      const v = ready.pop(), key = lane[v], cap = caps.get(key);
      topo[placed++] = v;
      let lo = 0;
      for (let k = adj.inStart[v]; k < adj.inStart[v + 1]; k += 1) { const i = adj.inEdges[k]; if (!back[i]) lo = Math.max(lo, layer[F[i]] + 1); }
      while (used(key, lo) >= cap) lo += 1;
      layer[v] = lo; add(key, lo, 1);
      for (let k = adj.outStart[v]; k < adj.outStart[v + 1]; k += 1) { const i = adj.outEdges[k]; if (!back[i] && --waiting[T[i]] === 0) ready.push(T[i]); }
    }
    // Moves that shorten calls: a card sinks as far toward its callees as a
    // layer has room when it has more of them than callers (each layer it
    // moves shortens its calls out more than it lengthens its calls in), and
    // rises toward its callers in the opposite case.
    for (let pass = 0; pass < 4; pass += 1) {
      let moved = 0;
      for (let i = count - 1; i >= 0; i -= 1) {
        const v = topo[i], key = lane[v];
        let callers = 0, callees = 0, hi = Infinity;
        for (let k = adj.inStart[v]; k < adj.inStart[v + 1]; k += 1) if (!back[adj.inEdges[k]]) callers += 1;
        for (let k = adj.outStart[v]; k < adj.outStart[v + 1]; k += 1) { const e = adj.outEdges[k]; if (!back[e]) { callees += 1; hi = Math.min(hi, layer[T[e]] - 1); } }
        if (callees <= callers || hi === Infinity || hi <= layer[v]) continue;
        for (let l = hi; l > layer[v]; l -= 1) if (used(key, l) < caps.get(key)) { add(key, layer[v], -1); layer[v] = l; add(key, l, 1); moved += 1; break; }
      }
      for (let i = 0; i < count; i += 1) {
        const v = topo[i], key = lane[v];
        let callers = 0, callees = 0, lo = 0;
        for (let k = adj.inStart[v]; k < adj.inStart[v + 1]; k += 1) { const e = adj.inEdges[k]; if (!back[e]) { callers += 1; lo = Math.max(lo, layer[F[e]] + 1); } }
        for (let k = adj.outStart[v]; k < adj.outStart[v + 1]; k += 1) if (!back[adj.outEdges[k]]) callees += 1;
        if (callers <= callees || lo >= layer[v]) continue;
        for (let l = lo; l < layer[v]; l += 1) if (used(key, l) < caps.get(key)) { add(key, layer[v], -1); layer[v] = l; add(key, l, 1); moved += 1; break; }
      }
      if (!moved) break;
    }
    // A layer the moves emptied closes up.
    for (const [key, list] of fill) {
      const remap = [];
      let k = 0;
      for (let l = 0; l < list.length; l += 1) { remap[l] = k; if (list[l] > 0) k += 1; }
      fill.set(key, remap);
    }
    for (let v = 0; v < count; v += 1) layer[v] = fill.get(lane[v])[layer[v]];
    return layer;
  }

  /** Bands top to bottom: realms that call into each other sit together,
   * callers above the realms they call or post into (an iframe below its
   * parent), the busiest connected group first, then shallower first. */
  function laneOrder(count, graph, from, to, layer) {
    const laneKeys = [...new Set(graph.lane)];
    const laneSum = new Map(), laneCount = new Map(), laneFirst = new Map(), laneWeight = new Map();
    for (let v = 0; v < count; v += 1) {
      const key = graph.lane[v];
      laneSum.set(key, (laneSum.get(key) ?? 0) + layer[v]); laneCount.set(key, (laneCount.get(key) ?? 0) + 1);
      laneWeight.set(key, (laneWeight.get(key) ?? 0) + (graph.weight?.[v] ?? 1));
      if (!laneFirst.has(key)) laneFirst.set(key, v);
    }
    const parent = new Map(laneKeys.map(key => [key, key]));
    const root = key => { while (parent.get(key) !== key) { parent.set(key, parent.get(parent.get(key))); key = parent.get(key); } return key; };
    const laneOut = new Map(laneKeys.map(key => [key, new Set()])), laneIn = new Map(laneKeys.map(key => [key, 0]));
    for (let e = 0; e < from.length; e += 1) {
      const a = graph.lane[from[e]], b = graph.lane[to[e]];
      if (a === b) continue;
      parent.set(root(a), root(b));
      if (!laneOut.get(a).has(b)) { laneOut.get(a).add(b); laneIn.set(b, laneIn.get(b) + 1); }
    }
    const groupWeight = new Map();
    for (const key of laneKeys) groupWeight.set(root(key), (groupWeight.get(root(key)) ?? 0) + laneWeight.get(key));
    const depth = key => laneSum.get(key) / laneCount.get(key);
    const rank = (a, b) => groupWeight.get(root(b)) - groupWeight.get(root(a)) || laneFirst.get(root(a)) - laneFirst.get(root(b)) || depth(a) - depth(b) || laneFirst.get(a) - laneFirst.get(b);
    const ready = laneKeys.filter(key => laneIn.get(key) === 0), ordered = [], placed = new Set();
    while (ordered.length < laneKeys.length) {
      if (!ready.length) {
        // A cycle between realms: take the best ranked remaining band.
        const rest = laneKeys.filter(key => !placed.has(key)).sort(rank);
        laneIn.set(rest[0], 0); ready.push(rest[0]);
      }
      ready.sort(rank);
      const next = ready.shift();
      if (placed.has(next)) continue;
      placed.add(next); ordered.push(next);
      for (const target of laneOut.get(next)) { laneIn.set(target, laneIn.get(target) - 1); if (laneIn.get(target) === 0) ready.push(target); }
    }
    return ordered;
  }

  // Items --------------------------------------------------------------------

  /* Edge kinds: a call one layer down, a call passing layers (a segment), a
   * call back up the band (its gutter), a self call, a call between bands. */
  const SHORT = 0, LONG = 1, BACK = 2, LOOP = 3, CROSS = 4;

  /**
   * The items to order and place: cards 0..count-1, then one segment per
   * call that passes a layer, spanning layers first..last. Item edges join
   * an item to the one under it: a short call's two cards, and a long call's
   * caller to its segment and its segment to its callee. Each band lists
   * its items by layer.
   */
  function buildItems(graph, w, h, layer, keys, m) {
    const {count, from, to} = graph, edges = from.length;
    const bandIndex = new Map(keys.map((key, band) => [key, band]));
    const bandOf = Int32Array.from({length: count}, (_, v) => bandIndex.get(graph.lane[v]));
    const kind = new Uint8Array(edges), segOf = new Int32Array(edges).fill(-1);
    let segments = 0, itemEdges = 0;
    for (let e = 0; e < edges; e += 1) {
      const a = from[e], b = to[e];
      if (bandOf[a] !== bandOf[b]) kind[e] = CROSS;
      else if (a === b) kind[e] = LOOP;
      else if (layer[b] <= layer[a]) kind[e] = BACK;
      else if (layer[b] - layer[a] === 1) { kind[e] = SHORT; itemEdges += 1; }
      else { kind[e] = LONG; segOf[e] = count + segments++; itemEdges += 2; }
    }
    const total = count + segments;
    const first = new Int32Array(total), last = new Int32Array(total), itemBand = new Int32Array(total), segEdge = new Int32Array(segments);
    const left = new Float64Array(total), right = new Float64Array(total), isCard = new Uint8Array(total);
    const loops = new Uint32Array(count);
    for (let e = 0; e < edges; e += 1) if (kind[e] === LOOP) loops[from[e]] += 1;
    for (let v = 0; v < count; v += 1) {
      first[v] = last[v] = layer[v]; itemBand[v] = bandOf[v]; isCard[v] = 1;
      left[v] = w[v] / 2; right[v] = w[v] / 2 + (loops[v] ? m.loop + (loops[v] - 1) * m.trackGap + 4 : 0);
    }
    const upper = new Int32Array(itemEdges), lower = new Int32Array(itemEdges);
    let k = 0;
    for (let e = 0; e < edges; e += 1) {
      if (kind[e] === SHORT) { upper[k] = from[e]; lower[k] = to[e]; k += 1; }
      else if (kind[e] === LONG) {
        const s = segOf[e];
        segEdge[s - count] = e; first[s] = layer[from[e]] + 1; last[s] = layer[to[e]] - 1; itemBand[s] = bandOf[from[e]];
        upper[k] = from[e]; lower[k] = s; k += 1;
        upper[k] = s; lower[k] = to[e]; k += 1;
      }
    }
    // Item edges by the item under them (up) and over them (down).
    const upStart = new Int32Array(total + 1), downStart = new Int32Array(total + 1);
    for (let i = 0; i < itemEdges; i += 1) { upStart[lower[i] + 1] += 1; downStart[upper[i] + 1] += 1; }
    for (let v = 0; v < total; v += 1) { upStart[v + 1] += upStart[v]; downStart[v + 1] += downStart[v]; }
    const upList = new Int32Array(itemEdges), downList = new Int32Array(itemEdges);
    {
      const upFill = upStart.slice(0, total), downFill = downStart.slice(0, total);
      for (let i = 0; i < itemEdges; i += 1) { upList[upFill[lower[i]]++] = i; downList[downFill[upper[i]]++] = i; }
    }
    const bands = keys.map((key, index) => ({index, key, items: [], cards: [], L: 0, cardsAt: [], segFirstAt: [], segLastAt: [], enterDown: [], enterUp: [],
      forward: [], backs: [], loops: [], crossOut: [], crossIn: []}));
    for (let v = 0; v < count; v += 1) { const band = bands[bandOf[v]]; band.cards.push(v); band.L = Math.max(band.L, layer[v] + 1); }
    for (const band of bands) {
      for (let l = 0; l < band.L; l += 1) { band.cardsAt.push([]); band.segFirstAt.push([]); band.segLastAt.push([]); band.enterDown.push([]); band.enterUp.push([]); }
      for (const v of band.cards) { band.items.push(v); band.cardsAt[layer[v]].push(v); band.enterDown[layer[v]].push(v); band.enterUp[layer[v]].push(v); }
    }
    for (let s = count; s < total; s += 1) {
      const band = bands[itemBand[s]];
      band.items.push(s); band.segFirstAt[first[s]].push(s); band.segLastAt[last[s]].push(s); band.enterDown[first[s]].push(s); band.enterUp[last[s]].push(s);
    }
    for (let e = 0; e < edges; e += 1) {
      const band = bands[bandOf[from[e]]];
      if (kind[e] === CROSS) { band.crossOut.push(e); bands[bandOf[to[e]]].crossIn.push(e); }
      else if (kind[e] === LOOP) band.loops.push(e);
      else if (kind[e] === BACK) band.backs.push(e);
      else band.forward.push(e);
    }
    const localOf = new Int32Array(total);
    for (const band of bands) band.items.forEach((item, i) => { localOf[item] = i; });
    return {count, total, segments, edges, from, to, w, h, layer, bandOf, kind, segOf, segEdge, first, last, itemBand, left, right, isCard, loops,
      upper, lower, upStart, upList, downStart, downList, localOf, bands, gx: new Int32Array(total), x: new Float64Array(total)};
  }

  // Order --------------------------------------------------------------------

  /* An order-statistic treap over one layer's items, in order. Nodes are
   * item ids; a node knows its parent, so an item's position is a walk up.
   * Priorities come from a fixed generator, so a layout repeats exactly. */
  function treap(total) {
    const L = new Int32Array(total).fill(-1), R = new Int32Array(total).fill(-1), P = new Int32Array(total).fill(-1);
    const size = new Int32Array(total).fill(1), priority = new Uint32Array(total);
    let seed = 0x9e3779b9;
    for (let i = 0; i < total; i += 1) { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; priority[i] = seed >>> 0; }
    const sz = n => (n < 0 ? 0 : size[n]);
    const pull = n => { size[n] = 1 + sz(L[n]) + sz(R[n]); };
    function merge(a, b) {
      if (a < 0) return b;
      if (b < 0) return a;
      if (priority[a] > priority[b]) { const c = merge(R[a], b); R[a] = c; P[c] = a; pull(a); return a; }
      const c = merge(a, L[b]); L[b] = c; P[c] = b; pull(b); return b;
    }
    let splitLeft = -1, splitRight = -1;
    function split(n, k) {
      if (n < 0) { splitLeft = splitRight = -1; return; }
      if (k <= sz(L[n])) {
        split(L[n], k); L[n] = splitRight; if (splitRight >= 0) P[splitRight] = n; pull(n); splitRight = n;
      } else {
        split(R[n], k - sz(L[n]) - 1); R[n] = splitLeft; if (splitLeft >= 0) P[splitLeft] = n; pull(n); splitLeft = n;
      }
    }
    return {
      size: sz,
      rank(n) {
        let r = sz(L[n]);
        for (let c = n, p = P[n]; p >= 0; c = p, p = P[p]) if (R[p] === c) r += sz(L[p]) + 1;
        return r;
      },
      kth(root, k) {
        for (let n = root; ;) {
          const ls = sz(L[n]);
          if (k < ls) n = L[n];
          else if (k === ls) return n;
          else { k -= ls + 1; n = R[n]; }
        }
      },
      insert(root, n, k) {
        L[n] = R[n] = P[n] = -1; size[n] = 1;
        split(root, k);
        const a = splitLeft, b = splitRight;
        if (a >= 0) P[a] = -1;
        if (b >= 0) P[b] = -1;
        const joined = merge(merge(a, n), b);
        P[joined] = -1;
        return joined;
      },
      remove(root, n) {
        const c = merge(L[n], R[n]), p = P[n];
        if (c >= 0) P[c] = p;
        if (p >= 0) {
          if (L[p] === n) L[p] = c; else R[p] = c;
          for (let q = p; q >= 0; q = P[q]) pull(q);
        } else root = c;
        L[n] = R[n] = P[n] = -1; size[n] = 1;
        return root;
      },
    };
  }

  /** Each band's first order: depth-first discovery from the heaviest roots. */
  function discoveryOrder(I, band, weight) {
    const {gx, upStart, downStart, downList, lower, localOf} = I, n = band.items.length;
    const seen = new Uint8Array(n), stack = [];
    let next = 0;
    const visit = start => {
      stack.push(start);
      while (stack.length) {
        const v = stack.pop();
        if (seen[localOf[v]]) continue;
        seen[localOf[v]] = 1; gx[v] = next++;
        for (let k = downStart[v + 1]; k > downStart[v]; k -= 1) { const child = lower[downList[k - 1]]; if (!seen[localOf[child]]) stack.push(child); }
      }
    };
    const roots = band.items.filter(v => upStart[v + 1] === upStart[v]);
    roots.sort((a, b) => (weight?.[b] ?? 0) - (weight?.[a] ?? 0) || a - b);
    roots.forEach(visit);
    band.items.forEach(visit);
  }

  /**
   * One barycentre sweep over a band, down (each layer by the one above) or
   * up, after Eiglsperger, Siebenhaller and Kaufmann. The layer passed holds
   * its items in an ordered tree. Moving to the next layer, the items that
   * end there leave; a segment that goes on keeps its place and its order. A
   * new item's measure is the mean position of its neighbours in the layer
   * passed, and it goes in among the segments that go on by that measure.
   * The sweep writes the new order as one global order of the band's items,
   * gx, which every layer's order is a sub-sequence of.
   */
  function sweep(I, band, tree, down, scratch) {
    const {gx} = I, {L} = band;
    if (!L) return;
    const enter = down ? band.enterDown : band.enterUp, leave = down ? band.enterUp : band.enterDown;
    const nStart = down ? I.upStart : I.downStart, nList = down ? I.upList : I.downList, other = down ? I.upper : I.lower;
    const {pos, measure, slot, next, prev} = scratch;
    let head = -1, tail = -1, root = -1;
    const append = v => { prev[v] = tail; next[v] = -1; if (tail >= 0) next[tail] = v; else head = v; tail = v; };
    const before = (v, x) => { const p = prev[x]; prev[v] = p; next[v] = x; prev[x] = v; if (p >= 0) next[p] = v; else head = v; };
    const after = (v, x) => { const n = next[x]; next[v] = n; prev[v] = x; next[x] = v; if (n >= 0) prev[n] = v; else tail = v; };
    const byOld = (a, b) => gx[a] - gx[b];
    const step = down ? 1 : -1, start = down ? 0 : L - 1;
    for (const v of enter[start].slice().sort(byOld)) { root = tree.insert(root, v, tree.size(root)); append(v); }
    for (let l = start + step; l >= 0 && l < L; l += step) {
      const leaving = leave[l - step], news = enter[l].slice().sort(byOld);
      // Positions in the layer passed, before its leaving items go.
      const left = new Float64Array(leaving.length);
      leaving.forEach((u, i) => { pos[u] = tree.rank(u); left[i] = pos[u]; });
      left.sort();
      for (const v of news) {
        let sum = 0, d = 0;
        for (let k = nStart[v]; k < nStart[v + 1]; k += 1) { sum += pos[other[nList[k]]]; d += 1; }
        measure[v] = d ? sum / d : NaN;
      }
      // An item with no neighbour there stays beside the ones that were its
      // neighbours in the old order.
      let held = NaN;
      for (const v of news) { if (Number.isNaN(measure[v])) measure[v] = held; else held = measure[v]; }
      held = NaN;
      for (let i = news.length - 1; i >= 0; i -= 1) { const v = news[i]; if (Number.isNaN(measure[v])) measure[v] = held; else held = measure[v]; }
      // Its slot: how many segments that go on are before its measure.
      for (const v of news) {
        const value = measure[v];
        if (Number.isNaN(value) || value < 0) { slot[v] = 0; continue; }
        let lo = 0, hi = left.length;
        while (lo < hi) { const mid = (lo + hi) >> 1; if (left[mid] < value) lo = mid + 1; else hi = mid; }
        slot[v] = Math.ceil(value) - lo;
      }
      for (const u of leaving) root = tree.remove(root, u);
      news.sort((a, b) => slot[a] - slot[b] || measure[a] - measure[b] || gx[a] - gx[b]);
      const going = tree.size(root);
      let inserted = 0;
      for (let i = 0; i < news.length;) {
        const s = slot[news[i]];
        let j = i;
        while (j < news.length && slot[news[j]] === s) j += 1;
        // Where the run goes in the global order: before the segment that
        // follows it, or after the last segment, or at the end.
        const anchor = s < going ? tree.kth(root, s + inserted) : going ? tree.kth(root, going - 1 + inserted) : -1;
        let previous = anchor;
        for (let k = i; k < j; k += 1) {
          const v = news[k];
          root = tree.insert(root, v, s + inserted);
          inserted += 1;
          if (s < going) before(v, anchor);
          else if (anchor >= 0) { after(v, previous); previous = v; }
          else append(v);
        }
        i = j;
      }
    }
    let k = 0;
    for (let v = head; v >= 0; v = next[v]) gx[v] = k++;
  }

  /** The band's crossings under gx: for each two consecutive layers, the
   * inversions among the calls between them (Barth, Jünger and Mutzel's
   * accumulation over a Fenwick tree) and, for each such call, the segments
   * passing both layers between its two ends. */
  function crossings(I, band, scratch) {
    const {gx, upStart, upList, upper, first, last} = I, n = band.items.length, {L} = band;
    const passing = scratch.fenA, seen = scratch.fenB;
    passing.fill(0, 0, n + 1); seen.fill(0, 0, n + 1);
    let total = 0;
    for (let t = 1; t < L; t += 1) {
      for (const s of band.segFirstAt[t - 1]) if (last[s] >= t) fenAdd(passing, n, gx[s], 1);
      for (const s of band.segLastAt[t - 1]) if (first[s] < t - 1) fenAdd(passing, n, gx[s], -1);
      let count = 0;
      for (const v of band.enterDown[t]) count += upStart[v + 1] - upStart[v];
      if (!count) continue;
      const keys = count <= scratch.keys.length ? scratch.keys.subarray(0, count) : (scratch.keys = new Float64Array(count * 2)).subarray(0, count);
      let k = 0;
      for (const v of band.enterDown[t]) {
        const g = gx[v];
        for (let i = upStart[v]; i < upStart[v + 1]; i += 1) {
          const u = gx[upper[upList[i]]];
          keys[k++] = u * n + g;
          total += u < g ? fenRange(passing, u + 1, g - 1) : fenRange(passing, g + 1, u - 1);
        }
      }
      keys.sort();
      let added = 0;
      for (let i = 0; i < count; i += 1) {
        const g = keys[i] % n;
        total += added - fenSum(seen, g);
        fenAdd(seen, n, g, 1); added += 1;
      }
      for (let i = 0; i < count; i += 1) fenAdd(seen, n, keys[i] % n, -1);
    }
    return total;
  }

  /** Crossings between two items' calls up and down when a is left of b
   * (out[0]), and when b is left of a (out[1]). */
  function pairCrossings(I, a, b, out) {
    const {gx, upStart, upList, upper, downStart, downList, lower} = I;
    let ab = 0, ba = 0;
    for (let i = upStart[a]; i < upStart[a + 1]; i += 1) {
      const x = gx[upper[upList[i]]];
      for (let j = upStart[b]; j < upStart[b + 1]; j += 1) { const y = gx[upper[upList[j]]]; if (x > y) ab += 1; else if (x < y) ba += 1; }
    }
    for (let i = downStart[a]; i < downStart[a + 1]; i += 1) {
      const x = gx[lower[downList[i]]];
      for (let j = downStart[b]; j < downStart[b + 1]; j += 1) { const y = gx[lower[downList[j]]]; if (x > y) ab += 1; else if (x < y) ba += 1; }
    }
    out[0] = ab; out[1] = ba;
  }

  /** Swaps side-by-side items that live in one layer while that removes
   * crossings with the layers above and below (the transpose step). Two
   * items are side by side when no other item of their layer, segments
   * included, is between them. Only those items move, and only with a
   * neighbour, so each layer's row of them and which of its neighbouring
   * pairs a passing segment separates are found once; a layer is looked at
   * again only when it or a layer beside it changed. */
  function transpose(I, band, scratch) {
    const {gx, first, last} = I, n = band.items.length, {L} = band, out = scratch.pair, passing = scratch.fenA;
    const rowStart = new Int32Array(L + 1), rows = [], blocked = [];
    passing.fill(0, 0, n + 1);
    for (let l = 0; l < L; l += 1) {
      if (l > 0) for (const s of band.segLastAt[l - 1]) if (first[s] < last[s]) fenAdd(passing, n, gx[s], -1);
      for (const s of band.segFirstAt[l]) if (first[s] < last[s]) fenAdd(passing, n, gx[s], 1);
      const row = band.cardsAt[l].slice();
      for (const s of band.segFirstAt[l]) if (first[s] === last[s]) row.push(s);
      row.sort((a, b) => gx[a] - gx[b]);
      rowStart[l] = rows.length;
      for (let i = 0; i < row.length; i += 1) {
        const a = gx[row[i]], b = i + 1 < row.length ? gx[row[i + 1]] : -1;
        rows.push(row[i]); blocked.push(b - a > 1 && fenRange(passing, a + 1, b - 1) > 0 ? 1 : 0);
      }
    }
    rowStart[L] = rows.length;
    let dirty = new Uint8Array(L).fill(1), next = new Uint8Array(L), swaps = 0;
    for (let round = 0; round < 8; round += 1) {
      let improved = false;
      next.fill(0);
      for (let l = 0; l < L; l += 1) {
        if (!dirty[l]) continue;
        for (let i = rowStart[l]; i + 1 < rowStart[l + 1]; i += 1) {
          if (blocked[i]) continue;
          const a = rows[i], b = rows[i + 1];
          pairCrossings(I, a, b, out);
          if (out[0] <= out[1]) continue;
          const t = gx[a]; gx[a] = gx[b]; gx[b] = t;
          rows[i] = b; rows[i + 1] = a;
          improved = true; swaps += 1;
          next[l] = 1;
          if (l > 0) next[l - 1] = 1;
          if (l + 1 < L) { next[l + 1] = 1; dirty[l + 1] = 1; }
        }
      }
      if (!improved) break;
      [dirty, next] = [next, dirty];
    }
    return swaps;
  }

  /** Sweeps down and up, each followed by a transpose pass, keeping the
   * order with the fewest crossings. */
  function orderBand(I, band, tree, scratch, weight, m) {
    const {gx} = I, {items} = band;
    discoveryOrder(I, band, weight);
    let best = crossings(I, band, scratch), sweeps = 0, swaps = 0, stale = 0;
    const kept = Int32Array.from(items, v => gx[v]);
    for (let i = 0; i < m.sweeps && best > 0; i += 1) {
      sweep(I, band, tree, i % 2 === 0, scratch);
      if (m.transpose) swaps += transpose(I, band, scratch);
      sweeps += 1;
      const found = crossings(I, band, scratch);
      if (found < best) { best = found; items.forEach((v, k) => { kept[k] = gx[v]; }); stale = 0; } else if (++stale >= 4) break;
    }
    items.forEach((v, k) => { gx[v] = kept[k]; });
    return {crossings: best, sweeps, swaps};
  }
  return {minHeap, fenAdd, fenRange, layerCards, laneOrder, SHORT, LONG, BACK, LOOP, CROSS, buildItems, treap, orderBand};
})();
