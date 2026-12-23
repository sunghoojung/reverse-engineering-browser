/* Basic-block graph view: one function or bytecode image at a time. The drawing
 * is a single canvas, so nothing here scales DOM with graph size. Graphs are
 * built and laid out in block_graph_layout.js as a Web Worker. Captured text
 * is painted as glyphs. This file holds the view's constants, the helpers the
 * flow graph shares and the layout runner; the view is in block_graph_view.js
 * and the panels that hold it in block_graph_panels.js, which load after it. */
const BLOCK_GRAPH_KIND = {fallthrough: 0, branch: 1, taken: 2, not_taken: 3, table: 4, table_default: 5, exception: 6, unresolved: 7, call: 8, assumed: 9, sequence: 10};
const BLOCK_GRAPH_LIMITS = 'Declared flow, not observed execution. A complete drawing is not a proof.';
/* Rows are drawn only where 11 px text stays readable; below it, labels are
 * painted at screen size and a cue says rows are hidden. */
const BLOCK_GRAPH_ROW_ZOOM = 0.6;
/* Below this zoom a card is a filled box, and every card of one kind is drawn
 * as one path, so a graph of any size stays one fill per kind. */
const BLOCK_GRAPH_OVERVIEW_ZOOM = 0.18;
/* Layouts are retained in a small byte budget, never a whole-module set. */
const BLOCK_GRAPH_CACHE_BYTES = 16 * 1024 * 1024;
/* The backing store is the view's one allocation that scales with window size. */
const BLOCK_GRAPH_CANVAS_BYTES = 32 * 1024 * 1024;
/* The smallest viewport outline on the minimap, in its 300 by 220 backing
 * pixels: about 8 CSS px at its full size, so a screen of a graph thousands
 * of screens tall is still marked where one can see it. */
const BLOCK_GRAPH_MINIMAP_MARK = 16;
/* The flow graph's zoom range. The block graph zooms out as far as Fit needs. */
const GRAPH_ZOOM = Object.freeze({min: 0.02, max: 2.5});
/* The share of the stage, on each axis, that a pan, zoom or resize of either
 * graph always leaves showing the drawing, or the whole drawing where it is
 * smaller: any edge of a graph pans as far as the middle of the stage, and a
 * graph is never lost off it into empty canvas. */
const GRAPH_PAN_KEEP = 0.5;
/* Kinds whose label says what the stroke cannot (a case list, why a target is
 * unknown), drawn always. A true or false arm says it by color and dash, so
 * its label is drawn for the selected block's edges only. */
const BLOCK_GRAPH_LABELED = new Set([BLOCK_GRAPH_KIND.table, BLOCK_GRAPH_KIND.table_default, BLOCK_GRAPH_KIND.exception, BLOCK_GRAPH_KIND.unresolved, BLOCK_GRAPH_KIND.call, BLOCK_GRAPH_KIND.assumed]);

/* Helpers this view shares with the flow graph (flow_graph.js, which loads
 * after this file). A view is {x, y, z}: the graph point at the canvas's top
 * left and the zoom. */

