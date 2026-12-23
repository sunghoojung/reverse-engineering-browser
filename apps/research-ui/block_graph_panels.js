/* The panels that hold a basic-block graph view (block_graph_view.js): the
 * Sources Graph mode for one captured WASM artifact and the VM static
 * bytecode view's Declared and Observed drawings. Each makes its own layout
 * runner (block_graph.js). */

/* Sources view mode for one captured WASM artifact. */
function createSourceGraphPanel({host, editor, button, closeOn, revealOffset, choice = createWasmFunctionChoice(() => null), findQuery = null, onFind = null, onClosed = null, onOpened = null}) {
  const runner = createBlockGraphRunner();
  const view = createBlockGraphView(host, {
    runner, onFind,
    // A Triskel layout asked for is cached beside the region layout.
    onLayout: result => { if (functionIndex !== null) remember(`${key()}:${functionIndex}`, result); },
    // Showing a block's offset in the linear listing focuses that row; a
    // reveal started from the Graph (a click or Enter on a block) keeps focus
    // on the Graph, so F2 and the arrow keys still act on the function drawn.
    onReveal: (offset) => {
      const fromGraph = host.contains(document.activeElement);
      revealOffset?.(offset);
      if (fromGraph && host.isConnected && !host.hidden) view.focus();
    },
    onSelect: () => {},
    retry: () => loadFunction(functionIndex, true),
    titleOf: graph => names.get(graph.functionIndex) ?? `func ${graph.functionIndex}`,
    statsPrefix: graph => [names.has(graph.functionIndex) ? `func ${graph.functionIndex}` : '', chosen?.index === graph.functionIndex ? chosen.why : ''].filter(Boolean).join(' · ')
  });
  host.hidden = true;
  let source = null, isOpen = false, functions = null, names = new Map(), functionIndex = null, generation = 0, abort = null, indexStatus = 'idle', screenVisible = true;
  /* A function another view asked for, drawn once the index lists it. */
  let requested = null;
  /* The same function until it is drawn; its first bytes then show in the linear pane. */
  let opened = null;
  /* The function nobody named, and why it is the one drawn; another one drops it. */
  let chosen = null;
  const key = () => `${source?.artifact_id}:${source?.sha256}`;
  const cache = new Map(); let cacheBytes = 0;
  const layoutBytes = layout => (layout ? layout.x.byteLength * 4 + layout.points.byteLength + layout.pointStart.byteLength + layout.box.byteLength : 0);
  const entryBytes = result => {
    const {graph, starts, layout, triskel} = result;
    return graph.offsets.byteLength * 7 + graph.from.byteLength * 3 + graph.rows.length + starts.byteLength + layoutBytes(layout) + layoutBytes(triskel);
  };
  const remember = (cacheKey, result) => {
    const old = cache.get(cacheKey);
    if (old) { cacheBytes -= old.bytes; cache.delete(cacheKey); }
    const bytes = entryBytes(result);
    if (bytes > BLOCK_GRAPH_CACHE_BYTES) return;
    cache.set(cacheKey, {result, bytes}); cacheBytes += bytes;
    while (cacheBytes > BLOCK_GRAPH_CACHE_BYTES) { const first = cache.keys().next().value; cacheBytes -= cache.get(first).bytes; cache.delete(first); }
  };
  const release = () => { cache.clear(); cacheBytes = 0; functions = null; names = new Map(); functionIndex = null; opened = null; chosen = null; abort?.abort(); abort = null; runner.cancel(); generation += 1; };
  const isWasmSource = candidate => candidate?.kind === 'wasm' && candidate?.source_type === 'artifact';
  function displayName(index) { const name = names.get(index); return name ? `${name} (func ${index})` : `func ${index}`; }
  // Researcher names (wasm_function_names.js), keyed by module SHA-256 and
  // function index. The panel works unchanged without that module.
  const researcher = () => globalThis.RebWasmFunctionNames;
  const analystName = index => researcher()?.nameOf(source?.sha256, index) ?? null;
  let renameButton = null, repaintMenu = null;
  function showAnalystName() {
    const current = isOpen && source && functionIndex !== null;
    view.setAnalystName?.(current ? analystName(functionIndex) : null);
    if (current) researcher()?.mark(host, source.sha256, functionIndex, displayName(functionIndex)); else researcher()?.unmark(host);
    if (renameButton) renameButton.disabled = !current || !researcher();
    if (current) researcher()?.setCommentSource?.(host, commentTarget);
    showComments();
  }
  researcher()?.subscribe(() => { showAnalystName(); repaintMenu?.(); });
  // Researcher comments (wasm_comments.js): the function's and each
  // instruction's, under the heading, and a mark on commented rows.
  const remarks = () => globalThis.RebWasmComments;
  const notes = document.createElement('div'); notes.className = 'wasm-graph-comments'; notes.hidden = true;
  notes.setAttribute('role', 'group'); notes.setAttribute('aria-label', 'Researcher comments');
  view.tools.parentElement?.append(notes);
  let drawn = null, commentButton = null, watchingComments = false, shownNotes = '';
  function commentTarget() {
    return source && functionIndex !== null ? {sha256: source.sha256, function: functionIndex, offset: view.selectedOffset?.() ?? null} : null;
  }
  function showComments() {
    if (!watchingComments && remarks()) { watchingComments = true; remarks().subscribe(showComments); }
    const current = isOpen && source && drawn && drawn.functionIndex === functionIndex;
    if (commentButton) commentButton.disabled = !current || !remarks();
    const value = current ? remarks()?.commentsFor(source.sha256, functionIndex, drawn.comments) : null;
    const entries = value ? [...value.instructions].sort((a, b) => a[0] - b[0]) : [];
    view.setCommentOffsets?.(entries.length ? new Set(entries.map(([offset]) => offset)) : null);
    const signature = value ? JSON.stringify([source.sha256, functionIndex, value.comment, entries]) : '';
    if (signature === shownNotes) return;
    shownNotes = signature;
    // A refresh keeps the place and the focused entry.
    const focused = notes.contains(document.activeElement) ? document.activeElement.dataset.at : null, top = notes.scrollTop;
    notes.replaceChildren();
    const add = (at, label, text, onOpen) => {
      const item = document.createElement('div'); item.className = 'wasm-graph-comment';
      const where = document.createElement('button'); where.type = 'button'; where.className = 'wasm-graph-comment-at'; where.textContent = label; where.dataset.at = at;
      const said = document.createElement('span'); said.className = 'wasm-graph-comment-text'; said.textContent = text.replace(/\s+/g, ' '); said.title = text;
      const edit = document.createElement('button'); edit.type = 'button'; edit.className = 'wasm-graph-comment-edit'; edit.textContent = 'Edit'; edit.dataset.at = `edit ${at}`;
      edit.setAttribute('aria-label', `Edit the comment on ${label}`);
      const open = () => remarks().open({sha256: source.sha256, function: functionIndex, offset: at === 'func' ? null : Number(at),
        // The entry may have been drawn again while the editor was open.
        restore: () => [...notes.querySelectorAll('button')].find(node => node.dataset.at === `edit ${at}`) ?? commentButton});
      where.addEventListener('click', onOpen ?? open); edit.addEventListener('click', open);
      item.append(where, said, edit); notes.append(item);
    };
    if (value?.comment) add('func', 'function', value.comment);
    for (const [offset, text] of entries) add(String(offset), `0x${offset.toString(16)}`, text, () => view.selectOffset?.(offset));
    notes.hidden = !notes.children.length;
    notes.scrollTop = top;
    if (focused) [...notes.querySelectorAll('button')].find(node => node.dataset.at === focused)?.focus({preventScroll: true});
  }
  let toolsBuilt = false, linearChoice = false, linear = null;
  // The button says whether the linear pane is on screen, also when a short window left it out.
  const showLinear = shown => { editor.toggleAttribute('data-graph-linear-hidden', !shown); linear?.setAttribute('aria-pressed', String(shown)); };
  function renderTools() {
    if (toolsBuilt) return;
    toolsBuilt = true;
    const wrap = document.createElement('div'); wrap.className = 'block-graph-fn-wrap';
    const opener = document.createElement('button'); opener.type = 'button'; opener.className = 'source-tool block-graph-tool'; opener.setAttribute('aria-haspopup', 'listbox'); opener.setAttribute('aria-expanded', 'false'); opener.textContent = 'Functions';
    wrap.append(opener);
    const previous = document.createElement('button'); previous.type = 'button'; previous.className = 'source-tool block-graph-tool'; previous.textContent = '‹'; previous.setAttribute('aria-label', 'Previous function');
    const next = document.createElement('button'); next.type = 'button'; next.className = 'source-tool block-graph-tool'; next.textContent = '›'; next.setAttribute('aria-label', 'Next function');
    previous.addEventListener('click', () => stepFunction(-1)); next.addEventListener('click', () => stepFunction(1));
    wrap.prepend(previous); wrap.append(next);
    view.tools.prepend(wrap);
    opener.addEventListener('click', () => toggleMenu(opener, wrap));
    linear = document.createElement('button'); linear.type = 'button'; linear.className = 'source-tool block-graph-tool'; linear.textContent = 'Linear';
    linear.setAttribute('aria-pressed', String(!editor.hasAttribute('data-graph-linear-hidden')));
    linear.title = 'Show or hide the linear disassembly and hex';
    linear.addEventListener('click', () => { linearChoice = true; showLinear(editor.hasAttribute('data-graph-linear-hidden')); dispatchEvent(new Event('resize')); });
    view.tools.append(linear);
    if (researcher()) {
      renameButton = document.createElement('button'); renameButton.type = 'button'; renameButton.className = 'source-tool block-graph-tool block-graph-rename';
      renameButton.textContent = 'Rename'; renameButton.setAttribute('aria-label', 'Rename this function'); renameButton.title = 'Rename this function (F2)';
      renameButton.addEventListener('click', () => researcher()?.beginFrom(host));
      wrap.append(renameButton);
    }
    if (remarks()) {
      commentButton = document.createElement('button'); commentButton.type = 'button'; commentButton.className = 'source-tool block-graph-tool block-graph-comment';
      commentButton.textContent = 'Comment'; commentButton.title = 'Comment on the selected instruction or this function (;)';
      commentButton.addEventListener('click', () => { const target = commentTarget(); if (target) remarks().open(target); });
      wrap.append(commentButton);
    }
    showAnalystName();
  }
  function stepFunction(direction) {
    if (!functions) return;
    const list = functions.index, position = list.findIndex(index => index === functionIndex);
    const target = list[Math.max(0, Math.min(list.length - 1, (position < 0 ? 0 : position) + direction))];
    if (target !== undefined) loadFunction(target);
  }
  let menu = null, menuOpener = null;
  // Focus inside the closing popover returns to its trigger rather than
  // staying on a removed entry or falling to the body.
  function closeMenu(opener = menuOpener) {
    const inside = Boolean(menu?.contains(document.activeElement));
    menu?.remove(); menu = null; repaintMenu = null; opener?.setAttribute('aria-expanded', 'false');
    if (inside && opener?.isConnected) opener.focus({preventScroll: true});
    menuOpener = null;
  }
  function toggleMenu(opener, wrap) {
    if (menu) { closeMenu(opener); opener.focus(); return; }
    if (!functions) return;
    opener.setAttribute('aria-expanded', 'true'); menuOpener = opener;
    menu = document.createElement('div'); menu.className = 'block-graph-fn-menu'; menu.setAttribute('role', 'dialog'); menu.setAttribute('aria-label', 'Choose a function');
    const input = document.createElement('input'); input.type = 'search'; input.placeholder = 'Filter by index, name or size'; input.setAttribute('aria-label', 'Filter functions');
    const list = document.createElement('div'); list.className = 'block-graph-fn-list'; list.setAttribute('role', 'listbox'); list.setAttribute('aria-label', 'Functions'); list.tabIndex = 0;
    const count = document.createElement('p'); count.className = 'block-graph-fn-count';
    menu.append(input, list, count); wrap.append(menu);
    const rowH = 24; let filtered = functions.index.slice(), scroll = 0, cursor = Math.max(0, filtered.indexOf(functionIndex));
    const spacer = document.createElement('div'); spacer.className = 'block-graph-fn-spacer'; list.append(spacer);
    const paint = () => {
      spacer.style.height = `${filtered.length * rowH}px`;
      const start = Math.floor(scroll / rowH), end = Math.min(filtered.length, start + 14);
      for (const row of [...list.querySelectorAll('.block-graph-fn-row')]) row.remove();
      for (let i = start; i < end; i += 1) {
        const index = filtered[i], row = document.createElement('button');
        row.type = 'button'; row.className = 'block-graph-fn-row'; row.setAttribute('role', 'option'); row.setAttribute('aria-selected', String(i === cursor));
        row.style.top = `${i * rowH}px`;
        const name = document.createElement('span'); name.className = 'block-graph-fn-name'; name.textContent = displayName(index);
        const size = document.createElement('span'); size.className = 'block-graph-fn-size'; size.textContent = formatBytes(functions.size.get(index) ?? 0);
        row.append(name);
        const analyst = analystName(index);
        if (analyst) row.append(researcher().nameNode(analyst, 'block-graph-fn-analyst'));
        // An identification suggestion for this function, when one was read (wasm_identification.js).
        const badge = typeof wasmIdentificationBadge === 'function' ? wasmIdentificationBadge(source, index) : null;
        if (badge) { const tag = document.createElement('span'); tag.className = 'block-graph-fn-badge'; tag.textContent = badge.text; tag.title = badge.title; row.append(tag); }
        row.append(size); row.addEventListener('click', () => choose(index));
        // F2 on the highlighted row renames that function.
        researcher()?.mark(row, source?.sha256, index, displayName(index));
        list.append(row);
      }
      // Badges come from the identification report's first page of suggestions.
      const coverage = typeof wasmIdentificationBadgeCoverage === 'function' ? wasmIdentificationBadgeCoverage(source) : null;
      const badgeNote = coverage && coverage.rows < coverage.total ? ` · badges from the first ${coverage.rows.toLocaleString()} of ${countText(coverage.total, 'suggestion')}` : '';
      count.textContent = `${filtered.length.toLocaleString()} of ${functions.index.length.toLocaleString()}${functions.status === 'partial' ? ' · list partial' : ''}${badgeNote}`;
    };
    const applyFilter = () => {
      const query = input.value.trim().toLowerCase();
      const badgeText = index => (typeof wasmIdentificationBadge === 'function' ? wasmIdentificationBadge(source, index)?.search ?? '' : '');
      filtered = query ? functions.index.filter(index => `${index} ${names.get(index) ?? ''} ${analystName(index) ?? ''} ${functions.size.get(index) ?? 0} ${badgeText(index)}`.toLowerCase().includes(query)) : functions.index.slice();
      cursor = 0; scroll = 0; list.scrollTop = 0; paint();
    };
    const choose = index => { closeMenu(opener); opener.focus(); loadFunction(index); };
    input.addEventListener('input', applyFilter);
    list.addEventListener('scroll', () => { scroll = list.scrollTop; paint(); });
    repaintMenu = paint;
    const keys = event => {
      if (event.key === 'Escape') { event.stopPropagation(); closeMenu(opener); opener.focus(); return; }
      if (event.key === 'F2' && filtered[cursor] !== undefined && researcher()) {
        // The filter field keeps typing; F2 names the highlighted function.
        const row = [...list.querySelectorAll('.block-graph-fn-row')].find(item => item.getAttribute('aria-selected') === 'true');
        if (row && researcher().beginFrom(row)) { event.preventDefault(); event.stopPropagation(); }
        return;
      }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || event.key === 'PageDown' || event.key === 'PageUp') {
        event.preventDefault(); const step = event.key.startsWith('Page') ? 10 : 1; cursor = Math.max(0, Math.min(filtered.length - 1, cursor + (event.key.endsWith('Down') ? step : -step)));
        list.scrollTop = scroll = blockGraphRowInView(cursor, scroll, list.clientHeight, rowH); paint();
      } else if (event.key === 'Enter' && filtered[cursor] !== undefined) { event.preventDefault(); choose(filtered[cursor]); }
    };
    input.addEventListener('keydown', keys); list.addEventListener('keydown', keys);
    paint(); input.focus();
    const outside = event => { if (menu && !menu.contains(event.target) && event.target !== opener) { closeMenu(opener); document.removeEventListener('pointerdown', outside, true); } };
    document.addEventListener('pointerdown', outside, true);
  }
  const formatBytes = n => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / 1048576).toFixed(1)} MiB`;
  /** Starts a read that replaces the one in flight; says whether it is still current. */
  function claim() {
    const owner = ++generation;
    abort?.abort();
    abort = new AbortController();
    return () => owner === generation;
  }
  async function loadIndex() {
    if (!source) return;
    const current = claim();
    view.setState('loading', 'Listing functions from immutable module bytes…'); indexStatus = 'loading';
    try {
      // The Functions menu badges come from the identification report.
      if (typeof wasmIdentificationLoad === 'function') wasmIdentificationLoad(source);
      const index = await readWasmFunctionIndex(source.artifact_id, abort.signal);
      if (!current()) return;
      names = index.names;
      functions = index;
      indexStatus = 'ready'; renderTools();
      if (!functions.index.length) { view.setState('empty', index.omissions[0] || 'This module declares no function bodies.'); return; }
      const asked = requested !== null && functions.index.includes(requested) ? requested : null;
      requested = null;
      chosen = asked === null ? choice.open(source, functions) : null;
      loadFunction(asked ?? chosen.index);
    } catch (error) {
      if (current() && error.name !== 'AbortError') {
        indexStatus = 'error';
        const failure = blockGraphFailure(error);
        view.setState('error', failure.message, failure.retry);
      }
    }
  }
  async function loadFunction(index, retry = false) {
    if (!source || !isOpen) return;
    if (index === null) { loadIndex(); return; }
    if (retry && indexStatus !== 'ready') { loadIndex(); return; }
    if (opened !== index) opened = null;
    if (chosen?.index !== index) chosen = null;
    functionIndex = index; drawn = null; renderTools(); showAnalystName();
    // A cached function also replaces a read still in flight.
    const current = claim(), cacheKey = `${key()}:${index}`;
    const hit = cache.get(cacheKey);
    if (hit) { cache.delete(cacheKey); cache.set(cacheKey, hit); applyResult(hit.result); return; }
    view.setTitle(displayName(index));
    view.setState('loading', 'Decoding basic blocks…');
    try {
      const at = remarks()?.stamp();
      const result = await loadWasmFunctionGraph({artifactId: source.artifact_id, functionIndex: index, view, runner, signal: abort.signal});
      if (!current()) return;
      remarks()?.adopt(source.sha256, index, result.graph.comments ?? null, at);
      remember(cacheKey, result); applyResult(result);
    } catch (error) {
      if (current() && error.name !== 'AbortError') { const failure = blockGraphFailure(error); view.setState('error', failure.message, failure.retry); }
    }
  }
  function applyResult(result) {
    drawn = result.graph; remarks()?.watch(source.sha256);
    view.setResult(result); renderTools(); showAnalystName();
    choice.shown(source, functionIndex, 'Graph');
    if (chosen?.byte != null) view.showOffset?.(chosen.byte);
    if (opened !== functionIndex) return;
    opened = null;
    if (Number.isSafeInteger(result.graph.byteOffset)) onOpened?.(source, result.graph.byteOffset);
  }
  function open() {
    isOpen = true; host.hidden = false; editor.setAttribute('data-graph', 'true'); button.setAttribute('aria-pressed', 'true');
    if (!linearChoice) showLinear(innerHeight >= 600);
    view.activate();
    const query = findQuery?.();
    if (query) view.search(query);
    if (functions) { if (functionIndex !== null) loadFunction(functionIndex); else view.setState('empty', 'Select a function.'); } else loadIndex();
  }
  function close() { isOpen = false; showAnalystName(); host.hidden = true; editor.removeAttribute('data-graph'); button.setAttribute('aria-pressed', 'false'); closeMenu(); view.release(); release(); }
  // Find answered for the drawing; the view that returns answers for itself.
  const leave = () => { close(); onClosed?.(); };
  const toggle = () => { if (isOpen) leave(); else if (isWasmSource(source)) open(); };
  button.addEventListener('click', toggle);
  for (const other of [closeOn].flat()) other?.addEventListener('click', () => { if (isOpen) leave(); });
  return {
    /** Called when the selected source may have changed. */
    sync(next) {
      const valid = isWasmSource(next);
      button.hidden = !valid; button.disabled = !valid;
      const changed = !next || next.artifact_id !== source?.artifact_id || next.sha256 !== source?.sha256;
      source = next ?? null;
      if (isOpen && (!valid || changed)) close();
    },
    setScreenVisible(visible) { if (screenVisible === visible) return; screenVisible = visible; if (!visible && isOpen) close(); },
    /** Opens the graph on one function of the selected module. */
    openFunction(index) {
      if (!isWasmSource(source) || !Number.isSafeInteger(index)) return false;
      if (isOpen && functions) { opened = index; loadFunction(index); return true; }
      requested = opened = index;
      if (!isOpen) open();
      return true;
    },
    isOpen: () => isOpen,
    focus: () => view.focus(),
    /** Find in the drawn function's rows (see the view's search); its status line. */
    find: (query, direction = 0) => (isOpen ? view.search(query, direction) : '')
  };
}

/* Static bytecode view mode. Declared and Observed are separate drawings that
 * share a renderer and never a node set, so they cannot merge into one CFG. */
function createVmBlockGraph({host, button, getReport, getObservedPath, onReveal}) {
  const runner = createBlockGraphRunner();
  const view = createBlockGraphView(host, {runner, onReveal: offset => onReveal?.(offset), onSelect: offset => onReveal?.(offset), retry: () => render(), titleOf: graph => graph.title});
  host.hidden = true;
  let isOpen = false, layer = 'declared', generation = 0;
  const switcher = document.createElement('div'); switcher.className = 'block-graph-layers'; switcher.setAttribute('role', 'group'); switcher.setAttribute('aria-label', 'Graph layer');
  const buttons = {};
  for (const [key, label] of [['declared', 'Declared'], ['observed', 'Observed path']]) {
    const element = document.createElement('button'); element.type = 'button'; element.className = 'source-tool block-graph-tool'; element.textContent = label; element.setAttribute('aria-pressed', String(key === layer));
    element.addEventListener('click', () => setLayer(key)); buttons[key] = element; switcher.append(element);
  }
  view.tools.prepend(switcher);
  function setLayer(next) { layer = next; for (const [key, element] of Object.entries(buttons)) element.setAttribute('aria-pressed', String(key === layer)); render(); }
  async function render() {
    if (!isOpen) return;
    const owner = ++generation;
    if (layer === 'observed') {
      const path = getObservedPath?.();
      if (!path) { runner.cancel(); view.setTitle('Observed path'); view.setState('empty', 'Import a retained trace in Execution to draw its observed path. It stays a separate layer from declared flow.'); return; }
      await lay({type: 'observed', path}, owner);
    } else {
      const report = getReport();
      if (!report?.instructions.length) { runner.cancel(); view.setTitle('Static bytecode'); view.setState('empty', report ? 'No instructions decoded. See Inputs and limits.' : 'Analyze a bytecode image to draw its declared blocks.'); return; }
      await lay({type: 'vm', report}, owner);
    }
  }
  /** Builds and lays out the graph `message` names in the layout worker. */
  async function lay(message, owner) {
    view.setState('loading', 'Laying out the graph…');
    try {
      const result = await runner.run({...message, metrics: view.measurements()});
      if (owner === generation) view.setResult(result);
    } catch (error) { if (owner === generation && error.name !== 'AbortError') { const failure = blockGraphFailure(error); view.setState('error', failure.message, failure.retry); } }
  }
  function open() { isOpen = true; host.hidden = false; button.setAttribute('aria-pressed', 'true'); view.activate(); render(); }
  function close() { isOpen = false; generation += 1; host.hidden = true; button.setAttribute('aria-pressed', 'false'); runner.cancel(); view.release(); }
  return {toggle: () => (isOpen ? close() : open()), close, refresh: () => render()};
}
