// Sources' catalog: exact source identity, retained previews and analyses
// within their bounds, the captured-source list, names, kinds and icons, the
// selection, tree and browser-internal toggle, health, editor tabs and the
// facts sidebar. Declarations only: loading it uses nothing that app.js or a
// later script defines.

      // Source ownership never comes from a URL. Captured documents reuse the
      // Facts identity of their immutable stored artifact.
      function sourceIdentity(source) {
        return source ? sourceFactsIdentity({...source, source_type: 'artifact'}) : null;
      }

      // The one Sources exclusion rule. Canvas images belong to Fingerprinting;
      // request bodies, full targets, header blocks and cookie lists are
      // sensitive network evidence shown with their Traffic row
      // (protocol/native-network-v2.md and v3). None is listed, opened or loaded
      // as a source file. The error text of a refused Wasm module is listed with its
      // compiled script record, not as a source.
      function isSourceArtifact(artifact) {
        return Boolean(artifact) && !['canvas_data_url', 'request_body', 'request_target', 'request_headers', 'response_headers', 'cookie_list', 'stack', 'wasm_error', 'websocket_messages'].includes(artifact.kind);
      }

      function sourceIsCurrent(source) {
        const candidates = state.artifacts.filter(value => value.artifact_id === source.artifact_id);
        return candidates.length === 1 && sourceIdentity(candidates[0]) === sourceIdentity(source);
      }

      function sourceReference(source) {
        // Navigator/tab/Quick Open handlers must not keep an evicted document
        // alive through a hidden DOM closure. Keep descriptors, never payloads.
        return Object.fromEntries(Object.entries(source).filter(([key]) => !['content', 'hexBytes', 'deobfuscation', 'controller'].includes(key)));
      }

      function retireSourceAnalysis(except = null) {
        for (const [key, payload] of state.deobfuscationCache ?? []) {
          if (!except || !key.startsWith(`${except}|`)) retireDeobfuscationReveal(payload.inspectorView);
        }
        for (const request of state.deobfuscationRequests?.values() ?? []) {
          if (request.status !== 'loading' || request.identity === except) continue;
          request.status = 'error';
          request.error = 'Analysis was cancelled when its source changed. Retry explicitly.';
          request.controller?.abort();
          delete request.controller;
        }
      }

      // Passing the catalog record keeps a whole-catalog release linear.
      function releaseSourcePreview(source, owner = null) {
        const identity = sourceIdentity(source);
        const preview = owner ?? state.artifacts.find(value => sourceIdentity(value) === identity);
        if (preview) {
          preview.controller?.abort();
          for (const field of ['content', 'hexBytes', 'loadedBytes', 'sourceTextLength', 'contentTruncated', 'contentLongLine', 'loading', 'loadError', 'controller', 'previewUsed', 'contentVerified', 'contentLossy', 'contentLoneSurrogates']) delete preview[field];
        }
        if (state.sourceFind?.identity === identity) {cancelSourceFind(state.sourceFind.search); state.sourceFind = null;}
        if (state.sourceHexPage && sourceIdentity(state.sourceHexPage.source) === identity) state.sourceHexPage = null;
        for (const cache of [state.deobfuscationRequests, state.deobfuscationCache, state.sourceFormatCache]) {
          for (const [key, value] of cache ?? []) {
            if (!key.startsWith(`${identity}|`)) continue;
            retireDeobfuscationReveal(value.inspectorView);
            value.controller?.abort(); cache.delete(key);
          }
        }
        if (state.sourceEditorView?.identity === identity) state.sourceEditorView = null;
        if (state.sourceOriginalHighlighter?.identity === identity) state.sourceOriginalHighlighter = null;
      }

      function boundSourcePreviews(protectedSource = null) {
        const protectedIdentity = sourceIdentity(selectedSource() ?? protectedSource);
        const entries = (state.artifacts ?? []).filter(isSourceArtifact).map(source => ({source, preview: source}))
          .filter(({preview}) => preview && (preview.loading || sourcePreviewLoaded(preview)));
        entries.sort((a, b) => (a.preview.previewUsed ?? 0) - (b.preview.previewUsed ?? 0));
        // Text in UTF-16 units; the bytes a hex view formats count as half a unit each.
        const units = preview => (preview.content?.length ?? 0) + (preview.hexBytes?.byteLength ?? 0) / 2;
        let characters = entries.reduce((sum, {preview}) => sum + units(preview), 0);
        let documents = entries.length;
        // Metadata/open tabs remain. Reopening an evicted preview reloads it.
        // The selected preview stays whatever its size; the others hold at most
        // 32 Mi UTF-16 units (64 MiB) across eight owners.
        for (const {source, preview} of entries) {
          if (documents <= 8 && characters <= 32 * 1024 * 1024) break;
          if (sourceIdentity(source) === protectedIdentity) continue;
          characters -= units(preview); documents -= 1;
          releaseSourcePreview(source);
        }
      }

      function boundSourceAnalysis(cache, maximum, characterLimit, segmentLimit, keep = null) {
        let characters = 0, segments = 0, wireBytes = 0;
        for (const value of cache.values()) {
          wireBytes += value.sourceDocumentBytes ?? 0;
          characters += (value.original_source?.length ?? value.sourceInput?.length ?? 0) + (value.representation?.text?.length ?? value.text?.length ?? 0);
          segments += value.representation?.segments?.length ?? value.segments?.length ?? 0;
        }
        for (const [key, value] of cache) {
          if (cache.size <= maximum && characters <= characterLimit && segments <= segmentLimit && wireBytes <= 32 * 1024 * 1024) break;
          if (key === keep) continue;
          wireBytes -= value.sourceDocumentBytes ?? 0;
          characters -= (value.original_source?.length ?? value.sourceInput?.length ?? 0) + (value.representation?.text?.length ?? value.text?.length ?? 0);
          segments -= value.representation?.segments?.length ?? value.segments?.length ?? 0;
          retireDeobfuscationReveal(value.inspectorView);
          cache.delete(key);
        }
      }

      function capturedSources(artifactId = null) {
        return state.artifacts
          .filter(artifact => isSourceArtifact(artifact) && (artifactId === null || artifact.artifact_id === artifactId))
          .map(artifact => {
            const key = `artifact:${artifact.artifact_id}`;
            return { ...artifact, source_type: 'artifact', key, deobfuscation: state.deobfuscationCache?.get(deobfuscationKey({...artifact, key})) ?? null };
          });
      }

      // Dynamic code has no file of its own; DevTools names it VM<id> too.
      function sourceDisplayName(source) {
        return source?.capture_origin === 'dynamic_javascript' ? `VM${source.artifact_id}` : sourceName(source);
      }

      // Every artifact kind the evidence contract admits, labeled by what its
      // bytes are. Only javascript artifacts are JavaScript.
      function sourceKindLabel(kind) {
        return {javascript: ['JS', 'JavaScript'], wasm: ['W', 'WebAssembly'], source_map: ['{}', 'source map'],
          response_body: ['R', 'response body'], wasm_guest_adapter: ['AD', 'guest adapter JSON'],
          bytecode_buffer: ['BC', 'guest bytecode']}[kind] ?? null;
      }

      function sourceIcon(source) {
        return sourceKindLabel(source.kind)?.[0] ?? '?';
      }

      function selectedSource() {
        if (state.selectedArtifactId == null) return null;
        const matches = capturedSources(state.selectedArtifactId);
        return matches.length === 1 ? matches[0] : null;
      }

      // The browser tab of each frame, by frame ID, from the requests loaded here; a
      // frame whose requests came from several tabs has none. The same Map is given
      // back until a tab changes, so new requests alone never rebuild the tree.
      let sourceFrames = {requests: null, tabs: new Map()};
      function sourceFrameTabs() {
        if (sourceFrames.requests === state.requests) return sourceFrames.tabs;
        const tabs = new Map();
        for (const request of state.requests ?? []) for (const event of request.events ?? []) {
          if (!(event.tab_id > 0)) continue;
          const frame = String(event.frame_id), tab = String(event.tab_id);
          tabs.set(frame, tabs.has(frame) && tabs.get(frame) !== tab ? null : tab);
        }
        const same = tabs.size === sourceFrames.tabs.size && [...tabs].every(([frame, tab]) => sourceFrames.tabs.get(frame) === tab);
        sourceFrames = {requests: state.requests, tabs: same ? sourceFrames.tabs : tabs};
        return sourceFrames.tabs;
      }

      function renderSourceTree(refresh = true) {
        sourceTreeView.render(refresh);
      }

      let sourceInternalToggleButton = null;
      function sourceInternalToggle(internal) {
        if (!globalThis.RebNetworkScope) return null;
        if (!sourceInternalToggleButton) {
          sourceInternalToggleButton = document.createElement('button');
          sourceInternalToggleButton.type = 'button'; sourceInternalToggleButton.className = 'source-internal-toggle';
          sourceInternalToggleButton.title = 'Hide chrome:, devtools: and other browser-internal sources; nothing is deleted';
          sourceInternalToggleButton.addEventListener('click', () => setHideBrowserInternal(!state.hideBrowserInternal));
        }
        globalThis.RebNetworkScope.renderBrowserInternalToggle(sourceInternalToggleButton, internal, state.hideBrowserInternal);
        return sourceInternalToggleButton;
      }

      // One reversible view filter for Traffic and Sources; evidence is unchanged.
      function setHideBrowserInternal(hide) {
        state.hideBrowserInternal = hide;
        state.trafficFlags = {...state.trafficFlags, hideInternal: hide};
        document.querySelector('.request-flag[data-flag="hideInternal"]')?.setAttribute('aria-pressed', String(hide));
        renderRequests();
        renderSourceTree();
      }

      function renderSourceHealth() {
        const notices = [];
        if (state.artifactReceiverConfigured && !state.artifactReceiverConnected) {
          const retained = state.artifacts.filter(artifact => artifact.origin !== 'sample').length;
          notices.push(`Artifact capture is unavailable: the receiver socket is missing. ${retained} captured artifact${retained === 1 ? '' : 's'} remain readable; new artifacts will not appear until the receiver reconnects.`);
        } else if (state.artifactReceiverError) {
          notices.push(`Artifact capture health could not be checked: ${state.artifactReceiverError}`);
        }
        if (state.sourceNotice) notices.push(state.sourceNotice);
        elements.sourceHealth.hidden = notices.length === 0;
        elements.sourceHealth.dataset.kind = state.sourceNoticeKind === 'error' ||
          (state.artifactReceiverConfigured && !state.artifactReceiverConnected) ? 'error' : 'warning';
        elements.sourceHealth.textContent = notices.join(' ');
      }

      function renderSourceTabs() {
        const focusedIdentity = elements.sourceEditorTabs.contains(document.activeElement) ? document.activeElement.dataset.sourceIdentity : null;
        const index = (sources, field) => {
          const result = new Map();
          for (const source of sources) result.set(source[field], result.has(source[field]) ? null : sourceReference(source));
          return result;
        };
        const captured = index(capturedSources(), 'artifact_id');
        const sources = state.openArtifactIds.map(id => captured.get(id)).filter(Boolean);
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const rename = document.querySelector('#source-rename');
        if (rename) {
          const selected = sources.find(source => source.artifact_id === state.selectedArtifactId);
          rename.disabled = !names?.identityFor('artifact', selected);
          rename.title = !selected ? 'Open a captured source to name it.' : rename.disabled
            ? 'This source has no exact retained identity to name, or its artifact ID is shared.' : 'Rename this source (F2)';
        }
        if (sources.length === 0) {
          const placeholder = document.createElement('span');
          placeholder.className = 'source-tab-placeholder';
          placeholder.textContent = 'No file open';
          elements.sourceEditorTabs.replaceChildren(placeholder);
          return;
        }
        const shared = new Map();
        for (const source of sources) shared.set(sourceDisplayName(source), (shared.get(sourceDisplayName(source)) ?? 0) + 1);
        const tabs = sources.map((source, index) => {
          const label = sourceDisplayName(source);
          const tab = document.createElement('button');
          tab.type = 'button';
          tab.className = 'source-editor-tab';
          tab.setAttribute('role', 'tab');
          tab.setAttribute('aria-label', `${label}, artifact ${source.artifact_id}. Press Delete to close.`);
          tab.setAttribute('aria-keyshortcuts', 'Delete');
          tab.dataset.sourceIdentity = sourceIdentity(source);
          tab.title = `${source.url || label} · artifact ${source.artifact_id}`;
          const selected = source.artifact_id === state.selectedArtifactId;
          tab.setAttribute('aria-selected', String(selected));
          tab.tabIndex = selected ? 0 : -1;
          const icon = document.createElement('span');
          icon.className = 'source-file-icon';
          icon.dataset.icon = sourceTreeFileIcon(source);
          icon.dataset.origin = source.capture_origin ?? '';
          icon.textContent = sourceIcon(source);
          icon.title = sourceKindLabel(source.kind)?.[1] ?? source.kind;
          const name = document.createElement('span');
          name.textContent = label;
          name.title = tab.title;
          const suffix = document.createElement('span');
          suffix.className = 'source-tab-suffix';
          suffix.textContent = shared.get(label) > 1 ? `#${source.artifact_id}` : '';
          const close = document.createElement('span');
          close.className = 'source-tab-close';
          close.textContent = '×';
          close.setAttribute('aria-hidden', 'true');
          const researcherName = names?.nameFor('artifact', source) ?? null;
          if (researcherName) {
            const researcher = document.createElement('span');
            researcher.className = 'researcher-name';
            researcher.textContent = researcherName;
            researcher.title = `Researcher name: ${researcherName}`;
            tab.setAttribute('aria-label', `${researcherName} (researcher name), ${label}, artifact ${source.artifact_id}. Press Delete to close.`);
            tab.append(icon, researcher, name, suffix, close);
          } else tab.append(icon, name, suffix, close);
          tab.addEventListener('click', event => {
            if (event.target === close) {
              closeSource(source);
              return;
            }
            selectArtifact(source.artifact_id);
          });
          tab.addEventListener('keydown', event => {
            const keys = ['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Delete'];
            if (!keys.includes(event.key)) return;
            event.preventDefault();
            if (event.key === 'Delete') {
              closeSource(source);
              (elements.sourceEditorTabs.querySelector('[aria-selected="true"]') ?? elements.sourceTree.querySelector('button'))?.focus({preventScroll: true});
              return;
            }
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? sources.length - 1
              : (index + (event.key === 'ArrowRight' ? 1 : -1) + sources.length) % sources.length;
            selectArtifact(sources[next].artifact_id);
            elements.sourceEditorTabs.querySelector('[aria-selected="true"]')?.focus({preventScroll: true});
          });
          return tab;
        });
        elements.sourceEditorTabs.replaceChildren(...tabs);
        if (focusedIdentity) tabs.find(tab => tab.dataset.sourceIdentity === focusedIdentity)?.focus({preventScroll: true});
        const selectedTab = tabs.find(tab => tab.getAttribute('aria-selected') === 'true');
        if (selectedTab) {
          const tabBounds = selectedTab.getBoundingClientRect();
          const stripBounds = elements.sourceEditorTabs.getBoundingClientRect();
          if (tabBounds.left < stripBounds.left) elements.sourceEditorTabs.scrollLeft += tabBounds.left - stripBounds.left;
          else if (tabBounds.right > stripBounds.right) elements.sourceEditorTabs.scrollLeft += tabBounds.right - stripBounds.right;
        }
      }

      function renderSourceFacts(source) {
        if (!source) {
          elements.artifactFacts.textContent = 'Select a source to inspect capture or runtime metadata.';
          return;
        }
        const list = document.createElement('dl');
        list.className = 'artifact-facts';
        const facts = [
          ['Artifact', source.artifact_id], ['Kind', source.kind], ['Session', source.session_id],
          ['Navigation', source.navigation_id], ['Frame', source.frame_id], ['Creator', source.creator_event_id],
          ['Context', source.execution_context_id ?? 'unreported'],
          ['Origin', source.capture_origin?.replaceAll('_', ' ') ?? 'legacy capture'],
          ['Parent', source.parent_artifact_id], ['MIME', source.mime_type], ['SHA-256', source.sha256],
          ['Sensitive', source.sensitive ? 'approved' : 'no']
        ];
        const cut = artifactCutText(source.completion);
        if (cut) facts.unshift(['End', cut]);
        const wasm = source.kind === 'wasm' ? wasmInspection.state(source) : null;
        if (wasm?.summary) facts.push(['Inspection', wasm.summary.notice], ['Coverage', wasm.summary.status === 'partial' ? wasm.summary.omissions.join(' ') : 'All sections and function bodies decoded.'],
          ['Rows', `${countText(wasm.totalRows, 'row')}, read a page at a time.`]);
        facts.forEach(([label, value]) => {
          const term = document.createElement('dt'); term.textContent = label;
          const detail = document.createElement('dd'); detail.textContent = String(value);
          list.append(term, detail);
        });
        elements.artifactFacts.replaceChildren(list);
      }

      function appendSourceSyntax(container, tokens) {
        const fragment = document.createDocumentFragment();
        tokens.forEach((token, at) => {
          if (token.type === 'plain') {
            // Leading indentation carries the editor's indent guides.
            const indent = at === 0 ? token.text.match(/^[ \t]+/)?.[0] : null;
            if (indent) fragment.append(textElement('span', 'source-indent', indent));
            fragment.append(document.createTextNode(indent ? token.text.slice(indent.length) : token.text));
          } else {
            const span = document.createElement('span');
            span.className = `syntax-${token.type}`;
            span.textContent = token.text;
            fragment.append(span);
          }
        });
        container.replaceChildren(fragment);
      }

      function sourceOccurrenceRange(text, match) {
        const walker = document.createTreeWalker(text, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        let offset = 0;
        let started = false;
        while (walker.nextNode()) {
          const node = walker.currentNode;
          const end = offset + node.textContent.length;
          if (!started && match.column < end) {
            range.setStart(node, match.column - offset);
            started = true;
          }
          if (started && match.column + match.length <= end) {
            range.setEnd(node, match.column + match.length - offset);
            return range;
          }
          offset = end;
        }
        return null;
      }