/** A rounded rectangle path on `ctx`; the caller fills or strokes it. */
function graphRoundedRect(ctx, x, y, w, h, r) {
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

/** Sizes `canvas` to `stage` at the device pixel ratio, lowered so the
 * backing store stays within BLOCK_GRAPH_CANVAS_BYTES. Returns the stage's
 * CSS size and the ratio used. */
function graphFitCanvas(canvas, stage) {
  const rect = stage.getBoundingClientRect();
  const cssW = Math.max(1, Math.floor(rect.width)), cssH = Math.max(1, Math.floor(rect.height));
  const dpr = Math.min(window.devicePixelRatio || 1, Math.sqrt(BLOCK_GRAPH_CANVAS_BYTES / (4 * cssW * cssH)), 3);
  const pw = Math.round(cssW * dpr), ph = Math.round(cssH * dpr);
  if (canvas.width !== pw || canvas.height !== ph) {
    canvas.width = pw;
    canvas.height = ph;
    canvas.style.width = `${cssW}px`;
    canvas.style.height = `${cssH}px`;
  }
  return {cssW, cssH, dpr};
}

/** `view` zoomed by `factor` about the screen point (cx, cy), which stays
 * over the same graph point, within [min, GRAPH_ZOOM.max]. */
function graphZoomAt(view, factor, cx, cy, min = GRAPH_ZOOM.min) {
  const z = Math.min(GRAPH_ZOOM.max, Math.max(min, view.z * factor));
  const gx = view.x + cx / view.z, gy = view.y + cy / view.z;
  return {x: gx - cx / z, y: gy - cy / z, z};
}

/** `view` moved the least that keeps a `width` by `height` drawing on a
 * `cssW` by `cssH` stage: on each axis, GRAPH_PAN_KEEP of the view's span of
 * it, or all of it where it is smaller. */
function graphBoundView(view, width, height, cssW, cssH) {
  const axis = (at, size, screen) => {
    const span = screen / view.z, keep = Math.min(size, span * GRAPH_PAN_KEEP);
    return Math.min(size - keep, Math.max(keep - span, at));
  };
  return {x: axis(view.x, width, cssW), y: axis(view.y, height, cssH), z: view.z};
}

/** Writes `Laying out with Triskel · N s` as seconds pass. They count on
 * animation frames, which stop while the page is hidden, so a hidden view
 * runs nothing. Returns the function that stops it. */
function graphTriskelElapsed(write) {
  const started = performance.now();
  let second = -1, frame = 0, running = true;
  const tick = () => {
    if (!running) return;
    const now = Math.floor((performance.now() - started) / 1000);
    if (now !== second) { second = now; write(`Laying out with Triskel · ${now} s`); }
    frame = requestAnimationFrame(tick);
  };
  tick();
  return () => { running = false; cancelAnimationFrame(frame); };
}

/* Reads Sources and the Flow workspace's CFG pane share. Each throws an Error
 * whose message can be shown; an aborted read throws an AbortError. */

/** The error a failed response carries: its JSON `error`, else `fallback`,
 * with the response's `status`. */
async function responseError(response, fallback) {
  let message = fallback;
  try { message = (await response.json()).error || fallback; } catch { /* the fallback stands */ }
  return Object.assign(Error(message), {status: response.status});
}

/** What a failed read or layout tells the researcher, and whether Retry can
 * help. Only a failure that can pass offers it: the service unreachable or
 * busy, or the layout worker stopped. A refused read, an invalid document or
 * a graph past the memory the layout could allocate fails the same way again. */
function blockGraphFailure(error) {
  if (error instanceof TypeError) return {message: 'The evidence service is unreachable. Check that the session is still running.', retry: true};
  const text = String(error?.message || 'The graph could not be drawn.');
  if (error?.name === 'RangeError' || /out of memory|allocation failed|invalid (typed )?array length|invalid string length/i.test(text))
    return {message: `Drawing this graph needs more memory than the layout could allocate (${text}).`, retry: false};
  if (Number.isInteger(error?.status)) return {message: text, retry: error.status >= 500 || error.status === 408 || error.status === 429};
  return {message: text, retry: error?.transient === true};
}

/** What a failed read tells the researcher. */
const graphReadMessage = error => blockGraphFailure(error).message;

/** `count` and its noun: `1 block`, `2 blocks`. */
const blockGraphCount = (count, one, many = `${one}s`) => `${count.toLocaleString()} ${count === 1 ? one : many}`;

/** A module's function index (wasm-function-index-v1): function indexes in
 * order, each body's size and name, and the index's status and omissions. */
async function readWasmFunctionIndex(artifactId, signal) {
  const response = await fetch(`/api/wasm/functions?artifact_id=${encodeURIComponent(artifactId)}`, {cache: 'no-store', signal});
  if (!response.ok) throw await responseError(response, `The function index read returned ${response.status}.`);
  const doc = await response.json();
  if (doc?.schema !== 'wasm-function-index-v1' || String(doc.artifact_id) !== String(artifactId) || !Array.isArray(doc.functions) || !Array.isArray(doc.names))
    throw Error('The function index returned an invalid document.');
  const named = doc.names.filter(entry => Array.isArray(entry) && Number.isSafeInteger(entry[0]) && typeof entry[1] === 'string');
  return {index: doc.functions.map(row => row[0]), size: new Map(doc.functions.map(row => [row[0], row[2] - row[1]])), names: new Map(named),
    holding: byte => doc.functions.find(row => byte >= row[1] && byte < row[2])?.[0], status: doc.status, omissions: doc.omissions ?? []};
}

/** What Graph and Readable open on, and why, in words the view shows. The
 * function that holds the byte selected in the module's rows comes first; the
 * one the other view showed stays while no other byte is selected, since those
 * views move the rows themselves; the largest is the last resort.
 * `selectedByte(source)` answers {byte, line, beside}, `beside` for a byte one
 * of the two views moved the rows to, or null. The rows get shorter beside a
 * view, so `showRow(line)` keeps the selected one on screen. */
function createWasmFunctionChoice(selectedByte, showRow = () => {}) {
  let shown = null;
  const key = source => `${source.artifact_id}:${source.sha256}`;
  return {
    shown(source, index, view) { shown = {key: key(source), index, view, byte: selectedByte(source)?.byte ?? null}; },
    open(source, functions) {
      const selected = selectedByte(source), byte = selected?.byte ?? null;
      if (shown?.key === key(source) && (!selected || selected.beside || byte === shown.byte) && functions.index.includes(shown.index)) {
        return {index: shown.index, byte: null, why: `shown last in ${shown.view}`};
      }
      const holding = byte === null ? undefined : functions.holding?.(byte);
      if (holding !== undefined) {
        showRow(selected.line);
        return {index: holding, byte, why: `holds byte 0x${byte.toString(16)}`};
      }
      const largest = functions.index.reduce((best, index) => (functions.size.get(index) > functions.size.get(best) ? index : best), functions.index[0]);
      return {index: largest, byte: null, why: byte === null ? 'largest function' : `largest function; none holds byte 0x${byte.toString(16)}`};
    }
  };
}

/** One function's basic blocks (wasm-block-graph-v1), decoded and laid out
 * by `runner` with `view`'s measurements; `view` says when layout starts.
 * The region layout is the answer: Triskel runs only when asked. */
async function loadWasmFunctionGraph({artifactId, functionIndex, view, runner, signal}) {
  const response = await fetch(`/api/wasm/graph?artifact_id=${encodeURIComponent(artifactId)}&function=${functionIndex}`, {cache: 'no-store', signal});
  if (!response.ok) throw await responseError(response, `The block graph read returned ${response.status}.`);
  const buffer = await response.arrayBuffer();
  signal?.throwIfAborted();
  view.setState('loading', 'Laying out the graph…');
  const result = await runner.run({type: 'wasm', buffer, metrics: view.measurements()}, [buffer]);
  signal?.throwIfAborted();
  result.graph.functionIndex = functionIndex;
  return result;
}

/** Why Triskel's drawing is not shown (a graphLayoutClient reason, or
 * one_block from the layout worker), as the header's tooltip words it. */
function blockGraphLayoutReason(reason) {
  switch (reason?.code) {
    case 'one_block': return 'the function is one block';
    case 'cancelled': return 'Triskel was stopped';
    case 'mismatch': return 'the Triskel answer did not match the function';
    case 'failed': return `Triskel ${reason.status}${reason.detail ? `: ${reason.detail}` : ''}`;
    case 'status': return `the layout route returned ${reason.status}`;
    case 'route_failed': return `the layout route was unavailable (${reason.detail})`;
    case 'not_served': return 'the layout route is not served here';
    case 'error': return reason.detail;
    default: return '';
  }
}

/** `2.4`: a size ratio as the header prints it. */
const blockGraphRatio = ratio => ratio.toFixed(ratio < 10 ? 1 : 0);

/** Edge indices grouped by `key(e)`, which skips an edge by returning -1. */
function blockGraphGroups(count, edges, key) {
  const start = new Int32Array(count + 1);
  for (let e = 0; e < edges; e += 1) { const k = key(e); if (k >= 0) start[k + 1] += 1; }
  for (let i = 0; i < count; i += 1) start[i + 1] += start[i];
  const fill = start.slice(0, count), list = new Int32Array(start[count]);
  for (let e = 0; e < edges; e += 1) { const k = key(e); if (k >= 0) list[fill[k]++] = e; }
  return {start, list};
}

/** Distance from (px, py) to the segment (ax, ay)-(bx, by). */
function blockGraphSegmentDistance(px, py, ax, ay, bx, by) {
  const dx = bx - ax, dy = by - ay, length = dx * dx + dy * dy;
  const t = length ? Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / length)) : 0;
  return Math.hypot(px - ax - t * dx, py - ay - t * dy);
}
/** The scroll offset that shows row `row` (each `rowH` tall) whole in a list
 * `height` px tall that is scrolled to `scroll`: unchanged when it already
 * shows, else the least move. An unmeasured list counts as one row tall. */
