// Loading a source: the artifact read with its progress and Cancel, the first
// Inspect page, selecting and closing files, Quick Open, the sidebar and the
// artifact catalog refresh. Declarations only: loading it uses nothing that
// app.js or a later script defines.

      // Bytes read so far and Cancel. Reading has no deadline. A progress
      // update (create: false) rewrites only the line of a panel already shown,
      // so focus stays on Cancel and no other view's panel is replaced.
      function renderSourceLoading(source, {create = true} = {}) {
        const identity = sourceIdentity(source), read = source.loadedBytes ?? 0;
        const text = read < source.byte_size ? `Reading the immutable artifact bytes… ${formatByteSize(read)} of ${formatByteSize(source.byte_size)}`
          : `Verifying ${formatByteSize(source.byte_size)} against the recorded SHA-256…`;
        const shown = elements.sourceCodeEmpty?.querySelector(':scope > .source-loading');
        if (shown?.dataset.identity === identity) {shown.querySelector('p').textContent = text; return;}
        if (!create) return;
        const panel = document.createElement('div');
        panel.className = 'source-loading';
        panel.dataset.identity = identity;
        panel.setAttribute('role', 'status');
        const cancel = textElement('button', 'secondary-button', 'Cancel');
        cancel.type = 'button';
        cancel.addEventListener('click', cancelSourcePreview.bind(null, sourceReference(source)));
        panel.append(textElement('p', '', text), cancel);
        elements.sourceCodeEmpty.replaceChildren(panel);
      }

      // Stops a read; Retry source reads the bytes again.
      function cancelSourcePreview(source) {
        const identity = sourceIdentity(source);
        const artifact = state.artifacts.find(value => sourceIdentity(value) === identity);
        if (!artifact?.loading || !artifact.controller) return;
        const focused = Boolean(elements.sourceCodeEmpty?.contains(document.activeElement));
        artifact.controller.abort();
        delete artifact.controller;
        artifact.loading = false;
        artifact.loadError = 'Reading was cancelled. The stored artifact is unchanged.';
        if (sourceIdentity(selectedSource()) !== identity) return;
        renderSources();
        if (focused) elements.sourceCodeEmpty.querySelector('button')?.focus();
      }

      async function loadArtifactContent(artifact, {retry = false, canvasOwner = null} = {}) {
        if (artifact?.kind === 'canvas_data_url' && (!canvasOwner ||
            state.canvasPreviewOwners?.get(sourceIdentity(artifact)) !== canvasOwner || !canvasGalleryVisible() || state.artifactReceiverError)) return;
        // Request content, header blocks, cookie lists, stacks and WebSocket logs are read only by their Traffic views.
        if (['request_body', 'request_target', 'request_headers', 'response_headers', 'cookie_list', 'stack', 'websocket_messages'].includes(artifact?.kind)) return;
        if (!sourceIsCurrent(artifact) || sourcePreviewLoaded(artifact) || artifact.loading || (artifact.loadError && !retry)) return;
        const identity = sourceIdentity(artifact);
        const controller = new AbortController();
        // Sources and canvas previews read every byte in one verified request
        // (the backend hashes the whole file for any range).
        const wanted = artifact.byte_size;
        artifact.loading = true; artifact.loadError = null; artifact.controller = controller; artifact.loadedBytes = 0;
        artifact.previewUsed = state.sourcePreviewSequence = (state.sourcePreviewSequence ?? 0) + 1;
        if (!canvasOwner) boundSourcePreviews(artifact);
        const current = () => sourceIsCurrent(artifact) && state.artifacts.includes(artifact) && artifact.controller === controller && !controller.signal.aborted &&
          (!canvasOwner || (state.canvasPreviewOwners?.get(identity) === canvasOwner && canvasGalleryVisible() && !state.artifactReceiverError));
        let painted = 0;
        const progress = bytes => {
          artifact.loadedBytes = bytes;
          if (canvasOwner) {
            if (canvasOwner.progress?.isConnected && current()) canvasOwner.progress.textContent = canvasPreviewProgress(artifact);
            return;
          }
          if ((bytes < wanted && Date.now() - painted < 100) || !current()) return;
          painted = Date.now();
          renderSourceLoading(artifact, {create: false});
        };
        if (!canvasOwner) renderSources();
        let responseCancellation = null;
        try {
          const response = await fetch(`/api/artifacts/${encodeURIComponent(artifact.artifact_id)}/content?limit=${Math.max(1, wanted)}`, {cache: 'no-store', signal: controller.signal});
          if (!current()) { responseCancellation = response.body?.cancel().catch(() => {}); return; }
          if (!response.ok) { responseCancellation = response.body?.cancel().catch(() => {}); throw new Error(`Artifact store returned ${response.status}`); }
          // Sources may retire without waiting for a producer's cleanup. Canvas
          // additionally owns a read credit until any body/reader cancellation
          // settles, including the bounded reader's abort and error paths.
          const ownedResponse = canvasOwner && response.body?.getReader ? {body: {getReader() {
            const reader = response.body.getReader();
            return {read: () => reader.read(), releaseLock: () => reader.releaseLock(), cancel: () => {
              responseCancellation = reader.cancel().catch(() => {});
              return responseCancellation;
            }};
          }}} : response;
          const buffer = await sourceFactsReadBytes(ownedResponse, wanted, controller.signal, progress);
          if (!current()) return;
          if (buffer.length !== wanted) throw new Error('The artifact byte size changed.');
          const total = response.headers.get('X-Artifact-Total-Bytes');
          if (total !== null && Number(total) !== artifact.byte_size) throw new Error('The artifact total byte size changed.');
          if (wanted === artifact.byte_size && globalThis.crypto?.subtle) {
            const hash = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', buffer)), byte => byte.toString(16).padStart(2, '0')).join('');
            if (!current()) return;
            if (hash !== artifact.sha256) throw new Error('The artifact bytes do not match the selected SHA-256.');
            artifact.contentVerified = true;
          }
          artifact.contentTruncated = artifact.byte_size > buffer.length;
          if (sourceHexArtifact(artifact)) {
            // Hex is only a view: its rows are formatted a page at a time from
            // these bytes. The immutable blob is untouched.
            artifact.hexBytes = buffer;
          } else {
            let content;
            // Lone surrogates are shown as U+FFFD, which keeps every offset, and
            // counted apart from other invalid bytes, which make the text lossy.
            const shown = sourceLoneSurrogates(buffer);
            artifact.contentLoneSurrogates = shown.count;
            try {content = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(shown.bytes); artifact.contentLossy = false;}
            catch {content = new TextDecoder('utf-8', {fatal: false, ignoreBOM: true}).decode(shown.bytes); artifact.contentLossy = true;}
            if (canvasOwner && (artifact.contentLossy || !canvasDataUrlPattern.test(content))) {
              throw new Error('The retained bytes do not pass the image data URL validator.');
            }
            if (canvasOwner) {
              const inspection = inspectCanvasPng(content);
              if (inspection.reason) canvasOwner.imageError = inspection.reason;
              else canvasOwner.imageInfo = inspection;
            }
            artifact.sourceTextLength = content.length;
            artifact.contentLongLine = !canvasOwner && sourceHasLongLine(content);
            artifact.content = content;
          }
          if (!canvasOwner) boundSourcePreviews();
          if (!canvasOwner && !state.sourceFormatted && sourceIdentity(selectedSource()) === identity) state.sourceFormatted = sourceFormatWanted(artifact);
        } catch (error) {
          if (current()) {
            if (canvasOwner) for (const field of ['content', 'sourceTextLength', 'contentVerified', 'contentLossy', 'contentLoneSurrogates', 'contentTruncated', 'contentLongLine']) delete artifact[field];
            artifact.loadError = `Artifact bytes are unavailable: ${String(error.message).slice(0, 1024)}`;
          }
        } finally {
          if (artifact.controller === controller) {artifact.loading = false; delete artifact.controller;}
          if (canvasOwner && responseCancellation) {
            // Expose the failure/retirement now, but do not refund its credit.
            try { if (canvasGalleryVisible()) renderFingerprintActivity(); }
            finally { await responseCancellation; }
          } else if (!canvasOwner && sourceIdentity(selectedSource()) === identity) renderSources();
        }
      }

      // Inspect is explicit: the first page indexes the whole module on the
      // backend, with no deadline. Later pages load as the editor moves. The
      // promise settles once the first page is shown or has failed.
      function loadWasmInspection(source, retry = false) {
        if (!source) return Promise.resolve();
        const loaded = wasmInspection.open(source, sourceWantedLine(source), retry);
        if (sourceIdentity(selectedSource()) === sourceIdentity(source)) renderSources();
        return loaded;
      }

      // The first page of an inspection, which indexes every section and body:
      // elapsed seconds and Cancel while it runs, Retry after it fails or stops.
      function renderWasmInspectionPending(source) {
        const inspection = wasmInspection.state(source);
        clearTimeout(state.wasmInspectionTicker);
        state.sourceEditorView = null;
        elements.sourceCode.replaceChildren();
        renderSourceWindowControls(null);
        if (elements.sourceSearchStatus) elements.sourceSearchStatus.textContent = 'Source text unavailable; nothing searched.';
        if (elements.sourcePosition) elements.sourcePosition.textContent = '';
        elements.sourceLanguage.textContent = 'WebAssembly';
        elements.sourceCode.hidden = true;
        elements.sourceCodeEmpty.hidden = false;
        const key = `${sourceIdentity(source)}|${inspection?.status ?? 'released'}`;
        if (inspection?.status === 'loading') {
          const seconds = Math.floor((Date.now() - inspection.started) / 1000);
          const message = `Indexing every section and function body of this module… ${seconds} s. Nothing is executed; Cancel stops the backend decode.`;
          const shown = elements.sourceCodeEmpty.querySelector('.wasm-inspection-pending');
          // The message updates in place, so focus stays on Cancel.
          if (shown?.dataset.key === key) shown.querySelector('p').textContent = message;
          else {
            const panel = document.createElement('div');
            panel.className = 'wasm-inspection-pending';
            panel.dataset.key = key;
            panel.setAttribute('role', 'status');
            const cancel = textElement('button', 'secondary-button', 'Cancel');
            cancel.type = 'button';
            cancel.addEventListener('click', () => wasmInspection.cancel(source));
            panel.append(textElement('p', '', message), cancel);
            elements.sourceCodeEmpty.replaceChildren(panel);
          }
          state.wasmInspectionTicker = setTimeout(() => {
            if (sourceIdentity(selectedSource()) === sourceIdentity(source) && state.sourceWasm && wasmInspection.state(source)?.status === 'loading') renderWasmInspectionPending(source);
          }, 1000);
          return;
        }
        const message = inspection?.error ?? 'This inspection was released to keep Sources memory bounded. Inspect the immutable module again.';
        const retry = textElement('button', 'secondary-button', 'Retry inspection');
        retry.type = 'button';
        retry.addEventListener('click', loadWasmInspection.bind(null, sourceReference(source), true));
        const panel = document.createElement('div');
        panel.className = 'wasm-inspection-error';
        panel.setAttribute('role', 'alert');
        panel.append(textElement('p', '', message), retry);
        elements.sourceCodeEmpty.replaceChildren(panel);
      }

      // Same exact tuple as investigation-navigation v1. Kept here so a
      // standalone Evidence pivot can verify the receiving selection boundary.
      function sourceArtifactIdentityMatches(source, identity) {
        return identity?.type === 'captured-artifact' && identity.session !== '0' && identity.artifact !== '0' && identity.session === source?.session_id &&
          identity.artifact === source?.artifact_id && identity.sha256 === source?.sha256 &&
          /^[0-9a-f]{64}$/.test(identity.sha256) && Number.isSafeInteger(identity.bytes) &&
          identity.bytes >= 0 && identity.bytes === source?.byte_size;
      }

      // An explicit { } choice for this artifact wins; otherwise a minified file opens pretty-printed.
      function sourceFormatWanted(source) {
        if (!source) return false;
        return state.sourceFormatChoices?.get(sourceIdentity(source)) ?? Boolean(source.contentLongLine && sourcePrettyByDefault(source));
      }

      function selectArtifact(artifactId, line = null, {identity: expectedIdentity = null, passive = false, column = 0, length = 0} = {}) {
        const matches = state.artifacts.filter(candidate => candidate.artifact_id === artifactId);
        if (matches.length !== 1 || (expectedIdentity && !sourceArtifactIdentityMatches(matches[0], expectedIdentity))) {
          state.sourceNoticeKind = 'warning';
          state.sourceNotice = 'This exact artifact is missing, changed or ambiguous across retained sessions. No source was opened.';
          renderSourceHealth();
          return false;
        }
        const artifact = matches[0];
        if (!isSourceArtifact(artifact)) {
          state.sourceNoticeKind = 'warning';
          state.sourceNotice = artifact.kind !== 'canvas_data_url'
            ? `${{request_body: 'Request bodies are', request_target: 'Full request targets are', cookie_list: 'Cookie lists are', websocket_messages: 'WebSocket messages are'}[artifact.kind] ?? 'Header blocks are'} shown with their request in Traffic. No source was opened.`
            : 'Canvas images are shown in Fingerprinting. No source was opened.';
          renderSourceHealth();
          return false;
        }
        investigationPassiveSource = passive;
        state.sourceNotice = null;
        const identity = sourceIdentity(artifact);
        retireSourceAnalysis(identity);
        investigationBeforeSelection();
        sourceFactsPanel.cancel();
        state.selectedArtifactId = artifactId;
        state.sourceDeobfuscated = false;
        state.sourceFormatted = sourceFormatWanted(artifact);
        state.sourceWasm = false;
        if (!state.openArtifactIds.includes(artifactId)) state.openArtifactIds.push(artifactId);
        // A requested location is revealed by renderSources once these bytes
        // display, whether they are already loaded, loading or still to fetch.
        state.sourceReveal = line === null ? null : {identity, line, column, length};
        renderSources();
        loadArtifactContent(artifact);
        return true;
      }

      // A function from the module comparison opens in Graph on its own
      // module; Back returns to the comparison's module.
      function openWasmFunction(artifactId, functionIndex) {
        if (investigationScreen() === 'sources') investigationNavigation?.record();
        // A function of the module already open keeps the selection, so the
        // table is closed here rather than by the selection change.
        if (typeof wasmDiffPanel !== 'undefined' && wasmDiffPanel) wasmDiffPanel.close();
        if (selectArtifact(artifactId, null, {passive: true}) === false) return false;
        if (investigationScreen() !== 'sources') showScreen('sources');
        if (typeof sourceGraphPanel === 'undefined' || !sourceGraphPanel.openFunction(functionIndex)) return false;
        // The table that held focus is closed.
        sourceGraphPanel.focus();
        return true;
      }

      function closeSource(source) {
        if (!sourceIsCurrent(source)) return;
        releaseSourcePreview(source);
        const closedIndex = state.openArtifactIds.indexOf(source.artifact_id);
        state.openArtifactIds = state.openArtifactIds.filter(id => id !== source.artifact_id);
        if (state.selectedArtifactId === source.artifact_id) {
          state.selectedArtifactId = state.openArtifactIds[Math.max(0, closedIndex - 1)] ?? null;
        }
        state.sourceDeobfuscated = false;
        state.sourceFormatted = sourceFormatWanted(selectedSource());
        state.sourceWasm = false;
        renderSources();
        const selected = selectedSource();

        if (selected?.source_type === 'artifact') loadArtifactContent(state.artifacts.find(value => sourceIdentity(value) === sourceIdentity(selected)));
      }

      function renderQuickOpen() {
        const needle = elements.quickOpenInput.value.trim().toLowerCase();
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const matches = capturedSources().map(sourceReference).map(source => ({source, researcher: names?.nameFor('artifact', source) ?? ''})).filter(({source, researcher}) =>
          !needle || `${researcher} ${sourceDisplayName(source)} ${source.url} ${source.artifact_id}`.toLowerCase().includes(needle)
        );
        // The catalog can hold 100,000 sources; the list shows the first 200.
        const rows = matches.slice(0, 200).map(({source, researcher}, index) => {
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'quick-open-row';
          row.id = `quick-open-row-${index}`;
          row.setAttribute('role', 'option');
          // Focus stays in the field; the arrow keys choose a row there.
          row.tabIndex = -1;
          const name = document.createElement('span');
          if (researcher) name.append(textElement('span', 'researcher-name', researcher), ' ');
          name.append(sourceDisplayName(source));
          const path = document.createElement('small'); path.textContent = `${source.url || '(anonymous)'} · artifact ${source.artifact_id}`;
          row.title = `${source.url || sourceDisplayName(source)} · artifact ${source.artifact_id}`;
          row.append(name, path);
          row.addEventListener('click', () => {
            closeQuickOpen();
            selectArtifact(source.artifact_id);
          });
          return row;
        });
        const more = matches.length - rows.length;
        const note = !matches.length ? needle ? 'No file matches this name, URL or artifact ID.' : 'No source files captured yet.'
          : more ? `${more.toLocaleString()} more ${more === 1 ? 'file matches' : 'files match'}. Type more of the name or URL.` : '';
        elements.quickOpenResults.replaceChildren(...rows, ...(note ? [textElement('p', 'quick-open-more', note)] : []));
        selectQuickOpenRow(0);
      }

      function selectQuickOpenRow(index) {
        const rows = [...elements.quickOpenResults.querySelectorAll('.quick-open-row')], selected = rows[Math.max(0, Math.min(rows.length - 1, index))] ?? null;
        for (const row of rows) row.setAttribute('aria-selected', String(row === selected));
        if (selected) elements.quickOpenInput.setAttribute('aria-activedescendant', selected.id);
        else elements.quickOpenInput.removeAttribute('aria-activedescendant');
        selected?.scrollIntoView?.({block: 'nearest'});
      }

      function openQuickOpen() {
        elements.quickOpen.hidden = false;
        document.querySelector('#source-quick-open').setAttribute('aria-expanded', 'true');
        elements.quickOpenInput.value = '';
        renderQuickOpen();
        elements.quickOpenInput.focus();
      }

      function closeQuickOpen({returnFocus = false} = {}) {
        if (elements.quickOpen.hidden) return;
        const button = document.querySelector('#source-quick-open');
        elements.quickOpen.hidden = true;
        button.setAttribute('aria-expanded', 'false');
        if (returnFocus) button.focus();
      }

      // A popup over the editor: it closes on Escape, on Tab, on a press
      // anywhere outside it and when Sources is left (showScreen).
      function bindQuickOpen() {
        const button = document.querySelector('#source-quick-open');
        button.addEventListener('click', () => { if (elements.quickOpen.hidden) openQuickOpen(); else closeQuickOpen({returnFocus: true}); });
        elements.quickOpenInput.addEventListener('input', renderQuickOpen);
        elements.quickOpen.addEventListener('keydown', event => {
          if (event.isComposing || event.keyCode === 229) return;
          const rows = [...elements.quickOpenResults.querySelectorAll('.quick-open-row')], index = rows.findIndex(row => row.getAttribute('aria-selected') === 'true');
          const page = Math.max(1, Math.floor(elements.quickOpenResults.clientHeight / 32) - 1);
          const moves = {ArrowDown: index + 1, ArrowUp: index - 1, PageDown: index + page, PageUp: index - page};
          if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeQuickOpen({returnFocus: true}); }
          // The next stop is the one after Open file, not the end of the editor.
          else if (event.key === 'Tab') closeQuickOpen({returnFocus: true});
          else if (event.key in moves && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) { event.preventDefault(); selectQuickOpenRow(moves[event.key]); }
          else if (event.key === 'Enter') { event.preventDefault(); rows[index]?.click(); }
        });
        document.addEventListener('pointerdown', event => {
          if (!elements.quickOpen.contains(event.target) && !button.contains(event.target)) closeQuickOpen();
        }, true);
      }

      // Details and the debugger sidebar share one column, so opening one closes the other.
      function renderSourceSidebar() {
        const open = Boolean(state.sourceSidebarOpen);
        if (open) globalThis.RebDebuggerSidebar?.close();
        elements.sourceSidebar.hidden = !open;
        document.querySelector('#screen-sources').dataset.sidebarOpen = String(open || Boolean(globalThis.RebDebuggerSidebar?.isOpen()));
        elements.sourceSidebarToggle.setAttribute('aria-expanded', String(open));
      }

      async function refreshArtifacts() {
        if (state.artifactRefreshing || location.protocol === 'file:') return;
        state.artifactRefreshing = true;
        try {
          // The first 50,000 records of every kind are read in manifest order. Past them, only the kinds
          // this catalog alone supplies are read, so request records cannot crowd out scripts; Traffic
          // reads a request's records by ID. Growth continues from the last boundary.
          const catalogLimit = 50000, sourceLimit = 100000;
          const read = async (query, etag = null) => {
            const response = await fetch(`/api/artifacts?${query}`, {cache: 'no-store', headers: etag ? {'If-None-Match': etag} : {}});
            if (response.status === 304) return null;
            if (!response.ok) throw new Error(`Artifact store returned ${response.status}`);
            const body = await response.json();
            if (!isArtifactResponse(body) || (body.query !== undefined && !/^(0|[1-9][0-9]{0,19})$/.test(String(body.query?.next_after)))) {
              throw new TypeError('Malformed artifact response');
            }
            return {body, etag: response.headers.get('ETag')};
          };
          const probe = await read('after=0&limit=1', state.artifactEtag);
          if (!probe) return;
          const {body} = probe;
          let records = body.artifacts, appended = null, cursor = null, complete = true, limit = sourceLimit;
          if (body.query) {
            const first = body.artifacts.length ? JSON.stringify(body.artifacts[0]) : null, previous = state.artifactCursor;
            const grown = first !== null && previous?.first === first && previous.catalog === state.artifacts;
            let after = grown ? previous.after : '0', everyKind = grown ? previous.everyKind : 0, sources = grown ? previous.sources : 0;
            records = []; complete = false;
            // A page is sized so a cursor never lands past a record that was not kept.
            for (let page = 0; page < 256; page++) {
              const unfiltered = everyKind < catalogLimit, full = !unfiltered && sources >= sourceLimit;
              const size = unfiltered ? Math.min(5000, catalogLimit - everyKind) : full ? 1 : Math.min(5000, sourceLimit - sources);
              const next = (await read(`after=${after}&limit=${size}${unfiltered ? '' : `&kind=${catalogOnlyArtifactKinds.join(',')}`}`))?.body;
              if (!next) throw new TypeError('Malformed artifact response');
              // One record past the bound proves more remain, and it is not kept.
              if (full && next.artifacts.length) break;
              records.push(...next.artifacts);
              if (unfiltered) everyKind += next.artifacts.length;
              sources += next.artifacts.filter(isSourceArtifact).length;
              if (!next.query) {complete = true; break;}
              after = next.query.next_after;
              if (!next.query.limited && !next.query.budget_exhausted) {complete = true; break;}
            }
            cursor = {first, after, everyKind, sources};
            if (grown) appended = records;
          } else if (records.length) {
            // A reader that does not page answers the one-record probe with one record, so read what it can give.
            records = (await read('limit=5000'))?.body.artifacts ?? records;
            complete = records.length < 5000;
            limit = 5000;
          }
          const keepCursor = () => {state.artifactCursor = cursor && {...cursor, catalog: state.artifacts};};
          state.artifactCatalogLimit = complete ? 0 : limit;
          state.artifactEtag = probe.etag;
          if (typeof body.artifact_receiver_configured === 'boolean') {
            state.artifactReceiverConfigured = body.artifact_receiver_configured;
          }
          if (typeof body.artifact_receiver_connected === 'boolean') {
            state.artifactReceiverConnected = body.artifact_receiver_connected;
          }
          state.artifactReceiverError = null;
          renderShellStatus();
          const catalogSignature = appended ? null : JSON.stringify(records);
          if (appended ? !appended.length : catalogSignature === state.artifactCatalogSignature) {
            keepCursor();
            if (canvasGalleryVisible()) renderFingerprintActivity();
            renderSourceHealth();
            return;
          }
          state.artifactCatalogSignature = catalogSignature;
          // A newly retained script can be another version of a saved one.
          if (typeof invocationSitesPanel !== 'undefined') invocationSitesPanel.refresh();
          if (records.length === 0 && !appended) {
            if (state.sessionMode === 'live') {
              retireCanvasPreviews('Canvas previews released because the artifact catalog is empty.');
              for (const artifact of state.artifacts) releaseSourcePreview(artifact, artifact);
              state.artifacts = [];
              trafficArtifacts.clear();
              state.openArtifactIds = [];
              state.selectedArtifactId = null;
              renderSources();
            } else {
              renderSourceHealth();
            }
            keepCursor();
            return;
          }
          const origin = state.sessionMode === 'live' ? 'live' : 'demo';
          // Preserve the pending operation's owner, never clone loading state.
          const retain = (artifact, prior = {}) => Object.assign(prior,
            Object.fromEntries(sourceFactsFields.filter(field => Object.hasOwn(artifact, field)).map(field => [field, artifact[field]])), {origin});
          if (appended) state.artifacts = state.artifacts.concat(appended.map(artifact => retain(artifact)));
          else {
            const existing = new Map(state.artifacts.map(artifact => [sourceIdentity(artifact), artifact]));
            const incoming = new Set(records.map(sourceIdentity));
            for (const artifact of state.artifacts) if (!incoming.has(sourceIdentity(artifact))) releaseSourcePreview(artifact, artifact);
            state.artifacts = records.map(artifact => retain(artifact, existing.get(sourceIdentity(artifact))));
          }
          keepCursor();
          if (!canvasGalleryVisible()) retireCanvasPreviews();
          state.openArtifactIds = state.openArtifactIds.filter(id => state.artifacts.some(artifact => artifact.artifact_id === id));
          if (!state.artifacts.some(artifact => artifact.artifact_id === state.selectedArtifactId && isSourceArtifact(artifact))) {
            state.selectedArtifactId = state.artifacts.find(isSourceArtifact)?.artifact_id ?? null;
            state.openArtifactIds = state.selectedArtifactId === null ? [] : [state.selectedArtifactId];
          }
          renderSources();
          const selected = state.artifacts.find(artifact => artifact.artifact_id === state.selectedArtifactId && isSourceArtifact(artifact));
          if (selected) {
            loadArtifactContent(selected);
            if (!investigationPassiveSource && state.sourceWasm && selected.kind === 'wasm') loadWasmInspection(selected);
          }
          if (!document.querySelector('#screen-signals').hidden) renderFingerprintActivity();
        } catch (error) {
          if (!state.artifactReceiverConfigured && state.artifacts.every(artifact => artifact.origin === 'sample')) {
            renderSourceHealth();
            return;
          }
          state.artifactReceiverError = error.message;
          state.artifactEtag = null;
          state.artifactCursor = null;
          retireCanvasPreviews('Canvas previews released because the artifact catalog is unavailable.');
          if (canvasGalleryVisible()) renderFingerprintActivity();
          renderShellStatus();
          renderSources();
        } finally {
          state.artifactRefreshing = false;
          evidencePackagePanel.sync();
          evidenceWorkspace.sync();
          syncFloat32Panel();
        }
      }
