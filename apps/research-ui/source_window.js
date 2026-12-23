// The Sources editor window: Find in the shown source and in Inspect rows,
// revealing a column, byte or line, the paged window and its controls, the
// position text and the view shown (original, formatted or hex). Declarations
// only: loading it uses nothing that app.js or a later script defines.

      // Rebuilding a page costs far more than scanning for a match, so a match
      // already mounted moves only the caret. A column cut from its row still needs the render.
      function moveSourceCaretInMountedPage(editor, line, column, length) {
        if (editor.view.pageLoadingLine != null) return false;
        const excerpt = editor.window.rows[line - editor.window.start];
        if (excerpt?.line !== line || column < excerpt.columnStart || column + length > excerpt.columnEnd) return false;
        editor.window = {...editor.window, line, column};
        state.sourceWindow = {identity: editor.identity, representation: editor.representation, line, column};
        elements.sourceCode.querySelector('.current-line')?.classList.remove('current-line');
        elements.sourceCode.querySelector(`[data-local-line="${line}"]`)?.classList.add('current-line');
        setSourceGutterStop(line);
        renderSourceWindowControls(editor);
        return true;
      }

      function applySourceSearch(reset = true, direction = 0, {reveal = true} = {}) {
        const query = elements.sourceSearch.value;
        let editor = state.sourceEditorView;
        const source = selectedSource();
        // The coverage sentence is the Find field's tooltip and description.
        const status = message => {
          if (!elements.sourceSearchStatus) return;
          elements.sourceSearchStatus.textContent = message;
          elements.sourceSearch.title = `${message} Enter for next, Shift+Enter for previous.`;
        };
        globalThis.CSS?.highlights?.delete('source-search-match');
        // With Graph open, Find searches the drawn function's rows; Enter and
        // Shift+Enter step through the blocks that hold a match.
        if (typeof sourceGraphPanel !== 'undefined' && sourceGraphPanel.isOpen()) {
          const found = sourceGraphPanel.find(query, direction);
          if (query) {
            elements.sourcePosition.textContent = found;
            status(`${found} Find in Graph is a case-insensitive, single-line literal over the drawn function's rows.`);
            return;
          }
        }
        if (!editor || editor.identity !== sourceIdentity(source) || elements.sourceCode.hidden) {
          state.sourceSearchIndex = 0;
          if (query) elements.sourcePosition.textContent = 'Source text unavailable; nothing searched.';
          status('Load or explicitly retry this source to search its retained text.');
          return;
        }
        const coverage = editor.view.searchCoverage ?? 'Retained source text';
        if (!query) {
          state.sourceSearchIndex = 0;
          state.sourceWasmFind = null;
          cancelSourceFind(state.sourceFind?.search);
          state.sourceFind = null;
          elements.sourceCode.querySelectorAll('.source-line[data-line]').forEach(row => row.classList.toggle('search-match', false));
          elements.sourcePosition.textContent = sourcePositionText(editor, editor.window.line, editor.window.column);
          status(`${coverage}. Find is a case-insensitive, single-line literal; no source is fetched.`);
          return;
        }
        if (editor.view.wasm) {
          applyWasmInspectionSearch(editor, source, query, reset, direction, reveal, status);
          return;
        }
        applyDocumentSearch(editor, source, query, reset, direction, reveal, status, coverage);
      }

      // One Find runs over the selected document at a time; another query or
      // document stops it. Its count repaints about every 100 ms while it runs
      // and once at the end, and a Find typed before its first match was counted
      // moves to that match when it arrives.
      function sourceFindFor(identity, searched, kind, query) {
        const current = state.sourceFind;
        if (current?.identity === identity && current.searched === searched && current.kind === kind && current.query === query) return current;
        cancelSourceFind(current?.search);
        const find = {identity, searched, kind, query, reveal: false, painted: 0};
        const document = kind === 'hex' ? sourceFindHexDocument(searched) : sourceFindTextDocument(searched);
        find.search = startSourceFind(document, query, {onProgress: search => {
          if (state.sourceFind !== find) return;
          if (state.sourceEditorView?.identity !== identity || sourceIdentity(selectedSource()) !== identity || elements.sourceSearch.value !== query) {
            cancelSourceFind(search);
            state.sourceFind = null;
            return;
          }
          if (search.status === 'running' && Date.now() - find.painted < 100) return;
          find.painted = Date.now();
          const reveal = find.reveal && search.total > 0;
          if (reveal) find.reveal = false;
          applySourceSearch(false, 0, {reveal});
        }});
        state.sourceFind = find;
        return find;
      }

      // Find in the text shown, in the evidence behind a paged layout, or in
      // every hex row: an exact count over the whole document, kept in the
      // background (source_syntax.js), with each match placed on the page that
      // shows it. Another page is mounted for a match that is not on this one.
      function applyDocumentSearch(editor, source, query, reset, direction, reveal, status, coverage) {
        const view = editor.view, layout = view.formatted?.paged ? view.formatted : null, hex = view.hex ?? null;
        const searched = hex ? hex.bytes : layout ? view.active : editor.index.text;
        const find = sourceFindFor(editor.identity, searched, hex ? 'hex' : 'text', query), {search} = find;
        if (search.error) {elements.sourcePosition.textContent = search.error; status(coverage); return;}
        const originalIndex = layout ? editor.originalIndex ??= sourceDocumentIndex(view.active) : null;
        const layoutEnd = layout ? layout.anchors[layout.block + 1] ?? view.active.length : 0;
        const inverse = layout ? editor.layoutInverse ??= sourceWhitespaceInverse(layout.sourceInput, layout.text) : null;
        // The displayed {line, column, length} of a match, or null when another page shows it.
        const place = match => {
          if (hex) {
            const [part, ...rest] = sourceFindHexParts(search.document, match);
            return sourceDocumentLine(editor.index, part.line) ? {...part, rest} : null;
          }
          if (!layout) return {...sourceDocumentPosition(editor.index, match.offset), length: match.length};
          if (match.offset < layout.base || match.offset >= layoutEnd) return null;
          const start = inverse(match.offset - layout.base), last = inverse(match.offset + match.length - 1 - layout.base);
          const at = start === null ? null : sourceDocumentPosition(editor.index, start);
          return at && {...at, length: Math.max(1, (last ?? start) + 1 - start)};
        };
        const pageLine = match => hex ? Math.floor(match.offset / hex.rowUnits) : sourceFormatBlock(layout.anchors, match.offset) * layout.stride;
        const markRows = () => {
          let lines;
          if (layout) lines = new Set(sourceFindBetween(search, layout.base, layoutEnd).map(place).filter(Boolean).map(at => at.line));
          // A byte string marks every row it runs over, from the page before too.
          else if (search.tail) lines = new Set(sourceFindBetween(search, Math.max(0, (editor.window.start - search.tail) * hex.rowUnits), editor.window.end * hex.rowUnits)
            .flatMap(match => sourceFindHexParts(search.document, match)).map(part => part.line));
          else {
            const rows = editor.window.rows;
            const marks = sourceFindMarks(search, rows.map(row => hex ? [row.line * hex.rowUnits, (row.line + 1) * hex.rowUnits - 1] : [row.offset, row.offset + row.fullLength]));
            lines = new Set(rows.filter((row, index) => marks[index]).map(row => row.line));
          }
          elements.sourceCode.querySelectorAll('.source-line[data-line]').forEach(row => row.classList.toggle('search-match', lines.has(Number(row.dataset.localLine))));
        };
        const running = search.status === 'running';
        const progress = running ? ` · finding ${Math.floor(100 * search.scanned / search.document.chunks)}%` : '';
        status(coverage);
        if (!search.total) {
          state.sourceSearchIndex = 0;
          if (reveal) find.reveal = true;
          markRows();
          elements.sourcePosition.textContent = running ? `No matches yet${progress}`
            : view.searchIncomplete ? '0 matches in the searched display; source coverage is incomplete.' : '0 matches in complete retained text.';
          return;
        }
        // Until the count is done, Next stops at the last match counted.
        const moved = reset ? 0 : state.sourceSearchIndex + direction;
        state.sourceSearchIndex = running ? Math.max(0, Math.min(search.total - 1, moved)) : (moved + search.total) % search.total;
        const rank = state.sourceSearchIndex, match = sourceFindMatch(search, rank);
        const count = `${(rank + 1).toLocaleString()} of ${search.total.toLocaleString()}${running ? '+' : ''} ${search.total === 1 && !running ? 'match' : 'matches'}`;
        const at = place(match);
        if (!at) {
          if (reveal) {
            // Typing stays in Find. A page read earlier mounts at once, and
            // that render resumes this search, which places and marks the match.
            state.sourcePagedFind = {identity: editor.identity, query, index: rank};
            moveSourceWindow(pageLine(match), 0, {focus: false});
            if (!state.sourcePagedFind) return;
          }
          const original = originalIndex ? sourceDocumentPosition(originalIndex, match.offset) : null;
          const where = original ? `original ${original.line + 1}:${original.column + 1}` : `row ${(pageLine(match) + 1).toLocaleString()}`;
          elements.sourcePosition.textContent = `${sourceFindElsewhere(editor, query, count, where, original ? 'reading its part of the layout…' : 'reading its rows…')}${progress}`;
          markRows();
          return;
        }
        if (reveal) state.sourcePagedFind = null;
        if (reveal && !moveSourceCaretInMountedPage(editor, at.line, at.column, at.length)) {
          // Mount only the matched line/column window. Never enter the full
          // Sources route, which can start explicitly selected analysis.
          renderSourceContent(source, sourceViewOfShownLine(source, editor, at.line, at.column), {line: at.line, column: at.column, search: false});
          editor = state.sourceEditorView;
        }
        markRows();
        elements.sourcePosition.textContent = `${count} · ${sourcePositionText(editor, at.line, at.column)}${progress}`;
        if (!markSourceMatch(at.line, at.column, at.length, at.rest) || !reveal) return;
        revealSourceColumn(elements.sourceCode.querySelector(`[data-line="${at.line + 1}"]`), at.column);
      }

      // The position while the current match is on another page. Its page is
      // being read only when Find asked for it; after Go to line or a move to
      // other lines, the lines shown have the position and the match its place.
      function sourceFindElsewhere(editor, query, count, where, reading) {
        const find = state.sourcePagedFind;
        return find?.identity === editor.identity && find.query === query ? `${count} · ${where} · ${reading}`
          : `${sourcePositionText(editor, editor.window.line, editor.window.column)} · ${count}, at ${where}`;
      }

      // Inspect holds one page of rows, so Find counts every row's matches on
      // the backend and moves to each match's page. Analyst names and original
      // bytes are not searched; Hex finds bytes.
      function applyWasmInspectionSearch(editor, source, query, reset, direction, reveal, status) {
        const coverage = 'Every inspection row, searched on the backend; analyst names and original bytes are not searched';
        const search = wasmInspection.search(source, query);
        clearTimeout(state.sourceWasmFindTimer);
        const markRows = () => {
          const lines = new Set(wasmInspection.matchesIn(source, query, editor.window.start, editor.window.end).map(match => match.row));
          elements.sourceCode.querySelectorAll('.source-line[data-line]').forEach(row => row.classList.toggle('search-match', lines.has(Number(row.dataset.localLine))));
        };
        const wait = message => {
          state.sourceWasmFind = {identity: editor.identity, query, reveal: reveal || (state.sourceWasmFind?.query === query && state.sourceWasmFind.reveal)};
          elements.sourcePosition.textContent = message;
          status(coverage);
          markRows();
        };
        if (reset) state.sourceSearchIndex = 0;
        if (!search || search.status === 'loading') {
          // The count needs every row once; the elapsed time says it is still going.
          wait(`Finding in every inspection row… ${Math.floor((Date.now() - (search?.started ?? Date.now())) / 1000)} s`);
          state.sourceWasmFindTimer = setTimeout(() => { if (state.sourceWasmFind?.query === query) applySourceSearch(false, 0, {reveal: false}); }, 1000);
          return;
        }
        if (search.status === 'error') {
          state.sourceWasmFind = null;
          elements.sourcePosition.textContent = `Find failed: ${search.error}`;
          status(coverage);
          markRows();
          return;
        }
        if (!search.total) {
          state.sourceWasmFind = null;
          state.sourceSearchIndex = 0;
          elements.sourcePosition.textContent = '0 matches in every inspection row.';
          status(coverage);
          markRows();
          return;
        }
        state.sourceSearchIndex = (state.sourceSearchIndex + direction + search.total) % search.total;
        const rank = state.sourceSearchIndex, count = `${(rank + 1).toLocaleString()} of ${search.total.toLocaleString()} ${search.total === 1 ? 'match' : 'matches'}`;
        const match = wasmInspection.match(source, query, rank);
        if (!match) {wait(`${count} · reading its place…`); return;}
        state.sourceWasmFind = null;
        const row = editor.view.wasm.row(match.row);
        if (!row) {
          if (reveal) {
            // Typing stays in Find. The match's page mounts once it is read,
            // and that render resumes this search, which places and marks it.
            state.sourcePagedFind = {identity: editor.identity, query, index: rank};
            moveSourceWindow(match.row, 0, {focus: false});
            if (!state.sourcePagedFind) return;
          }
          elements.sourcePosition.textContent = sourceFindElsewhere(editor, query, count, `inspection row ${(match.row + 1).toLocaleString()}`, 'reading its page…');
          status(coverage);
          markRows();
          return;
        }
        const column = wasmInspectionTextColumn(row) + match.column;
        if (reveal) state.sourcePagedFind = null;
        if (reveal && !moveSourceCaretInMountedPage(editor, match.row, column, match.length)) {
          renderSourceContent(source, sourceViewOfShownLine(source, editor, match.row, column), {line: match.row, column, search: false});
          editor = state.sourceEditorView;
        }
        markRows();
        status(coverage);
        elements.sourcePosition.textContent = `${count} · Inspection row ${(match.row + 1).toLocaleString()}, Column ${column + 1}`;
        if (!markSourceMatch(match.row, column, match.length) || !reveal) return;
        revealSourceColumn(elements.sourceCode.querySelector(`[data-line="${match.row + 1}"]`), column);
      }

      function revealSourceColumn(row, column, focus = false) {
        if (!row) return;
        if (focus) {row.tabIndex = -1; row.focus({preventScroll: true});}
        row.scrollIntoView({block: 'center', inline: 'nearest'});
        const text = row.querySelector('.source-text');
        if (!text?.textContent.length) return;
        const offset = column - Number(row.dataset.columnStart ?? 0);
        if (offset < 0 || offset > text.textContent.length) return;
        // The final column is an empty caret after the last scalar. Reveal its
        // neighboring glyph without changing the requested absolute location.
        const visible = Math.min(offset, text.textContent.length - 1);
        const range = sourceOccurrenceRange(text, {column: visible, length: 1});
        if (!range) return;
        revealSourceBounds(range.getBoundingClientRect());
      }

      // Code scrolls sideways only to a column out of view, so a match that is
      // already in view keeps the line numbers and the start of its line.
      function revealSourceBounds(bounds) {
        const viewport = elements.sourceCodeWrap.getBoundingClientRect(), inset = Math.min(120, viewport.width / 4);
        const left = bounds.left - viewport.left;
        if (left < 0 || left > viewport.width - inset) elements.sourceCodeWrap.scrollLeft += left - inset;
      }

      function renderSourceWindowControls(editor = state.sourceEditorView) {
        if (!elements.sourceWindow) return;
        elements.sourceGoto.disabled = !editor;
        elements.sourceWindowPrevious.hidden = !editor || editor.window.start === 0;
        elements.sourceWindowNext.hidden = !editor || editor.window.end === editor.index.lineCount;
        if (!editor) {elements.sourceWindow.hidden = true; return;}
        const {window: window, index} = editor;
        const total = String(index.lineCount);
        const loading = editor.view.pageLoadingLine ?? null;
        elements.sourceWindowLabel.textContent = loading === null ? `Lines ${window.start + 1}–${window.end} of ${total}`
          : `Lines ${window.start + 1}–${window.end} of ${total} · reading line ${loading + 1}…`;
        elements.sourceWindowPrevious.textContent = window.start ? `↑ Lines ${Math.max(1, window.start - SOURCE_WINDOW_LINES + 1)}–${window.start}` : '';
        elements.sourceWindowNext.textContent = window.end < index.lineCount ? `↓ Lines ${window.end + 1}–${Math.min(index.lineCount, window.end + SOURCE_WINDOW_LINES)} of ${total}` : '';
        if (document.activeElement !== elements.sourceWindowLine) elements.sourceWindowLine.value = String(window.line + 1);
        if (document.activeElement !== elements.sourceWindowColumn) elements.sourceWindowColumn.value = String(Math.max(0, window.column) + 1);
        elements.sourceWindowLine.max = String(index.lineCount);
      }

      // The byte of a module its hex or Inspect rows are at: the caret or the
      // start of a selection, else the byte or row the rows were moved to. Null
      // in a file that was only opened. `beside`: Graph or Readable moved them.
      function sourceSelectedByte(source) {
        const editor = state.sourceEditorView, moved = state.sourceByte, caret = state.sourceCaret;
        if (!editor || editor.identity !== sourceIdentity(source)) return null;
        const {line, column} = editor.window, {hex, wasm} = editor.view;
        const set = caret?.editor === editor && caret.from === [line, column].join() && (caret.line !== line || caret.column !== column) ? caret : null;
        if (!set && moved?.identity === editor.identity && moved.representation === editor.representation && moved.line === line) return {byte: moved.byte, line, beside: moved.beside};
        if (!set && !line && !column) return null;
        const at = set ?? {line, column};
        const byte = hex ? sourceHexColumnByte(hex, at.line, at.column) ?? hex.row(at.line) : wasm?.row(at.line)?.byte_offset ?? null;
        return byte === null ? null : {byte, line: at.line, beside: false};
      }

      // Remembers the exact byte a move to its row was for.
      function noteSourceByte(line, byte, beside) {
        const editor = state.sourceEditorView;
        state.sourceByte = editor && {identity: editor.identity, representation: editor.representation, line, byte, beside};
      }

      /** Shows an offset in the disassembly or hex pane beside a graph; only `focus: false` leaves the focus where it is. */
      function revealGraphByteOffset(offset, {focus = true} = {}) {
        if (state.sourceEditorView?.view.wasm) {
          revealWasmInspectionByte(selectedSource(), offset, {graph: true});
          return;
        }
        const line = Math.floor(offset / 16);
        moveSourceWindow(line, 0, {focus});
        noteSourceByte(line, offset, true);
        const row = elements.sourceCode.querySelector(`[data-local-line="${line}"]`);
        if (row) { row.scrollIntoView({block: 'center'}); row.setAttribute('data-graph-reveal', 'true'); }
      }

      // Inspect holds one page of rows, so the row for an original byte (the
      // first row at it, or else the last one before it) is found on the
      // backend. False when this module is no longer inspected or the byte
      // precedes every row.
      async function revealWasmInspectionByte(source, offset, {graph = false, focus = false} = {}) {
        const line = await wasmInspection.locate(source, offset);
        if (line === null || !source || sourceIdentity(selectedSource()) !== sourceIdentity(source) || !state.sourceEditorView?.view.wasm) return false;
        state.sourcePagedReveal = {identity: sourceIdentity(source), line, graph};
        moveSourceWindow(line, 0, {focus});
        noteSourceByte(line, offset, graph);
        revealPagedLine();
        return true;
      }

      // A line asked for on another page is scrolled to once that page mounts.
      function revealPagedLine() {
        const reveal = state.sourcePagedReveal, editor = state.sourceEditorView;
        if (!reveal || reveal.identity !== editor?.identity || editor.view.pageLoadingLine != null || !sourceDocumentLine(editor.index, reveal.line)) return;
        state.sourcePagedReveal = null;
        const row = elements.sourceCode.querySelector(`[data-local-line="${reveal.line}"]`);
        if (!row) return;
        row.scrollIntoView({block: 'center'});
        if (reveal.graph) row.setAttribute('data-graph-reveal', 'true');
      }

      // The view for a line of the page on screen. Going there gives up the page
      // an earlier Find or Go to line is still reading: it is kept when it
      // arrives, and the editor stays where the researcher went.
      function sourceViewOfShownLine(source, editor, line, column) {
        state.sourcePlace = null;
        if (state.sourcePagedReveal?.line !== line) state.sourcePagedReveal = null;
        if (editor.view.pageLoadingLine == null) return editor.view;
        state.sourceWindow = {identity: editor.identity, representation: editor.representation, line, column};
        return sourceDisplayView(source);
      }

      // Go to line and the pane controls move focus to the code; that move is
      // the researcher's own and drops a Find still waiting for its page. Find
      // passes focus: false so typing stays in its field.
      function moveSourceWindow(line, column = 0, {focus = true} = {}) {
        const editor = state.sourceEditorView, source = selectedSource();
        const bounds = editor && sourceDocumentLine(editor.index, line), paged = Boolean(editor?.view.page ?? editor?.view.formatted?.paged);
        if (!editor || editor.identity !== sourceIdentity(source) || !Number.isSafeInteger(line) || line < 0 || line >= editor.index.lineCount ||
            !Number.isSafeInteger(column) || column < 0 || column > (bounds?.length ?? (paged ? Infinity : 0))) return false;
        const find = focus ? null : state.sourcePagedFind;
        if (focus) state.sourcePagedFind = null;
        if (!bounds) {
          // Another page of a large layout; the editor moves once it is read,
          // and that render (applySourceSearch) writes the position. A page
          // read earlier is shown at once.
          state.sourcePlace = null;
          state.sourceWindow = {identity: editor.identity, representation: editor.representation, line, column};
          if (state.sourcePagedReveal?.line !== line) state.sourcePagedReveal = {identity: editor.identity, line, graph: false};
          renderSourceContent(source, sourceDisplayView(source), {line, column, search: false});
          if (!sourceDocumentLine(state.sourceEditorView.index, line)) {
            elements.sourcePosition.textContent = `Line ${line + 1} · reading this part of the layout…`;
            return true;
          }
          // That render resumed a pending Find, which placed and marked its match.
          if (find && !state.sourcePagedFind) return true;
        } else renderSourceContent(source, sourceViewOfShownLine(source, editor, line, column), {line, column, search: false});
        applySourceSearch(false, 0, {reveal: false});
        elements.sourcePosition.textContent = sourcePositionText(state.sourceEditorView, line, column);
        const row = elements.sourceCode.querySelector(`[data-local-line="${line}"]`);
        revealSourceColumn(row, column, focus);
        return true;
      }

      // The line numbers are one Tab stop: a line's own, or the nearest one that
      // leads somewhere. The arrow keys move between them (sourceGutterKeydown).
      function setSourceGutterStop(line) {
        const editor = state.sourceEditorView, gutters = editor?.gutters ?? [];
        const stop = gutters.find(value => value.line >= line) ?? gutters.at(-1);
        if (!stop || stop === editor.gutterStop) return;
        editor.gutterStop?.gutter.setAttribute('tabindex', '-1');
        stop.gutter.setAttribute('tabindex', '0');
        editor.gutterStop = stop;
      }

      function sourceGutterKeydown(event) {
        const at = event.target.closest?.('.source-gutter');
        if (!at || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        const gutters = state.sourceEditorView?.gutters ?? [], from = gutters.findIndex(({gutter}) => gutter === at);
        const to = {ArrowUp: from - 1, ArrowDown: from + 1, PageUp: from - 20, PageDown: from + 20, Home: 0, End: gutters.length - 1}[event.key];
        if (from < 0 || to === undefined) return;
        event.preventDefault();
        const next = gutters[Math.max(0, Math.min(gutters.length - 1, to))];
        setSourceGutterStop(next.line);
        next.gutter.focus();
      }

      // The displayed position of an offset in one of the mounted text nodes.
      function sourceTextPoint(editor, node, offset) {
        const text = (node?.nodeType === 1 ? node : node?.parentElement)?.closest?.('.source-text');
        if (!editor || !text || !elements.sourceCode.contains(text)) return null;
        const prefix = document.createRange();
        prefix.setStart(text, 0);
        prefix.setEnd(node, offset);
        const row = text.closest('.source-line'), line = Number(row.dataset.localLine);
        const column = Number(row.dataset.columnStart ?? 0) + prefix.toString().length, start = sourceDocumentOffset(editor.index, line);
        return start === null ? null : {line, column, offset: start + column};
      }

      // Where the researcher reads: the caret while it is in view, else the
      // line last moved to, else the first text in view. `top` is the line's
      // height in the pane.
      function sourceReadingPoint(editor) {
        const pane = elements.sourceCodeWrap.getBoundingClientRect(), rows = [...elements.sourceCode.children];
        const left = Math.max(pane.left, rows[0]?.querySelector('.source-gutter')?.getBoundingClientRect().right ?? pane.left);
        const placed = point => {
          const row = elements.sourceCode.querySelector(`[data-local-line="${point.line}"]`), box = row?.getBoundingClientRect();
          if (!box || box.bottom <= pane.top || box.top >= pane.bottom) return null;
          return {row, box, point: {line: point.line, column: point.column, top: box.top - pane.top}};
        };
        const across = ({row, box, point}) => {
          const text = row.querySelector('.source-text'), length = text?.textContent.length ?? 0;
          if (!length) return point;
          const local = Math.max(0, Math.min(length - 1, point.column - Number(row.dataset.columnStart ?? 0)));
          const glyph = sourceOccurrenceRange(text, {column: local, length: 1})?.getBoundingClientRect();
          if (!glyph || glyph.right >= left && glyph.left <= pane.right) return point;
          const range = document.caretRangeFromPoint?.(left + 2, (box.top + box.bottom) / 2);
          const seen = range ? sourceTextPoint(editor, range.startContainer, range.startOffset) : null;
          return seen?.line === point.line ? {...point, column: seen.column} : point;
        };
        const selection = globalThis.getSelection?.(), caret = selection?.rangeCount ? sourceTextPoint(editor, selection.focusNode, selection.focusOffset) : null;
        const known = caret && placed(caret) || placed(editor.window);
        if (known) return across(known);
        const first = rows.find(row => {const box = row.getBoundingClientRect(); return (box.top + box.bottom) / 2 > pane.top;});
        const shown = first && placed({line: Number(first.dataset.localLine), column: Number(first.dataset.columnStart ?? 0)});
        return shown ? across(shown) : null;
      }

      // The reader's place, as an offset in the text the shown layout was made
      // from and in the captured text, so any other layout of it can be placed.
      function sourceReadingPlace(editor) {
        const point = sourceReadingPoint(editor), {view, index} = editor, layout = view.formatted;
        const start = point && sourceDocumentOffset(index, point.line);
        if (start === null || start === undefined || layout && !layout.map) return null;
        let offset = start + point.column;
        if (layout) {
          const visible = sourceFirstNonSpace(layout.text, offset, layout.text.length), input = layout.sourceInput ?? view.active;
          const at = visible === null ? input.length : sourceWhitespaceWalker(layout.map, input, layout.text)(visible);
          if (at === null) return null;
          offset = at + (layout.base ?? 0);
        }
        if (!view.derived) return {identity: editor.identity, text: view.active, offset, original: offset, top: point.top};
        const segments = sourceDerivedSegments(view);
        // Text the cleanup added has no original; the code before it does.
        const original = derivedOriginalOffset(segments, offset) ?? segments.findLast(segment => segment.derived_start <= offset && segment.original_start != null)?.original_end ?? null;
        return {identity: editor.identity, text: view.active, offset, original, top: point.top};
      }

      function sourceDerivedSegments(view) {
        return sourceSegmentsUTF16(view.mapOriginal, view.active, view.derived.segments ?? [], view.derived.offset_unit);
      }

      // The place to keep when this render shows the same source in another
      // layout: pretty-printed or not, cleaned or not, or a layout that has
      // just been read. A requested location wins.
      function sourcePlaceToKeep(source, view) {
        const pending = state.sourcePlace, editor = state.sourceEditorView, identity = source ? sourceIdentity(source) : null;
        state.sourcePlace = null;
        if (!view || view.wasm || view.hex || state.sourceReveal?.identity === identity) return null;
        if (pending?.identity === identity) return pending;
        if (editor?.identity !== identity || editor.view.wasm || editor.view.hex) return null;
        const layout = shown => shown.formatted?.anchors ?? shown.formatted ?? null;
        if (editor.representation === sourceRepresentation(source) && editor.view.active === view.active && layout(editor.view) === layout(view)) return null;
        return sourceReadingPlace(editor);
      }

      // Moves the editor to a place without taking focus. One on another page of
      // a large layout is kept until that page is read.
      function showSourcePlace(place) {
        const editor = state.sourceEditorView, view = editor?.view;
        if (!place || editor?.identity !== place.identity || view.wasm || view.hex) return false;
        const offset = view.active === place.text ? place.offset : place.original === null ? null
          : view.derived ? originalDerivedOffset(sourceDerivedSegments(view), place.original) : place.original;
        const layout = view.formatted;
        if (offset === null || layout && !layout.map) return false;
        if (layout?.paged) {
          const block = sourceFormatBlock(layout.anchors, offset);
          if (block !== layout.block) {
            if (!moveSourceWindow(block * layout.stride, 0, {focus: false})) return false;
            const shown = state.sourceEditorView.view;
            if (shown.pageLoadingLine == null && shown.formatted?.block === block) return showSourcePlace(place);
            state.sourcePlace = place;
            return true;
          }
        }
        const local = offset - (layout?.base ?? 0);
        const shown = layout ? sourceWhitespaceInverse(layout.sourceInput ?? view.active, layout.text)(local) : local;
        const at = shown === null ? null : sourceDocumentPosition(editor.index, shown);
        if (!at || !moveSourceWindow(at.line, at.column, {focus: false})) return false;
        const row = place.top === undefined ? null : elements.sourceCode.querySelector(`[data-local-line="${at.line}"]`);
        if (row) elements.sourceCodeWrap.scrollTop += row.getBoundingClientRect().top - elements.sourceCodeWrap.getBoundingClientRect().top - place.top;
        return true;
      }

      // A displayed location, with its original one when the view is a layout or derived text.
      // A layout prints every token as captured, so a caret after its line's last
      // visible character, or on an empty line, sits just after the previous one.
      function sourcePositionText(editor, line, column) {
        if (editor.view.hex) {
          const byte = sourceHexColumnByte(editor.view.hex, line, column);
          return `Line ${line + 1}, Column ${column + 1}${byte === null ? '' : ` · byte 0x${byte.toString(16)}`}`;
        }
        const start = sourceDocumentOffset(editor.index, line), map = editor.mappingContext?.position;
        let original = start === null || !map ? null : map(start + column, start + (sourceDocumentLine(editor.index, line)?.length ?? 0));
        if (!original && start !== null && map && editor.view.formatted?.map && !editor.view.derived) {
          const text = editor.index.text;
          let at = Math.min(start + column, text.length) - 1;
          while (at >= 0 && sourceFormatSpace(text.charCodeAt(at))) at--;
          const previous = at < 0 ? null : map(at, at + 1);
          if (previous) original = {line: previous.line, column: previous.column + 1};
        }
        return `Line ${line + 1}, Column ${column + 1}${original ? ` (original ${original.line + 1}:${original.column + 1})` : ''}`;
      }

      // Each page of a large layout starts from the original's lexer state at its first character.
      function sourceOriginalHighlighter(source, text) {
        const identity = sourceIdentity(source), cached = state.sourceOriginalHighlighter;
        if (cached?.identity === identity && cached.text === text) return cached.highlighter;
        const highlighter = createSourceHighlighter(source, sourceDocumentIndex(text));
        state.sourceOriginalHighlighter = {identity, text, highlighter};
        return highlighter;
      }

      function sourceRepresentation(source) {
        return JSON.stringify([sourceIdentity(source), state.sourceWasm, state.sourceDeobfuscated, state.sourceFormatted,
          state.sourceDeobfuscated ? deobfuscationKey(source) : null]);
      }

      function sourceWantedLine(source) {
        const saved = state.sourceWindow;
        return saved?.identity === sourceIdentity(source) && saved.representation === sourceRepresentation(source) ? saved.line : 0;
      }

      function sourceFormattedView(source, value, variant) {
        // The backend Oxc layout for JavaScript evidence, read one 1,000-line page at a time; otherwise the in-page layout, off the UI thread.
        const backend = variant === 'original' ? sourceFormatClient.page(source, value, sourceWantedLine(source)) : null;
        if (backend && !backend.fallback) return backend;
        const key = `${sourceIdentity(source)}|${variant}`, notice = backend?.notice ?? null;
        const prior = state.sourceFormatCache.get(key);
        if (prior?.sourceInput === value && prior.notice === notice) return prior;
        const entry = {pending: true, sourceInput: value, notice};
        state.sourceFormatCache.set(key, entry);
        sourceFormatClient.layout(source, value).then(result => {
          if (state.sourceFormatCache.get(key) !== entry) return;
          Object.assign(entry, result, {pending: false});
          boundSourceAnalysis(state.sourceFormatCache, 8, 64 * 1024 * 1024, Infinity, key);
          if (state.sourceFormatted && sourceIdentity(selectedSource()) === sourceIdentity(source)) renderSources();
        });
        return entry;
      }


      function sourceDisplayView(source) {
        if (state.sourceWasm && source.kind === 'wasm' && source.source_type === 'artifact') {
          // One row per line, a page at a time; while another page is read,
          // the page shown last stays.
          const wanted = sourceWantedLine(source), inspection = wasmInspection.page(source, wanted);
          const page = inspection?.pending ? inspection.previous : inspection;
          if (page) {
            return {content: page.text, lineMap: null, wasm: page, page, pageLoadingLine: inspection.pending ? wanted : null,
              searchCoverage: 'Every inspection row, searched on the backend; not original source text',
              searchIncomplete: wasmInspection.state(source)?.summary?.status === 'partial'};
          }
        }
        if (source.hexBytes !== undefined) {
          // Every byte, as rows formatted one 1,000-row page at a time.
          const page = sourceHexView(source, sourceWantedLine(source));
          return {content: page.text, lineMap: null, hex: page, page, pageLoadingLine: null,
            searchCoverage: 'Every byte of the verified artifact, as its hex rows; two or more bytes are found with or without spaces, across rows too', searchIncomplete: false};
        }
        const verifiedOriginal = sourceFactsPanel.original(source);
        const preview = source.content ?? '';
        const original = verifiedOriginal ?? (Number.isSafeInteger(source.sourceTextLength) ? preview.slice(0, source.sourceTextLength) : preview);
        const derived = state.sourceDeobfuscated && source.kind === 'javascript' ? sourceDerivedView(source) : null;
        const active = derived?.text ?? original;
        const formatResult = state.sourceFormatted
          ? sourceFormattedView(source, active, derived ? `derived:${deobfuscationKey(source)}` : 'original')
          : null;
        // While another page loads, the page shown last stays.
        const shown = formatResult?.pending ? formatResult.previous ?? null : null;
        const formatted = shown ?? (formatResult && !formatResult.error && !formatResult.pending ? formatResult : null);
        return {
          formatPending: Boolean(formatResult?.pending && !shown),
          pageLoadingLine: shown ? sourceWantedLine(source) : null,
          formatNotice: formatResult?.notice ?? null,
          original,
          derived,
          active,
          formatted,
          formatError: formatResult?.error ?? null,
          content: formatted?.text ?? active,
          mapOriginal: derived ? source.deobfuscation.original_source : original,
          sourceVersion: derived ? source.deobfuscation.sourceWindowVersion : null,
          searchIncomplete: verifiedOriginal === undefined && !derived && Boolean(source.contentLossy),
          searchCoverage: derived ? 'Complete retained derived text; transformation coverage is separate'
            : verifiedOriginal !== undefined ? 'Complete hash-verified original text'
              : source.contentLossy ? 'Lossy retained display only; absence in original bytes is unproven'
                : source.contentLoneSurrogates ? 'Complete retained source text; lone surrogates shown as U+FFFD'
                : 'Complete retained source text'
        };
      }

      // The hex page shown last, reused while the editor stays on its rows.
      function sourceHexView(source, line) {
        const shown = state.sourceHexPage;
        if (shown?.source === source && shown.page.bytes === source.hexBytes && line >= shown.page.lineBase && line < shown.page.lineBase + SOURCE_HEX_PAGE_ROWS) return shown.page;
        const page = sourceHexPage(source.hexBytes, line);
        state.sourceHexPage = {source, page};
        return page;
      }

      function retrySourcePreview(source) {
        const identity = sourceIdentity(source);
        if (sourceIdentity(selectedSource()) !== identity || !sourceIsCurrent(source)) return;
        if (source.source_type === 'artifact') loadArtifactContent(state.artifacts.find(value => sourceIdentity(value) === identity), {retry: true});
      }