function blockGraphRowInView(row, scroll, height, rowH) {
  const top = row * rowH, view = Math.max(rowH, height);
  if (top < scroll) return top;
  return top + rowH > scroll + view ? top + rowH - view : scroll;
}
/** The part [t0, t1] of segment `i` of the flat point list `pts` (from point
 * i to point i + 1) that lies in the rectangle `clip`, or null (Liang-Barsky). */
function blockGraphClipSegment(pts, i, clip) {
  const x0 = pts[i * 2], y0 = pts[i * 2 + 1], dx = pts[i * 2 + 2] - x0, dy = pts[i * 2 + 3] - y0;
  let t0 = 0, t1 = 1;
  const side = (p, q) => {
    if (p === 0) return q >= 0;
    const t = q / p;
    if (p < 0) { if (t > t1) return false; if (t > t0) t0 = t; } else { if (t < t0) return false; if (t < t1) t1 = t; }
    return true;
  };
  return side(-dx, x0 - clip.l) && side(dx, clip.r - x0) && side(-dy, y0 - clip.t) && side(dy, clip.b - y0) ? [t0, t1] : null;
}

/** Triskel lays out when this shell's backend serves the layout route. */
const blockGraphEngine = () => /^https?:$/.test(globalThis.location?.protocol ?? '') ? 'triskel' : 'layered';

