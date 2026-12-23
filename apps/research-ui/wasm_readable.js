/* Readable view: one Wasm function's lifted listing (wasm-pseudocode-v1),
 * read one window of lines at a time beside the disassembly and the hex.
 * Captured text is inserted only as text. Each line names the module byte
 * ranges it covers, and choosing a line reveals its first byte in the linear
 * view below. */
const WASM_READABLE_PAGE = 400;
/* A few windows are kept, never a whole module's functions. */
const WASM_READABLE_CACHE = 6;
const WASM_READABLE_KINDS = ['header', 'statement', 'open', 'middle', 'close', 'case', 'fallback'];

/** Validates one readable document against the window it was asked for. */
function wasmReadableDocument(doc, artifactId, functionIndex, offset) {
  const valid = doc?.schema === 'wasm-pseudocode-v1' && String(doc.artifact_id) === String(artifactId) && doc.function_index === functionIndex &&
    Array.isArray(doc.lines) && typeof doc.text === 'string' && doc.window?.line_offset === offset && Number.isSafeInteger(doc.line_count);
  if (!valid) throw Error('The readable view returned an invalid document.');
  const texts = doc.text.split('\n');
  if (texts.at(-1) === '') texts.pop();
  if (texts.length !== doc.lines.length) throw Error('The readable view returned lines that do not match their text.');
  const lines = doc.lines.map((line, index) => {
    if (!Array.isArray(line) || line.length !== 4 || !Array.isArray(line[3])) throw Error('The readable view returned a malformed line.');
    const ranges = line[3].filter(range => Array.isArray(range) && Number.isSafeInteger(range[0]) && Number.isSafeInteger(range[1]) && range[0] < range[1] && range[1] <= doc.byte_size);
    return {number: offset + index, depth: line[0], kind: WASM_READABLE_KINDS[line[1]] ?? 'statement', owned: line[2], ranges, text: texts[index]};
  });
  return {doc, lines};
}

/** Reads one window of one function's readable lift. */
async function readWasmReadable(artifactId, functionIndex, offset, signal) {
  const query = `artifact_id=${encodeURIComponent(artifactId)}&function=${functionIndex}&line_offset=${offset}&line_limit=${WASM_READABLE_PAGE}`;
  const response = await fetch(`/api/wasm/pseudocode?${query}`, {cache: 'no-store', signal});
  if (!response.ok) {
    let message = `The readable view returned ${response.status}.`;
    try { message = (await response.json()).error || message; } catch {}
    throw Error(message);
  }
  return wasmReadableDocument(await response.json(), artifactId, functionIndex, offset);
}

/** What the header says about one document: size, fallbacks and limits. */
function wasmReadableSummary(doc) {
  const counted = (count, noun) => `${count.toLocaleString()} ${noun}${count === 1 ? '' : 's'}`;
  const parts = [counted(doc.line_count, 'line'), counted(doc.instruction_count, 'instruction')];
  if (doc.fallback_count) parts.push(`${doc.fallback_count.toLocaleString()} raw`);
  if (doc.spill_count) parts.push(`${doc.spill_count.toLocaleString()} ${doc.spill_count === 1 ? 'temporary' : 'temporaries'}`);
  if (doc.status !== 'complete') parts.push('partial');
  return parts.join(' · ');
}

