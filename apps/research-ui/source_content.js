// Drawing Sources: the code of the selected source with its language and
// colors, the panes and display controls, invocation site positions, and
// revealing original lines and fact ranges. Declarations only: loading it uses
// nothing that app.js or a later script defines.

      function renderSourceContent(source, view = null, target = {}) {
        const identity = sourceIdentity(source);
        const resetEditor = () => {state.sourceEditorView = null; elements.sourceCode.replaceChildren(); renderSourceWindowControls(null);
          if (elements.sourceSearchStatus) elements.sourceSearchStatus.textContent = 'Source text unavailable; nothing searched.';
          if (elements.sourcePosition) elements.sourcePosition.textContent = '';};
        if (!source) {
          resetEditor();
          elements.sourceLanguage.textContent = 'Plain text';
          elements.sourceCode.hidden = true;
          elements.sourceCodeEmpty.hidden = false;
          elements.sourceCodeEmpty.textContent = 'Select a JavaScript file, WASM module, source map, or approved response body.';
          return;
        }
        if (state.sourceWasm && source.kind === 'wasm' && source.source_type === 'artifact' && !view?.wasm && wasmInspection.state(source)?.status !== 'ready') {
          renderWasmInspectionPending(source);
          return;
        }
        if (source.loading && sourceFactsPanel.original(source) === undefined) {
          resetEditor();
          elements.sourceLanguage.textContent = 'Detecting syntax';
          elements.sourceCode.hidden = true;
          elements.sourceCodeEmpty.hidden = false;
          renderSourceLoading(source);
          return;
        }
        if ((source.loadError || !sourcePreviewLoaded(source)) && sourceFactsPanel.original(source) === undefined) {
          resetEditor();
          elements.sourceLanguage.textContent = 'Unavailable';
          elements.sourceCode.hidden = true;
          elements.sourceCodeEmpty.hidden = false;
          const retry = textElement('button', 'secondary-button', 'Retry source');
          retry.type = 'button';
          retry.addEventListener('click', retrySourcePreview.bind(null, sourceReference(source)));
          elements.sourceCodeEmpty.replaceChildren(document.createTextNode(source.loadError || 'This preview was released to keep Sources memory bounded. Reopen its immutable bytes.'), retry);
          if (source.loadError) elements.sourcePosition.textContent = 'Preview unavailable. The previous caret does not apply to this file.';
          return;
        }
        view ??= sourceDisplayView(source);
        const content = view.content;
        const representation = sourceRepresentation(source);
        const page = view.page ?? (view.formatted?.paged ? view.formatted : null);
        const mapping = view.wasm ?? view.derived ?? null;
        const formatting = view.formatted ?? null;
        const previous = state.sourceEditorView;
        const sameDocument = previous?.representation === representation && previous.content === content && previous.mapping === mapping && previous.formatting === formatting;
        const index = sameDocument ? previous.index : page ? sourcePageIndex(content, page.lineBase, page.lineCount) : sourceDocumentIndex(content);
        const savedWindow = state.sourceWindow?.identity === identity && state.sourceWindow.representation === representation ? state.sourceWindow : null;
        const requestedLine = target.line ?? savedWindow?.line ?? 0;
        const requestedColumn = target.column ?? savedWindow?.column ?? 0;
        const clampedLine = Math.max(0, Math.min(index.lineCount - 1, Number.isSafeInteger(requestedLine) ? requestedLine : 0));
        // While another page of the layout is read, the page shown last stays
        // exactly as it is: only the window controls say what is being read.
        const window = sameDocument && (view.pageLoadingLine != null || previous.window.line === clampedLine && previous.window.column === requestedColumn)
          ? previous.window : sourceDocumentWindow(index, clampedLine, requestedColumn);
        state.sourceWindow = view.pageLoadingLine === null || view.pageLoadingLine === undefined
          ? {identity, representation, line: window.line, column: window.column}
          : {identity, representation, line: view.pageLoadingLine, column: target.column ?? savedWindow?.column ?? 0};
        const highlighter = sameDocument && previous.highlighter ? previous.highlighter
          : createSourceHighlighter(view.wasm ? {kind: 'plain', mime_type: 'text/plain'} : source, index,
            view.formatted?.paged ? {highlighter: sourceOriginalHighlighter(source, view.active), offset: page.base} : null);
        // The synchronous budget is spent in slices: a page of a large layout is
        // seeded only once the original's lexer reaches its first character, so a
        // page within the budget is colored before its first paint.
        for (let spent = 0; spent < SOURCE_COLOR_SYNC_UNITS && !highlighter.ready(window.rows); spent += SOURCE_COLOR_SLICE_UNITS) highlighter.advance(SOURCE_COLOR_SLICE_UNITS);
        const colored = highlighter.ready(window.rows);
        const sameWindow = sameDocument && previous.window.line === window.line && previous.window.column === window.column && previous.colored === colored;
        if (sameWindow) {
          const coverageChanged = previous.view.searchCoverage !== view.searchCoverage || previous.view.searchIncomplete !== view.searchIncomplete;
          previous.view = view;
          renderSourceWindowControls(previous);
          if (coverageChanged && target.search !== false) applySourceSearch(false, 0, {reveal: false});
          return;
        }
        elements.sourceCodeEmpty.replaceChildren();
        const sameOwner = sameDocument && previous.window.start === window.start;
        const scroll = {top: elements.sourceCodeWrap.scrollTop, left: elements.sourceCodeWrap.scrollLeft};
        const focused = elements.sourceCode.contains(document.activeElement)
          ? {line: document.activeElement.closest('.source-line')?.dataset.line, gutter: document.activeElement.classList.contains('source-gutter')} : null;
        const mappingContext = sameDocument ? previous.mappingContext : view.lineMap ? null : sourceWindowMapping(view.mapOriginal ?? '', view.active ?? '', view.derived, view.formatted);
        const mappedLines = mappingContext?.(window.rows);
        // Another page of the same view keeps the match Find is on.
        if (previous?.identity !== identity || previous.representation !== representation) {
          state.sourceSearchIndex = 0;
          state.sourcePagedFind = state.sourcePagedReveal = null;
        }
        state.sourceEditorView = {identity, representation, content, mapping, formatting, index, window, view, mappingContext, highlighter, colored,
          search: sameDocument ? previous.search : null};
        const lineMap = view.lineMap;
        const colors = colored ? highlighter.rows(window.rows) : null;
        // Checkpoints extend in small steps between tasks; the mounted rows recolor
        // in place once they reach the window, so the rows are built once.
        if (!highlighter.done() && !highlighter.pumping) {
          highlighter.pumping = true;
          const pump = () => {
            const editor = state.sourceEditorView;
            if (editor?.highlighter !== highlighter || editor.identity !== sourceIdentity(selectedSource())) {highlighter.pumping = false; return;}
            highlighter.advance(SOURCE_COLOR_SLICE_UNITS);
            if (!editor.colored && highlighter.ready(editor.window.rows)) {
              if (!recolorSourceWindow(editor)) renderSourceContent(selectedSource(), editor.view, {line: editor.window.line, column: editor.window.column, search: false});
              if (elements.sourceSearch.value) applySourceSearch(false, 0, {reveal: false});
            }
            if (highlighter.done()) highlighter.pumping = false; else setTimeout(pump, 0);
          };
          setTimeout(pump, 0);
        }

        // The line numbers that lead somewhere, one of them in the Tab order.
        const gutters = state.sourceEditorView.gutters = [];
        const nodes = window.rows.map((excerpt, rowIndex) => {
          const {text: line, line: index} = excerpt;
          const mapped = lineMap ? lineMap[index] ?? null : mappedLines?.[rowIndex] ?? null;
          const mappedLine = mapped?.originalLine ?? null;
          const row = document.createElement('span');
          row.className = index === window.line ? 'source-line current-line' : 'source-line';
          row.dataset.line = String(index + 1);
          row.dataset.localLine = String(index);
          row.dataset.columnStart = String(excerpt.columnStart);
          const gutter = document.createElement('button');
          gutter.type = 'button';
          gutter.className = 'source-gutter';
          gutter.textContent = String(index + 1);
          gutter.disabled = mappedLine === null;
          gutter.setAttribute('aria-label', mappedLine === null ? 'Retained source line' : `Show original source at line ${mappedLine + 1}`);
          gutter.title = mappedLine === null ? 'Retained source line' : `Original ${mappedLine + 1}:${(mapped?.originalColumn ?? 0) + 1} · show the original source`;
          gutter.addEventListener('click', event => {
            event.stopPropagation();
            if (!view.wasm && mappedLine !== null) revealOriginalLine(source, mappedLine, mapped?.originalColumn ?? 0);
          });
          if (view.wasm) {
            const offset = view.wasm.row(index)?.byte_offset;
            gutter.textContent = offset == null ? '' : offset.toString(16).padStart(6, '0');
            gutter.disabled = offset == null;
            gutter.setAttribute('aria-label', offset == null ? 'Inspection notice' : `Show original bytes at offset ${offset}`);
            gutter.title = offset == null ? '' : `Original byte offset ${offset} (0x${offset.toString(16)})`;
            gutter.addEventListener('click', () => {
              if (offset == null) return;
              // Hex shows the byte once its bytes are read, as the Map places one.
              state.sourceWasm = false;
              state.sourceReveal = {identity: sourceIdentity(source), byte: offset};
              renderSources();
            });
          }
          gutter.setAttribute('tabindex', '-1');
          if (!gutter.disabled) gutters.push({gutter, line: index});
          const text = document.createElement('span');
          text.className = 'source-text';
          appendSourceSyntax(text, colors ? colors.rows[rowIndex] : line ? [{type: 'plain', text: line}] : []);
          const displayed = document.createElement('span'); displayed.className = 'source-excerpt';
          if (excerpt.columnStart) displayed.append(textElement('span', 'source-excerpt-notice', `⟪ columns 1–${excerpt.columnStart} omitted ⟫ `));
          displayed.append(text);
          if (excerpt.columnEnd < excerpt.fullLength) displayed.append(textElement('span', 'source-excerpt-notice', ` ⟪ columns ${excerpt.columnEnd + 1}–${excerpt.fullLength} omitted; use Find or Go to column ⟫`));
          row.append(gutter, displayed);
          if (view.wasm && typeof RebWasmFunctionNames !== 'undefined') RebWasmFunctionNames.decorateInspectRow(row, view.wasm.row(index), source.sha256);
          return row;
        });
        elements.sourceCode.replaceChildren(...nodes);
        setSourceGutterStop(window.line);
        elements.sourceCodeWrap.dataset.gutterDigits = String(Math.max(5, String(index.lineCount).length));
        renderSourceLanguage(view, highlighter, colors);
        elements.sourceCode.hidden = false;
        elements.sourceCodeEmpty.hidden = true;
        renderSourceWindowControls();
        if (sameOwner) {
          elements.sourceCodeWrap.scrollTop = scroll.top;
          elements.sourceCodeWrap.scrollLeft = scroll.left;
          const row = [...elements.sourceCode.children].find(value => value.dataset.line === focused?.line);
          const focusTarget = focused?.gutter ? row?.querySelector('.source-gutter') : row;
          if (focusTarget && focused.gutter) setSourceGutterStop(Number(row.dataset.localLine));
          else if (focusTarget) focusTarget.tabIndex = -1;
          focusTarget?.focus({preventScroll: true});
          const coverageChanged = previous.view.searchCoverage !== view.searchCoverage || previous.view.searchIncomplete !== view.searchIncomplete;
          if (coverageChanged && target.search !== false) applySourceSearch(false, 0, {reveal: false});
        } else {
          elements.sourceCodeWrap.scrollTop = 0;
          elements.sourceCodeWrap.scrollLeft = 0;
          revealPagedLine();
          const find = state.sourcePagedFind;
          if (find?.identity === identity && page && view.pageLoadingLine == null) {
            state.sourcePagedFind = null;
            if (elements.sourceSearch.value === find.query) { state.sourceSearchIndex = find.index ?? 0; applySourceSearch(false, 0); }
          } else if (target.search !== false) applySourceSearch(false, 0, {reveal: false});
        }
      }

      // Why the whitespace layout is used is stated in #source-limit-notice; the label stays short.
      function renderSourceLanguage(view, highlighter, colors) {
        const layout = view.formatPending ? ' · formatting…' : view.formatError ? ` · ${view.formatError}`
          : view.formatted ? ` · ${view.formatted.engine === 'oxc' ? 'Oxc layout' : 'whitespace layout'}` : '';
        elements.sourceLanguage.textContent = view.wasm ? 'WASM disassembly · byte offsets'
          : `${sourceSyntaxLabel(highlighter.language)}${!colors ? ' · coloring…' : colors.truncated ? ' · color limit reached' : ''}${layout}`;
        elements.sourceLanguage.title = `${elements.sourceLanguage.textContent}${view.formatted?.engine !== 'oxc' && view.formatNotice ? `: ${view.formatNotice}` : ''}`;
      }

      // Colors the mounted rows once the lexer reaches them. Only each row's text
      // is replaced, so focus, the caret line, match bands and scroll stay. False
      // when the mounted rows are not this window's, which then needs a render.
      function recolorSourceWindow(editor) {
        const rows = editor.window.rows, texts = elements.sourceCode.querySelectorAll(':scope > .source-line > .source-excerpt > .source-text');
        if (texts.length !== rows.length || texts[0]?.closest('.source-line').dataset.localLine !== String(rows[0]?.line)) return false;
        const colors = editor.highlighter.rows(rows);
        if (!colors) return false;
        rows.forEach((excerpt, index) => {
          texts[index].replaceChildren();
          appendSourceSyntax(texts[index], colors.rows[index]);
        });
        editor.colored = true;
        renderSourceLanguage(editor.view, editor.highlighter, colors);
        return true;
      }

      function renderSources() {
        const source = selectedSource();
        if (typeof sourceGraphPanel !== 'undefined') sourceGraphPanel.sync(source);
        if (typeof wasmRunDialog !== 'undefined' && wasmRunDialog) wasmRunDialog.sync(source);
        if (typeof sourceReadablePanel !== 'undefined' && sourceReadablePanel) sourceReadablePanel.sync(source);
        if (typeof wasmDiffPanel !== 'undefined' && wasmDiffPanel) wasmDiffPanel.sync(source);
        sourceFactsPanel.sync(source);
        syncInvestigationRange(source);
        const view = sourcePreviewLoaded(source) ? sourceDisplayView(source) : null;
        renderSourcePane();
        elements.sourceTree.setAttribute('aria-labelledby', `source-tab-${state.sourceCollection}`);
        renderSourceHealth();
        renderSourceTree();
        renderSourceTabs();
        renderSourceFacts(source);
        elements.sourceLocation.textContent = source?.url || (source ? sourceDisplayName(source) : 'Select a source');
        elements.sourceLocation.title = source ? `${source.url || sourceDisplayName(source)} · artifact ${source.artifact_id}` : '';
        syncSourceDisplayControls(source, view);
        const place = sourcePlaceToKeep(source, view);
        renderSourceContent(source, view);
        if (place) showSourcePlace(place);
        if (typeof entropyMap !== 'undefined') entropyMap.sync();
        if (typeof wasmIdentification !== 'undefined' && wasmIdentification) wasmIdentification.sync();
        if (!investigationPassiveSource && state.sourceDeobfuscated && source?.kind === 'javascript' && !document.querySelector('#screen-sources').hidden) loadDeobfuscation(source);
        renderDeobfuscationReport(source);
        const reveal = state.sourceReveal;
        if (reveal && sourcePreviewLoaded(source) && reveal.identity === sourceIdentity(source) && reveal.byte !== undefined) {
          // A module byte (the Flow CFG's function start), placed as the entropy
          // map places one; why it cannot be shown is said in the status bar.
          // A function Graph just drew shows beside it, and Graph keeps the focus.
          state.sourceReveal = null;
          const problem = reveal.beside ? revealGraphByteOffset(reveal.byte, {focus: false}) : revealSourceByteOffset(source, reveal.byte, () => { if (typeof entropyMap !== 'undefined') entropyMap.close(); });
          if (problem) elements.sourcePosition.textContent = problem;
        } else if (reveal && sourcePreviewLoaded(source) && reveal.identity === sourceIdentity(source)) {
          state.sourceReveal = null;
          revealOriginalLine(source, reveal.line, reveal.column);
          if (reveal.length && markSourceMatch(reveal.line, reveal.column, reveal.length)) {
            elements.sourcePosition.textContent = `Line ${reveal.line + 1}, Column ${reveal.column + 1} · match from Search all files`;
          }
        }
        resumeInvestigationReturn();
        // After the editor holds this source's text, so Track calls reflects it.
        if (typeof invocationSitesPanel !== 'undefined') invocationSitesPanel.render();
      }

      // The navigator shows the file tree or Search all files; one tab each.
      function renderSourcePane() {
        const search = state.sourcePane === 'search';
        elements.sourceTree.hidden = search;
        document.querySelector('#source-tree-tools').hidden = search;
        document.querySelector('#source-search-all-panel').hidden = !search;
        document.querySelectorAll('.source-side-tab').forEach(tab => {
          const selected = search ? tab.id === 'source-tab-search' : tab.dataset.sourceCollection === state.sourceCollection;
          tab.setAttribute('aria-selected', String(selected));
          tab.tabIndex = selected ? 0 : -1;
        });
      }

      // What Inspect decoded, stated beside the code so it is never mistaken for
      // captured text, and outside the listing, so every line of the listing is
      // one row. Other views show every byte and need no notice.
      function sourceLimitText(source, view) {
        if (!view?.wasm) return '';
        const inspection = wasmInspection.state(source), summary = inspection?.summary;
        if (!summary) return '';
        const counts = `${summary.status === 'partial' ? 'Partial' : 'Decoded'} · ${summary.sections.toLocaleString()} sections · ${summary.imported_functions.toLocaleString()} imported · ${summary.defined_functions.toLocaleString()} defined · ${summary.instructions.toLocaleString()} instructions · ${inspection.totalRows.toLocaleString()} rows`;
        return [`Static inspection; the module is never executed. ${counts}.`, ...summary.omissions, inspection.pageError ? `A page failed to load: ${inspection.pageError}` : ''].filter(Boolean).join(' ');
      }

      // True while the editor shows text static cleanup changed. A cleanup that
      // changed nothing shows the captured text, byte for byte.
      function sourceRewritten(view) {
        return Boolean(view?.derived) && view.active !== view.mapOriginal;
      }

      // The size and digest beside the code are those of the text on screen: the
      // cleaned text's own in the rewritten view, the captured artifact's
      // otherwise. The map draws the captured bytes, whatever the editor holds.
      function syncSourceDigest(source, view) {
        const mapped = typeof entropyMap !== 'undefined' && entropyMap.isOpen();
        const rewritten = !mapped && sourceRewritten(view), cleaned = rewritten ? source.deobfuscation.sourceInspection : null;
        const captured = source?.sha256 ? `sha256 ${source.sha256}` : '';
        elements.sourceSize.textContent = !source ? '0 bytes' : rewritten ? cleaned ? formatByteSize(cleaned.derivedBytes) : '' : formatByteSize(source.byte_size);
        elements.sourceSize.title = rewritten ? `Size of the rewritten text; the captured file is ${formatByteSize(source.byte_size)}` : '';
        elements.sourceHash.textContent = rewritten ? cleaned ? `rewritten sha256 ${cleaned.derivedSha256}` : '' : captured;
        elements.sourceHash.title = rewritten ? `Digest of the rewritten text. Captured ${captured}` : captured;
        elements.sourceViewKind.classList.toggle('rewritten', rewritten);
      }

      function syncSourceDisplayControls(source, view) {
        const rewritten = sourceRewritten(view);
        // The full-width row above the code states the viewer's limits, that the
        // code is a rewrite rather than the capture, and why a pretty-printed
        // view uses the whitespace layout instead of Oxc's (such as a parse failure).
        const fallback = view?.formatted && view.formatted.engine !== 'oxc' && view.formatNotice && !state.sourceDeobfuscated
          ? `Pretty-printed with the whitespace layout because ${view.formatNotice}.` : '';
        const limit = [sourceLimitText(source, view), rewritten ? 'Rewritten by static cleanup, not the captured code. Original positions map back to the captured bytes.' : '', fallback].filter(Boolean).join(' ');
        if (elements.sourceLimitNotice) {
          elements.sourceLimitNotice.textContent = limit; elements.sourceLimitNotice.hidden = !limit;
          // The Inspect summary describes rows; Graph and Readable give its space to their own view.
          elements.sourceLimitNotice.dataset.kind = view?.wasm ? 'inspection' : rewritten ? 'rewritten' : 'layout';
        }
        // The status bar names the evidence state; the full provenance is its tooltip.
        const label = sourceViewLabel(source, view);
        elements.sourceViewKind.textContent = (state.sourceWasm && source?.kind === 'wasm') || !sourcePreviewLoaded(source) ? label
          : `${rewritten ? 'Rewritten' : 'Original'}${source.contentLossy ? ' · lossy' : ''}${source.contentLoneSurrogates ? ' · lone surrogates as U+FFFD' : ''}`;
        elements.sourceViewKind.title = [label, sourceLoneSurrogateNote(source?.contentLoneSurrogates ?? 0)].filter(Boolean).join(' · ');
        syncSourceDigest(source, view);
        elements.sourceWasm.hidden = source?.kind !== 'wasm' || source?.source_type !== 'artifact';
        elements.sourceWasm.setAttribute('aria-pressed', String(state.sourceWasm));
        elements.sourceWasm.setAttribute('aria-label', state.sourceWasm ? 'Show original WASM hex' : 'Inspect WebAssembly module');
        elements.sourceWasm.textContent = state.sourceWasm ? 'Hex' : 'Inspect';
        elements.sourceCode.classList.toggle('wasm-inspection', Boolean(view?.wasm));
        elements.sourcePretty.disabled = !source?.content || !sourcePrettySupported(source);
        elements.sourcePretty.setAttribute('aria-pressed', String(state.sourceFormatted));
        elements.sourcePretty.setAttribute('aria-label', state.sourceFormatted ? 'Show original source' : 'Pretty print source');
        // The label is its own span, so a narrow status bar can show only "{ }".
        const prettyLabel = !state.sourceFormatted ? '' : view?.formatPending ? 'Formatting…'
          : view?.formatError ? 'Pretty print unavailable' : 'Pretty-printed · Show original';
        if (elements.sourcePretty.textContent !== `{ }${prettyLabel ? ` ${prettyLabel}` : ''}`) {
          const label = document.createElement('span');
          label.className = 'source-pretty-label';
          label.textContent = ` ${prettyLabel}`;
          elements.sourcePretty.replaceChildren('{ }', ...(prettyLabel ? [label] : []));
        }
        elements.sourcePretty.title = !state.sourceFormatted ? `Pretty print ${sourceSyntaxLabel(sourceSyntaxLanguage(source))}`
          : view?.formatError ?? (rewritten ? 'A display layout of the rewritten code. Show the source as captured.' : 'A display layout; the evidence is unchanged. Show the source as captured.');
        elements.sourceDeob.disabled = source?.kind !== 'javascript' || !source.content;
        elements.sourceDeob.setAttribute('aria-pressed', String(state.sourceDeobfuscated));
        elements.sourceDeob.setAttribute('aria-label', state.sourceDeobfuscated ? 'Show original evidence' : 'Run local static cleanup');
        elements.sourceDeob.title = state.sourceDeobfuscated ? 'Show original evidence' : 'Run local static cleanup';
        elements.sourceDeob.textContent = state.sourceDeobfuscated ? 'Original' : 'Static cleanup';

      }

      function sourceViewLabel(source, view = null) {
        if (source && !sourcePreviewLoaded(source) && source.loadError) return 'Preview unavailable';
        if (source && !sourcePreviewLoaded(source) && source.loading) return 'Preview loading';
        if (state.sourceWasm && source?.kind === 'wasm' && source.source_type === 'artifact') {
          const inspection = wasmInspection.state(source);
          return inspection?.status === 'ready' ? `${inspection.summary.status === 'partial' ? 'Partial' : 'Static'} inspection · original byte offsets`
            : inspection?.status === 'error' ? 'Inspection failed · original bytes preserved' : inspection?.status === 'cancelled' ? 'Inspection cancelled · original bytes preserved'
              : inspection?.status === 'loading' ? 'Inspection pending' : 'Inspection preview released';
        }
        view ??= sourcePreviewLoaded(source) ? sourceDisplayView(source) : null;
        const original = sourceFactsPanel.original(source) !== undefined ? 'Verified original evidence'
          : `Original evidence preview${source?.contentLossy ? ' · lossy UTF-8 display' : ''}${source?.contentLoneSurrogates ? ` · ${sourceLoneSurrogateNote(source.contentLoneSurrogates)}` : ''}`;
        if (view?.formatError) return `${original} · ${view.formatError}`;
        if (view?.formatPending) return `${original} · formatting…`;
        if (view?.formatNotice && !state.sourceDeobfuscated) return `Pretty printed ${original.toLowerCase()} · whitespace layout · ${view.formatNotice}`;
        if (state.sourceDeobfuscated && sourceDerivedView(source)) {
          const status = state.deobfuscationRequests.get(deobfuscationKey(source))?.status;
          const text = sourceRewritten(view) ? 'Rewritten by static cleanup, not the captured code' : 'Static cleanup found nothing to rewrite; this is the captured text';
          return `${text}${state.sourceFormatted ? ' · pretty printed' : ''} · mapped to original source${status === 'error' ? ' · last successful analysis' : status === 'loading' ? ' · reanalyzing' : status === 'cancelled' ? ' · analysis cancelled' : ''}`;
        }
        if (!state.sourceDeobfuscated || !source) {
          return state.sourceFormatted && source ? `Pretty printed ${original.toLowerCase()} · ${view?.formatted?.engine === 'oxc' ? 'Oxc layout · ' : ''}mapped to original source` : original;
        }
        const request = state.deobfuscationRequests.get(deobfuscationKey(source));
        const prefix = state.sourceFormatted ? `Pretty printed ${original.toLowerCase()}` : original;
        return `${prefix} · ${request?.status === 'error' ? 'analysis failed' : request?.status === 'cancelled' ? 'analysis cancelled' : 'analysis pending'}`;
      }

      function sourceDerivedView(source) {
        return source?.deobfuscation?.representation ?? null;
      }

      // Only the original view's coordinates are artifact coordinates; pretty
      // printed, derived and Wasm views would name a different character.
      function invocationSitePositionProblem() {
        const source = selectedSource(), editor = state.sourceEditorView;
        if (source?.source_type !== 'artifact' || source.kind !== 'javascript') return 'Open one captured JavaScript artifact to track a function in it.';
        if (state.sourceWasm || state.sourceDeobfuscated || state.sourceFormatted) return 'Switch to the original source view to track a function at a position.';
        if (!editor || editor.identity !== sourceIdentity(source) || typeof editor.view?.original !== 'string') return 'Open the source text first.';
        return '';
      }

      // The caret or selection start in the source text, else the last line
      // and column Sources moved to with Go, Find or a link.
      function invocationSitePosition() {
        const problem = invocationSitePositionProblem();
        if (problem) return {error: problem};
        const editor = state.sourceEditorView;
        let {line, column} = editor.window;
        const selection = globalThis.getSelection?.();
        const anchor = selection?.rangeCount ? selection.getRangeAt(0) : null;
        const container = anchor?.startContainer?.nodeType === 1 ? anchor.startContainer : anchor?.startContainer?.parentElement;
        const text = container?.closest?.('.source-text');
        if (text && elements.sourceCode.contains(text)) {
          const prefix = document.createRange();
          prefix.setStart(text, 0);
          prefix.setEnd(anchor.startContainer, anchor.startOffset);
          const row = text.closest('.source-line');
          line = Number(row.dataset.localLine);
          column = Number(row.dataset.columnStart ?? 0) + prefix.toString().length;
        }
        const start = sourceDocumentOffset(editor.index, line);
        const original = editor.view.original;
        const byteOffset = start === null ? null : invocationSiteByteOffset(original, start + column, original.length);
        if (byteOffset === null) return {error: 'The current position is not a character of the retained source text.'};
        return {byteOffset, line, column};
      }

      function showInvocationSites() {
        if (document.querySelector('#screen-sources').hidden) showScreen('sources');
        state.sourceSidebarOpen = true;
        renderSourceSidebar();
        const details = document.querySelector('#invocation-sites-details');
        details.open = true;
        details.scrollIntoView?.({block: 'nearest'});
      }

      function revealOriginalLine(target, line, column) {
        // A caller may hold the source as it was before its text loaded; the
        // controls below follow the source as it is now.
        const source = selectedSource();
        if (sourceIdentity(source) !== sourceIdentity(target)) return;
        state.sourcePlace = null;
        state.sourceDeobfuscated = false;
        state.sourceFormatted = false;
        const view = sourceDisplayView(source);
        renderSourceContent(source, view, {line, column: column ?? 0, search: false});
        syncSourceDisplayControls(source, view);
        renderDeobfuscationReport(source);
        applySourceSearch(false, 0, {reveal: false});
        const row = [...elements.sourceCode.querySelectorAll('.source-line')].find(candidate => Number(candidate.dataset.line) === line + 1);
        if (row) {
          revealSourceColumn(row, column ?? 0, true);
          elements.sourcePosition.textContent = `Original line ${line + 1}, Column ${(column ?? 0) + 1}`;
        } else {
          elements.sourcePosition.textContent = `Original line ${line + 1} is outside the displayed preview. Facts can read verified original-byte ranges.`;
        }
      }

      // Marks a match on its displayed original line as the current match, the
      // same highlight Find and Facts ranges use. Columns outside the displayed
      // excerpt are not marked. `rest` holds the parts of a match on later rows.
      function markSourceMatch(line, column, length, rest = []) {
        const row = elements.sourceCode.querySelector(`[data-line="${line + 1}"]`);
        const text = row?.querySelector('.source-text');
        const displayColumn = column - Number(row?.dataset.columnStart ?? 0);
        if (!text || displayColumn < 0 || displayColumn >= text.textContent.length) return false;
        const range = sourceOccurrenceRange(text, {column: displayColumn, length: Math.min(length, text.textContent.length - displayColumn)});
        if (!range) return false;
        if (globalThis.Highlight && globalThis.CSS?.highlights) {
          const later = rest.map(part => {
            const next = elements.sourceCode.querySelector(`[data-line="${part.line + 1}"] .source-text`);
            return next && sourceOccurrenceRange(next, part);
          }).filter(Boolean);
          CSS.highlights.set('source-search-match', new Highlight(range, ...later));
        }
        return true;
      }

      function revealSourceFactRange(source, range, position) {
        if (sourceFactsIdentity(selectedSource()) !== sourceFactsIdentity(source)) return;
        // This uses separately hash-verified, strict UTF-8 original bytes, never
        // a lossy preview or derived text.
        if (getComputedStyle(elements.sourceSidebar).position === 'absolute') {
          state.sourceSidebarOpen = false;
          renderSourceSidebar();
        }
        revealOriginalLine(source, position.line, position.column);
        const row = elements.sourceCode.querySelector(`[data-line="${position.line + 1}"]`);
        if (!row) throw new Error('This original range is outside the current source view.');
        const text = row.querySelector('.source-text');
        const displayColumn = position.column - Number(row.dataset.columnStart ?? 0);
        const highlight = sourceOccurrenceRange(text, {column: displayColumn,
          length: Math.min(position.length, text.textContent.length - displayColumn)});
        if (highlight && globalThis.Highlight && globalThis.CSS?.highlights) CSS.highlights.set('source-search-match', new Highlight(highlight));
        rememberInvestigationRange(source, range);
        elements.sourcePosition.textContent = `Original UTF-8 bytes [${range.start}, ${range.end}) · Line ${position.line + 1}, Column ${position.column + 1}${position.multiline ? ' · range continues on following lines' : ''}${position.length > text.textContent.length - displayColumn ? ' · highlight limited to displayed columns' : ''}`;
        if (highlight) revealSourceBounds(highlight.getBoundingClientRect());
      }