/**
 * Runs layout jobs one at a time in a worker that answers {id, ok, result}
 * or {id, ok: false, error, name}, and may first send {id, progress}. A new
 * job cancels the one running; the worker stays between jobs and is
 * terminated only to cancel one. `skip` stops Triskel for the running job,
 * which then answers without it. `script` is the worker; `local`, when
 * given, runs a job on this thread where no worker starts, as local(message,
 * {signal, progress}). The flow graph uses it with its own worker and
 * fallback. A worker that stops before it answers rejects with a
 * `transient` error: trying again can succeed.
 */
function createBlockGraphRunner({script = 'block_graph_layout.js', local = null} = {}) {
  let worker = null, serial = 0, job = null;
  function finish(id, ok, value) {
    if (job?.id !== id) return;
    const {resolve, reject} = job;
    job = null;
    if (ok) resolve(value); else reject(value);
  }
  function runLocal(id, message) {
    const controller = new AbortController();
    if (job?.id === id) job.controller = controller;
    const progress = stage => { if (job?.id === id) job.onProgress?.(stage); };
    local(message, {signal: controller.signal, progress}).then(result => finish(id, true, result), error => finish(id, false, error));
  }
  function start() {
    try { worker = new Worker(script); } catch { worker = null; return false; }
    worker.onmessage = event => {
      const {id, progress} = event.data;
      if (progress) { if (job?.id === id) job.onProgress?.(progress); return; }
      finish(id, event.data.ok, event.data.ok ? event.data.result : Object.assign(Error(event.data.error), {name: event.data.name || 'Error'}));
    };
    worker.onerror = event => {
      event.preventDefault?.();
      worker?.terminate();
      worker = null;
      // A worker that cannot run leaves its job to this thread when it can.
      if (job && local) runLocal(job.id, job.message);
      else if (job) finish(job.id, false, Object.assign(Error(event.message || 'The layout worker stopped before it answered.'), {transient: true}));
    };
    return true;
  }
  function cancel() {
    worker?.terminate();
    worker = null;
    const cancelled = job;
    job = null;
    cancelled?.controller?.abort();
    cancelled?.reject(new DOMException('Cancelled', 'AbortError'));
  }
  return {
    run(message, transfer = [], {onProgress = null} = {}) {
      if (job) cancel();
      const id = ++serial;
      return new Promise((resolve, reject) => {
        job = {id, message: local ? message : null, resolve, reject, onProgress, controller: null};
        if (worker || start()) worker.postMessage({...message, id}, transfer);
        else if (local) runLocal(id, message);
        else finish(id, false, Error('The layout worker could not start.'));
      });
    },
    skip() {
      if (job?.controller) job.controller.abort();
      else if (job && worker) worker.postMessage({cancel: job.id});
    },
    cancel
  };
}

// The offline check reads the edge kinds and how failures are worded.
if (typeof module === 'object' && module?.exports) module.exports = {BLOCK_GRAPH_KIND, responseError, blockGraphFailure, blockGraphClipSegment, blockGraphRowInView, graphBoundView};