function createWasmReadablePanel({host, editor, button, closeOn = [], revealOffset, choice = createWasmFunctionChoice(() => null)}) {
  host.hidden = true;
  host.classList.add('wasm-readable');
  const header = document.createElement('div'); header.className = 'wasm-readable-header';
  const previous = document.createElement('button'); previous.type = 'button'; previous.className = 'source-tool'; previous.textContent = '‹'; previous.setAttribute('aria-label', 'Previous function');
  const label = document.createElement('label'); label.className = 'wasm-readable-function';
  const labelText = document.createElement('span'); labelText.textContent = 'Function';
  const input = document.createElement('input'); input.type = 'number'; input.min = '0'; input.step = '1'; input.setAttribute('aria-label', 'Function index');
  label.append(labelText, input);
  const next = document.createElement('button'); next.type = 'button'; next.className = 'source-tool'; next.textContent = '›'; next.setAttribute('aria-label', 'Next function');
  const title = document.createElement('span'); title.className = 'wasm-readable-title';
  // The researcher's name for the function (protocol/wasm-function-names-v1.md)
  // sits beside the module's, never in its place; the listing keeps the
  // module's names.
  // wasm_function_names.js loads after this panel is built, so its helper is
  // looked up when used.
  const researcher = () => globalThis.RebWasmFunctionNames;
  const analyst = document.createElement('span'); analyst.className = 'researcher-name wasm-readable-analyst'; analyst.hidden = true;
  let watchingNames = false;
  const stats = document.createElement('span'); stats.className = 'wasm-readable-stats';
  // The researcher's comment on the function, whole and as text, below the
  // controls; comments on instructions follow the line that folds them.
  const comment = document.createElement('p'); comment.className = 'wasm-readable-note'; comment.hidden = true;
  comment.tabIndex = 0; comment.setAttribute('role', 'note'); comment.setAttribute('aria-label', 'Researcher comment');
  // Comments are written through wasm_comments.js, loaded after this panel
  // is built, and shown from the annotation store once it has been read.
  const remarkStore = () => globalThis.RebWasmComments;
  const write = document.createElement('button'); write.type = 'button'; write.className = 'source-tool wasm-readable-write'; write.textContent = 'Comment'; write.disabled = true;
  write.title = 'Comment on this function or the selected line (;)';
  let watchingComments = false;
  header.append(previous, label, next, title, analyst, stats, write, comment);
  const status = document.createElement('p'); status.className = 'wasm-readable-status'; status.setAttribute('role', 'status');
  const list = document.createElement('div'); list.className = 'wasm-readable-lines'; list.tabIndex = 0;
  list.setAttribute('role', 'listbox'); list.setAttribute('aria-label', 'Readable lines');
  const pager = document.createElement('div'); pager.className = 'wasm-readable-pager';
  const earlier = document.createElement('button'); earlier.type = 'button'; earlier.className = 'source-tool'; earlier.textContent = 'Earlier lines';
  const later = document.createElement('button'); later.type = 'button'; later.className = 'source-tool'; later.textContent = 'Later lines';
  const notice = document.createElement('span'); notice.className = 'wasm-readable-notice';
  notice.textContent = 'Static lift, not executed. Raw lines keep the instruction the lift did not fold.';
  pager.append(earlier, later, notice);
  host.replaceChildren(header, status, list, pager);

  let source = null, isOpen = false, screenVisible = true, functions = null, functionIndex = null, offset = 0, current = null, selected = -1, abort = null, generation = 0;
  /* The function nobody named, and why it is the one listed; another one drops it. */
  let chosen = null;
  const cache = new Map();
  const isWasmSource = candidate => candidate?.kind === 'wasm' && candidate?.source_type === 'artifact';
  const key = (index, start) => `${source?.artifact_id}:${source?.sha256}:${index}:${start}`;

  function setStatus(text, kind = 'info') { status.textContent = text; status.dataset && (status.dataset.kind = kind); status.hidden = !text; }
  function claim() { const owner = ++generation; abort?.abort(); abort = new AbortController(); return () => owner === generation; }

  function renderLines() {
    list.replaceChildren();
    comment.hidden = true; write.disabled = true;
    researcher()?.unmark?.(list);
    if (!current) return;
    const {doc, lines} = current;
    title.textContent = `${doc.name} (func ${doc.function_index})`;
    paintAnalyst();
    stats.textContent = [chosen?.index === doc.function_index ? chosen.why : '', wasmReadableSummary(doc)].filter(Boolean).join(' · ');
    for (const line of lines) {
      const row = document.createElement('div');
      row.className = `wasm-readable-line wasm-readable-kind-${line.kind}`;
      row.id = `wasm-readable-line-${line.number}`;
      row.setAttribute('role', 'option'); row.setAttribute('aria-selected', 'false');
      const at = document.createElement('span'); at.className = 'wasm-readable-offset';
      at.textContent = line.ranges.length ? line.ranges[0][0].toString(16).padStart(6, '0') : '';
      const body = document.createElement('span'); body.className = 'wasm-readable-text';
      body.textContent = line.text;
      row.append(at, body);
      if (line.kind === 'fallback') {
        const chip = document.createElement('span'); chip.className = 'wasm-readable-raw'; chip.textContent = 'raw';
        chip.title = 'The lift did not fold this instruction; it is the disassembly text.';
        row.append(chip);
      }
      row.title = line.ranges.map(range => `${range[0].toString(16)}-${range[1].toString(16)}`).join(', ');
      row.addEventListener('click', () => { select(line.number - doc.window.line_offset); reveal(); });
      list.append(row);
    }
    earlier.disabled = doc.window.line_offset === 0;
    later.disabled = doc.window.next_line_offset === null;
    pager.hidden = earlier.disabled && later.disabled;
    const omissions = (doc.omissions ?? []).filter(text => !text.includes('raw fallback'));
    setStatus(omissions[0] ?? '', omissions.length ? 'warning' : 'info');
    write.disabled = !remarkStore();
    remarkStore()?.watch(source.sha256);
    researcher()?.mark?.(list, source.sha256, doc.function_index, `func ${doc.function_index}`);
    researcher()?.setCommentSource?.(list, () => commentTarget());
    paintComments();
  }
  function commentsNow() {
    const value = current.doc.analyst_comments;
    return remarkStore()?.commentsFor(source.sha256, current.doc.function_index, value) ??
      {comment: value?.analyst_comment ?? '', instructions: new Map((value?.instructions ?? []).map(entry => [entry.offset, entry.analyst_comment]))};
  }
  const onLine = (line, offset) => line.ranges.some(([start, end]) => offset >= start && offset < end);
  /** The selected line's comment target: the instruction it already comments,
   * else its first; the function on a line with no bytes. */
  function commentTarget(position = selected) {
    if (!current || !source) return null;
    const line = current.lines[position];
    const offset = line?.ranges.length ? [...commentsNow().instructions.keys()].sort((a, b) => a - b).find(at => onLine(line, at)) ?? line.ranges[0][0] : null;
    return {sha256: source.sha256, function: current.doc.function_index, offset};
  }
  /** Puts comments beside the drawn lines, leaving the lines, the selection and focus. */
  function paintComments() {
    if (!watchingComments && remarkStore()) { watchingComments = true; remarkStore().subscribe(() => { if (isOpen && current) paintComments(); }); }
    if (!current) return;
    const value = commentsNow();
    comment.textContent = value.comment;
    comment.hidden = !value.comment;
    const entries = [...value.instructions].sort((a, b) => a[0] - b[0]);
    const rows = [...list.children];
    current.lines.forEach((line, index) => {
      const row = rows[index];
      row?.querySelector('.wasm-readable-comment')?.remove();
      const said = entries.filter(([offset]) => onLine(line, offset));
      if (!row || !said.length) return;
      const remark = document.createElement('span'); remark.className = 'wasm-readable-comment';
      for (const [offset, text] of said) {
        if (remark.children.length) remark.append(' ');
        const one = document.createElement('span'); one.title = text; one.textContent = `; ${text.replace(/\s+/g, ' ')}`;
        // Choosing a comment edits it; the keyboard uses `;` on its line.
        one.addEventListener('click', event => { if (!remarkStore()) return; event.stopPropagation(); select(index); remarkStore().open({sha256: source.sha256, function: current.doc.function_index, offset, restore: () => list}); });
        remark.append(one);
      }
      row.append(remark);
    });
  }
  function paintAnalyst() {
    if (!watchingNames && researcher()?.subscribe) { watchingNames = true; researcher().subscribe(() => { if (isOpen) paintAnalyst(); }); }
    const name = current && source ? researcher()?.nameOf(source.sha256, current.doc.function_index) ?? null : null;
    analyst.textContent = name ?? '';
    analyst.hidden = !name;
    analyst.title = name ? `${name} (researcher name)` : '';
  }
  function select(position) {
    if (!current?.lines.length) return;
    const rows = list.children;
    if (rows[selected]) rows[selected].setAttribute('aria-selected', 'false');
    selected = Math.max(0, Math.min(current.lines.length - 1, position));
    const row = rows[selected];
    row.setAttribute('aria-selected', 'true');
    list.setAttribute('aria-activedescendant', row.id);
    row.scrollIntoView?.({block: 'nearest'});
  }
  /* Revealing moves the linear view, which takes focus; the list keeps it so
   * the next arrow key still moves through lines. */
  function reveal() {
    const line = current?.lines[selected];
    if (!line?.ranges.length) return;
    revealOffset?.(line.ranges[0][0]);
    list.focus?.({preventScroll: true});
  }

  /** One window, from the cache when it was read recently. */
  async function read(index, start) {
    const cacheKey = key(index, start);
    const hit = cache.get(cacheKey);
    if (!hit) { list.replaceChildren(); setStatus('Lifting the function from immutable module bytes…'); }
    const remarks = remarkStore(), sha256 = source.sha256, at = remarks?.stamp();
    const result = hit ?? await readWasmReadable(source.artifact_id, index, start, abort.signal);
    if (!hit) remarks?.adopt(sha256, index, result.doc.analyst_comments ?? null, at);
    cache.delete(cacheKey); cache.set(cacheKey, result);
    while (cache.size > WASM_READABLE_CACHE) cache.delete(cache.keys().next().value);
    return result;
  }
  /** Shows the window at `start`, selecting line `wanted` (a line number)
   * or the window's first line. A window the service cut by bytes can end
   * before `wanted`; then it is read again from where a window of that size
   * would end on `wanted`, so moving up never skips a line. */
  async function load(index, start = 0, wanted = null) {
    if (!source || !isOpen || !Number.isSafeInteger(index) || index < 0) return;
    functionIndex = index; input.value = String(index);
    if (chosen?.index !== index) chosen = null;
    const owned = claim();
    try {
      let result = await read(index, start);
      for (let attempt = 0; wanted !== null && start + result.lines.length <= wanted && attempt < 4; attempt += 1) {
        if (!owned()) return;
        const shortfall = wanted - (start + result.lines.length - 1);
        start = attempt === 3 ? wanted : Math.min(wanted, start + shortfall);
        result = await read(index, start);
      }
      if (!owned()) return;
      offset = start; current = result; selected = -1; renderLines();
      choice.shown(source, index, 'Readable');
      const held = wanted === null && chosen?.byte != null ? result.lines.findIndex(line => onLine(line, chosen.byte)) : -1;
      if (result.lines.length) select(wanted === null ? Math.max(0, held) : Math.min(result.lines.length - 1, Math.max(0, wanted - start)));
    } catch (error) {
      if (!owned() || error.name === 'AbortError') return;
      current = null; list.replaceChildren(); write.disabled = true; researcher()?.unmark?.(list); title.textContent = `func ${index}`; stats.textContent = ''; comment.hidden = true; paintAnalyst();
      pager.hidden = true;
      setStatus(error instanceof TypeError ? 'The evidence service is unreachable. Check that the session is still running.' : error.message, 'error');
    }
  }
  /** The function to open on; the one listed before keeps its window. */
  function show() {
    const next = choice.open(source, functions), kept = next.index === functionIndex && next.byte === null ? offset : 0;
    chosen = next;
    load(next.index, kept);
  }
  async function start() {
    const owned = claim();
    setStatus('Listing functions from immutable module bytes…');
    try {
      functions = await readWasmFunctionIndex(source.artifact_id, abort.signal);
      if (!owned()) return;
      if (!functions.index.length) { setStatus(functions.omissions[0] || 'This module declares no function bodies.'); return; }
      show();
    } catch (error) {
      if (owned() && error.name !== 'AbortError') setStatus(graphReadMessage(error), 'error');
    }
  }
  function step(direction) {
    if (!functions?.index.length) return;
    const position = functions.index.indexOf(functionIndex);
    const target = functions.index[Math.max(0, Math.min(functions.index.length - 1, (position < 0 ? 0 : position) + direction))];
    if (target !== undefined && target !== functionIndex) load(target);
  }

  write.addEventListener('click', () => { const target = commentTarget(); if (target) remarkStore()?.open({...target, scope: 'function'}); });
  previous.addEventListener('click', () => step(-1));
  next.addEventListener('click', () => step(1));
  input.addEventListener('change', () => { const value = Number(input.value); if (Number.isSafeInteger(value)) load(value); });
  earlier.addEventListener('click', () => { if (current && offset > 0) load(functionIndex, Math.max(0, offset - WASM_READABLE_PAGE), offset - 1); });
  later.addEventListener('click', () => { const after = current?.doc.window.next_line_offset; if (after !== null && after !== undefined) load(functionIndex, after); });
  list.addEventListener('keydown', event => {
    if (!current?.lines.length) return;
    const page = Math.max(1, Math.floor(list.clientHeight / 20) - 1);
    const moves = {ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page};
    if (event.key in moves) {
      event.preventDefault();
      const target = selected + moves[event.key];
      // Moving past a window's edge reads the neighbouring window.
      if (target >= current.lines.length && current.doc.window.next_line_offset !== null) load(functionIndex, current.doc.window.next_line_offset);
      else if (target < 0 && offset > 0) load(functionIndex, Math.max(0, offset - WASM_READABLE_PAGE), Math.max(0, offset + target));
      else select(target);
    } else if (event.key === 'Home') { event.preventDefault(); select(0); }
    else if (event.key === 'End') { event.preventDefault(); select(current.lines.length - 1); }
    else if (event.key === 'Enter') { event.preventDefault(); reveal(); }
  });

  function open() {
    isOpen = true; host.hidden = false; editor.setAttribute('data-readable', 'true'); button.setAttribute('aria-pressed', 'true');
    if (functions?.index.length) show(); else start();
  }
  function close() {
    isOpen = false; host.hidden = true; editor.removeAttribute('data-readable'); button.setAttribute('aria-pressed', 'false');
    abort?.abort(); abort = null; generation += 1;
  }
  function release() { close(); cache.clear(); functions = null; functionIndex = null; offset = 0; current = null; list.replaceChildren(); }
  button.addEventListener('click', () => { if (isOpen) close(); else if (isWasmSource(source)) open(); });
  for (const other of closeOn) other?.addEventListener('click', () => { if (isOpen) close(); });
  return {
    /** Called when the selected source may have changed. */
    sync(nextSource) {
      const valid = isWasmSource(nextSource);
      button.hidden = !valid; button.disabled = !valid;
      const changed = !nextSource || nextSource.artifact_id !== source?.artifact_id || nextSource.sha256 !== source?.sha256;
      if (changed) release();
      source = nextSource ?? null;
    },
    setScreenVisible(visible) { if (screenVisible === visible) return; screenVisible = visible; if (!visible && isOpen) close(); },
    isOpen: () => isOpen,
    close
  };
}

// The offline check reads the document validator.
if (typeof module === 'object' && module?.exports) module.exports = {wasmReadableDocument, wasmReadableSummary, WASM_READABLE_KINDS};
