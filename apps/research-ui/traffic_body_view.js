/* The code view of retained bytes, for the Response tab (traffic_response.js)
 * and a WebSocket message (traffic_messages.js): pretty print, wrap, one hex
 * window at a time, Copy, and Find over the whole of it. Captured text is only
 * ever assigned to textContent. */

// `open`: the bytes may end inside a character, which is left out rather than failed.
// Text that is not UTF-8 shows with replacement characters; control bytes mean binary.
function trafficResponseText(bytes, open = false) {
  try {
    const text = new TextDecoder('utf-8', {fatal: true}).decode(bytes, {stream: open});
    return /\u0000/.test(text) ? null : {text, lossy: false};
  } catch {
    if (bytes.some(byte => (byte < 32 && ![9, 10, 12, 13].includes(byte)) || byte === 127)) return null;
    return {text: new TextDecoder('utf-8', {fatal: false, ignoreBOM: true}).decode(bytes, {stream: open}), lossy: true};
  }
}

// `actions` adds [control, label, title, act] buttons to the toolbar after Copy.
function createTrafficBodyView({layouts, onChange, label, pretty = false, actions = () => []}) {
  // Bytes the sender itself calls binary open as hex (`view.binary`).
  const options = {pretty, wrap: true, hex: false, binaryHex: true, hexKey: null, hexOffset: 0};
  // Find stays apart from the view options: typing updates the shown body's
  // marks and count in place instead of drawing the body again. One count
  // runs at a time, over the whole document shown (source_syntax.js).
  const find = {query: '', rank: 0, entry: null, shown: null, reveal: false};

  function codeView(text, artifact, language, {rows = codeViewRows(text), layout = null, status = null, marks = new Map(), wrap = options.wrap} = {}) {
    const syntax = language === 'text' ? {kind: 'plain', mime_type: 'text/plain'}
      : {kind: artifact.kind === 'wasm' ? 'wasm' : 'response_body', mime_type: artifact.mime_type, url: artifact.url};
    return createCodeView({text, rows, syntax, label, className: 'traffic-response-code', rowClass: 'traffic-response-line',
      wrap, marks, current: -1, layout: layout?.map ? layout : null, onRaw: status && (raw => {status.textContent = codeViewRawText(raw);})});
  }

  // The count over the shown document: a new query or document stops the
  // previous one. Its marks and count repaint about every 200 ms while it runs.
  function findIn(key, document) {
    if (!find.query) {
      cancelSourceFind(find.entry?.search);
      find.entry = null;
      return null;
    }
    if (find.entry?.key === key && find.entry.query === find.query) return find.entry.search;
    cancelSourceFind(find.entry?.search);
    const entry = find.entry = {key, query: find.query, painted: 0};
    entry.search = startSourceFind(document(), find.query, {onProgress: search => {
      if (find.entry !== entry) return;
      if (search.status === 'running' && Date.now() - entry.painted < 200) return;
      entry.painted = Date.now();
      showFind();
    }});
    return entry.search;
  }

  // Count, marks and current match of the shown body. `reveal` moves to the
  // current match, now or once the count reaches one; a match in another hex
  // window opens that window.
  function showFind(reveal = false) {
    const shown = find.shown;
    if (!shown || shown.count.isConnected === false) return;
    if (reveal) find.reveal = true;
    const search = shown.search();
    const running = search?.status === 'running';
    const progress = running ? ` · finding ${Math.floor(100 * search.scanned / search.document.chunks)}%` : '';
    let current = -1, row = null;
    if (!search?.total) {
      find.rank = 0;
      shown.count.textContent = !find.query ? '' : search.error || (running ? `No matches yet${progress}` : 'No matches');
      if (!running) find.reveal = false;
    } else {
      find.rank = running ? Math.min(find.rank, search.total - 1) : find.rank % search.total;
      const match = sourceFindMatch(search, find.rank);
      shown.count.textContent = `${(find.rank + 1).toLocaleString('en-US')} of ${search.total.toLocaleString('en-US')}${running ? '+' : ''}${progress}`;
      const window = shown.hex ? shown.hex.windowOf(match.offset) : null;
      if (window !== null && window !== shown.hex.start) {
        if (find.reveal) {
          options.hexOffset = window;
          shown.container.dataset.renderKey = '';
          onChange();
          return;
        }
      } else {
        current = match.offset;
        row = codeViewRowAt(shown.rows, match.offset - shown.base);
      }
    }
    const marked = {search, current, scanned: search?.scanned ?? 0};
    if (marked.search !== shown.marked.search || marked.current !== shown.marked.current || marked.scanned !== shown.marked.scanned) {
      shown.marked = marked;
      shown.view.mark(shown.marks, current, row === null ? [] : [row]);
    }
    if (find.reveal && row !== null) {
      find.reveal = false;
      shown.view.reveal(row);
      shown.view.box.querySelector('.code-view-mark.is-current')?.scrollIntoView?.({block: 'center'});
    }
  }

  // Until the count is done, Next stops at the last match counted.
  function stepFind(direction) {
    const search = find.entry?.search;
    if (!search?.total) return;
    const moved = find.rank + direction;
    find.rank = search.status === 'running' ? Math.max(0, Math.min(search.total - 1, moved)) : (moved + search.total) % search.total;
    showFind(true);
  }

  function toolbar(container, binary, hexName, prettyable, text, copyNote) {
    const inHex = options[hexName];
    const bar = trafficNode('div', 'traffic-response-toolbar');
    bar.setAttribute('role', 'toolbar');
    bar.setAttribute('aria-label', `${label} view`);
    const toggle = (control, label, pressed, disabled = false) => {
      const button = trafficNode('button', 'secondary-button', label);
      button.type = 'button';
      button.dataset.control = control;
      button.setAttribute('aria-pressed', String(pressed));
      button.disabled = disabled;
      bar.append(button);
    };
    toggle('pretty', 'Pretty print', options.pretty && prettyable, !prettyable || inHex);
    // Hex rows stay whole, so the offset, bytes and text line up; a narrow pane scrolls sideways.
    toggle('wrap', 'Wrap', options.wrap && !binary && !inHex, binary || inHex);
    toggle('hex', 'Hex', binary || inHex, binary);
    const copy = trafficNode('button', 'secondary-button', 'Copy');
    copy.type = 'button';
    copy.dataset.control = 'copy';
    bar.append(copy);
    const more = new Map();
    for (const [name, text, title, act] of actions()) {
      const button = trafficNode('button', 'secondary-button', text);
      Object.assign(button, {type: 'button', title});
      button.dataset.control = name;
      more.set(name, act);
      bar.append(button);
    }
    const input = document.createElement('input');
    input.type = 'search';
    input.className = 'traffic-response-find';
    input.placeholder = 'Find';
    input.value = find.query;
    input.dataset.control = 'find';
    input.setAttribute('aria-label', `Find in ${label.toLowerCase()}`);
    bar.append(input);
    const count = trafficNode('span', 'traffic-response-count');
    count.setAttribute('aria-live', 'polite');
    const status = trafficNode('span', 'traffic-response-status');
    status.setAttribute('role', 'status');
    bar.append(count, status);
    bar.addEventListener('click', event => {
      const control = event.target.closest('button')?.dataset.control;
      if (!control) return;
      if (control === 'copy') {
        void trafficCopyText(text, status, copyNote);
        return;
      }
      if (more.has(control)) {
        more.get(control)();
        return;
      }
      const name = control === 'hex' ? hexName : control;
      options[name] = !options[name];
      container.dataset.renderKey = '';
      onChange();
    });
    input.addEventListener('input', () => {
      find.query = input.value;
      find.rank = 0;
      showFind(true);
    });
    input.addEventListener('keydown', event => {
      if (event.key !== 'Enter') return;
      event.preventDefault();
      stepFind(event.shiftKey ? -1 : 1);
    });
    return {bar, count};
  }

  // The toolbar and the code of `view` ({key, bytes, binary}). `artifact` names what the
  // bytes are; `openEnded` bytes may stop inside a character.
  function nodes(container, artifact, view, openEnded = false) {
    const parts = [];
    const bytes = view.bytes;
    const decoded = trafficResponseText(bytes, openEnded);
    const text = decoded?.text ?? null;
    const binary = text === null, hexName = view.binary ? 'binaryHex' : 'hex';
    const source = {kind: 'response_body', mime_type: artifact.mime_type, url: artifact.url};
    const language = binary ? 'bytes' : sourceSyntaxLanguage(source);
    const prettyable = !binary && sourcePrettySupported(source);
    let value = text;
    let note = null;
    let copyNote = 'Copied.';
    let layout = null;
    let hex = null;
    let document;
    const raw = trafficNode('p', 'traffic-body-note code-view-raw');
    raw.setAttribute('role', 'status');
    if (binary || options[hexName]) {
      // One window at a time, paged to the end of the body; Find counts every row.
      if (options.hexKey !== view.key) {
        options.hexKey = view.key;
        options.hexOffset = 0;
      }
      hex = codeViewHexWindow(bytes, options.hexOffset);
      value = hex.text;
      document = () => sourceFindHexDocument(bytes);
      if (hex.total > CODE_VIEW_HEX_BYTES) {
        const range = `bytes ${hex.start.toLocaleString('en-US')} to ${(hex.end - 1).toLocaleString('en-US')} of ${trafficByteCount(hex.total)}`;
        note = `Hex shows ${range}.`;
        copyNote = `Copied the hex of ${range}.`;
      }
    } else {
      if (options.pretty && prettyable) {
        // Bytes that are no artifact of their own are laid out in the page.
        layout = layouts.layout(artifact.artifact_id ? artifact : null, text, source, null);
        note = codeLayoutNote(layout);
        if (layout.status === 'ready') value = layout.text;
      }
      const searched = value;
      document = () => sourceFindTextDocument(searched);
    }
    const rows = codeViewRows(value);
    const shown = find.shown = {container, rows, hex, base: hex?.base ?? 0, marked: {search: null, current: -1, scanned: 0},
      key: JSON.stringify([view.key, hex ? 'hex' : layout?.status === 'ready' ? `pretty:${layout.engine}` : 'text'])};
    shown.search = () => findIn(shown.key, document);
    shown.marks = (first, last) => codeViewFindMarks(shown.marked.search, rows, first, last, shown.base);
    shown.view = codeView(value, artifact, hex ? 'text' : language, {rows, marks: shown.marks, wrap: options.wrap && !hex,
      layout: layout?.status === 'ready' ? layout : null, status: hex ? null : raw});
    const tools = toolbar(container, binary, hexName, prettyable, value, copyNote);
    shown.count = tools.count;
    parts.push(tools.bar);
    if (decoded?.lossy && !options[hexName]) parts.push(trafficNode('p', 'traffic-body-note', 'Not valid UTF-8; shown with replacement characters. Hex shows the exact bytes.'));
    if (note) parts.push(trafficNode('p', 'traffic-body-note', note));
    if (hex && hex.total > CODE_VIEW_HEX_BYTES) parts.push(trafficHexPager(hex, start => {options.hexOffset = start; onChange();}));
    parts.push(shown.view.box);
    if (layout?.status === 'ready' && layout.map) parts.push(raw);
    return parts;
  }

  return {options, nodes, codeView, showFind,
    // Before the container is drawn again.
    release() {
      find.shown?.view.dispose();
      find.shown = null;
    }};
}
