// The Analyst screen: the tree, folder form and code editor, and a run's
// evidence, execution, result and history. Declarations only: loading it uses
// nothing that app.js or a later script defines.

      function moveAnalystTreeSelection(event) {
        if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        const row = event.currentTarget;
        const rows = [...analystElements.tree.querySelectorAll('.analyst-tree-row')];
        const index = rows.indexOf(row);
        if (index < 0) return;
        event.preventDefault();
        if (row.dataset.folderId && ['ArrowLeft', 'ArrowRight'].includes(event.key)) {
          const folderId = Number(row.dataset.folderId);
          const expanded = state.analystExpandedFolderIds.has(folderId);
          if (event.key === 'ArrowRight' && !expanded) state.analystExpandedFolderIds.add(folderId);
          else if (event.key === 'ArrowLeft' && expanded && folderId !== 1) state.analystExpandedFolderIds.delete(folderId);
          else if (event.key === 'ArrowLeft') {
            const parentId = analystFolder(folderId)?.parent_id;
            if (parentId !== null && parentId !== undefined) selectAnalystFolder(parentId, true);
          }
          renderLocalAnalyst();
          analystElements.tree.querySelector(`[data-folder-id="${folderId}"]`)?.focus({preventScroll: true});
          return;
        }
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
          : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
        const target = rows[next];
        if (target.dataset.fileId) selectAnalystFile(Number(target.dataset.fileId), true);
        else if (target.dataset.folderId) selectAnalystFolder(Number(target.dataset.folderId), true);
        else target.focus();
      }

      function renderAnalystTree() {
        const focused = analystElements.tree.contains(document.activeElement) ? document.activeElement?.dataset : null;
        const scrollTop = analystElements.tree.scrollTop;
        const index = analystIndex();
        const selectedFile = analystFile();
        const selectedFolder = state.analystSelectedFileId === null ? analystFolder() : null;
        const nodes = [];
        const treeRow = (depth, title) => {
          const row = document.createElement('button'); row.type = 'button'; row.className = 'analyst-tree-row'; row.title = title;
          row.style.setProperty('--analyst-depth', String(depth)); row.setAttribute('role', 'treeitem'); row.setAttribute('aria-level', String(depth + 1));
          row.addEventListener('keydown', moveAnalystTreeSelection);
          return row;
        };
        const folderRow = (folder, depth) => {
          const expanded = state.analystExpandedFolderIds.has(folder.id);
          const count = (index.children.get(folder.id)?.length ?? 0) + (index.files.get(folder.id)?.length ?? 0);
          const row = treeRow(depth, folder.name); row.dataset.folderId = String(folder.id);
          row.setAttribute('aria-expanded', String(expanded));
          row.setAttribute('aria-selected', String(state.analystSelectedFileId === null && state.analystSelectedFolderId === folder.id));
          row.append(textElement('span', 'analyst-tree-glyph', expanded ? '▾' : '▸'),
            textElement('span', 'analyst-tree-name', folder.name),
            textElement('span', 'analyst-tree-meta', count.toLocaleString()));
          row.addEventListener('click', () => {
            const alreadySelected = state.analystSelectedFileId === null && state.analystSelectedFolderId === folder.id;
            if (!selectAnalystFolder(folder.id)) return;
            if (alreadySelected && folder.id !== 1) {
              if (expanded) state.analystExpandedFolderIds.delete(folder.id); else state.analystExpandedFolderIds.add(folder.id);
            } else state.analystExpandedFolderIds.add(folder.id);
            renderLocalAnalyst();
          });
          return row;
        };
        const fileRow = (file, depth) => {
          const row = treeRow(depth, file.name); row.dataset.fileId = String(file.id);
          row.setAttribute('aria-selected', String(state.analystSelectedFileId === file.id));
          row.append(textElement('span', 'analyst-tree-glyph', file.kind === 'analyst-script' ? 'JS' : '·'),
            textElement('span', 'analyst-tree-name', file.name),
            textElement('span', 'analyst-tree-meta', file.kind === 'analyst-script' ? 'script' : file.language));
          row.addEventListener('click', () => selectAnalystFile(file.id, true));
          return row;
        };
        // A folder shows its entries a page at a time; the rest stay one
        // Show more row away, and the selected entry is always shown.
        const moreRow = (folder, depth, shown, total) => {
          const remaining = total - shown, next = Math.min(remaining, ANALYST_LIST_PAGE);
          const row = treeRow(depth, `${remaining.toLocaleString()} more in ${folder.name}`); row.className += ' analyst-tree-more';
          row.dataset.moreFolderId = String(folder.id);
          row.append(textElement('span', 'analyst-tree-glyph', '…'),
            textElement('span', 'analyst-tree-name', `Show ${next.toLocaleString()} more`),
            textElement('span', 'analyst-tree-meta', `${remaining.toLocaleString()} left`));
          row.addEventListener('click', () => {
            const position = [...analystElements.tree.querySelectorAll('.analyst-tree-row')].indexOf(row);
            state.analystFolderRowsShown.set(folder.id, shown + ANALYST_LIST_PAGE);
            renderAnalystTree();
            // The first newly shown entry takes this row's place and its focus.
            analystElements.tree.querySelectorAll('.analyst-tree-row')[position]?.focus({preventScroll: true});
          });
          return row;
        };
        const pending = [];
        const root = index.folders.get(1);
        if (root) pending.push({folder: root, depth: 0});
        while (pending.length) {
          const entry = pending.pop();
          if (entry.row) { nodes.push(entry.row); continue; }
          if (entry.file) { nodes.push(fileRow(entry.file, entry.depth)); continue; }
          const {folder, depth} = entry;
          nodes.push(folderRow(folder, depth));
          if (!state.analystExpandedFolderIds.has(folder.id)) continue;
          const entries = [...(index.children.get(folder.id) ?? []), ...(index.files.get(folder.id) ?? [])];
          const wanted = entries.findIndex(item => item === selectedFile || item === selectedFolder);
          const shown = Math.min(entries.length, Math.max(state.analystFolderRowsShown.get(folder.id) ?? ANALYST_LIST_PAGE, wanted + 1));
          if (shown > (state.analystFolderRowsShown.get(folder.id) ?? ANALYST_LIST_PAGE)) state.analystFolderRowsShown.set(folder.id, shown);
          if (shown < entries.length) pending.push({row: moreRow(folder, depth + 1, shown, entries.length)});
          for (let item = shown - 1; item >= 0; item -= 1) {
            pending.push(Object.hasOwn(entries[item], 'parent_id') ? {folder: entries[item], depth: depth + 1} : {file: entries[item], depth: depth + 1});
          }
        }
        analystElements.tree.replaceChildren(...nodes);
        analystElements.tree.scrollTop = scrollTop;
        const focusKey = focused?.fileId ? `[data-file-id="${focused.fileId}"]`
          : focused?.folderId ? `[data-folder-id="${focused.folderId}"]`
            : focused?.moreFolderId ? `[data-more-folder-id="${focused.moreFolderId}"]` : null;
        if (focusKey) analystElements.tree.querySelector(focusKey)?.focus({preventScroll: true});
      }

      function analystFolderOptions(selectedId, excludedIds = new Set()) {
        const {paths} = analystIndex();
        const options = state.localAnalyst.folders.filter(folder => !excludedIds.has(folder.id))
          .sort((left, right) => (paths.get(left.id) ?? '').localeCompare(paths.get(right.id) ?? ''))
          .map(folder => {
            const option = document.createElement('option'); option.value = String(folder.id);
            // Names never contain a slash, so the sort path splits back into them.
            option.textContent = (paths.get(folder.id) ?? folder.name).split('/').join(' / ');
            option.selected = folder.id === selectedId;
            return option;
          });
        if (selectedId && !options.some(option => option.value === String(selectedId))) {
          const option = document.createElement('option'); option.value = String(selectedId);
          option.textContent = `Unavailable folder #${selectedId}`; option.disabled = true; option.selected = true;
          options.push(option);
        }
        return options;
      }

      function renderAnalystFolderForm() {
        const folder = analystFolder();
        if (!folder) return;
        const draftParentId = state.analystFolderDirty ? Number(analystElements.folderParent.value) : folder.parent_id ?? 1;
        if (state.analystFolderDraftId !== folder.id || !state.analystFolderDirty) {
          state.analystFolderDraftId = folder.id;
          state.analystFolderBase = folder;
          analystElements.folderName.value = folder.name;
        }
        const excluded = folder.id === 1 ? new Set(state.localAnalyst.folders.map(item => item.id))
          : new Set([folder.id, ...analystDescendantIds(folder.id)]);
        analystElements.folderParent.replaceChildren(...analystFolderOptions(draftParentId, excluded));
        if (folder.id !== 1) analystElements.folderParent.value = String(draftParentId);
        analystElements.folderName.disabled = folder.id === 1 || state.localAnalystSaving;
        analystElements.folderParent.disabled = folder.id === 1 || state.localAnalystSaving;
        analystElements.saveFolder.disabled = folder.id === 1 || state.localAnalystSaving || state.localAnalystNeedsReload || Boolean(state.localAnalystPendingSave) || !state.analystFolderDirty;
        analystElements.revertFolder.disabled = state.localAnalystSaving || !state.analystFolderDirty;
        const hasContents = state.localAnalyst.folders.some(item => item.parent_id === folder.id) ||
          state.localAnalyst.files.some(file => file.folder_id === folder.id);
        analystElements.deleteFolder.disabled = folder.id === 1 || hasContents || state.localAnalystSaving;
        analystElements.deleteFolder.textContent = state.analystDeleteFolderId === folder.id ? 'Confirm delete' : 'Delete empty folder';
        analystElements.deleteFolder.dataset.confirm = String(state.analystDeleteFolderId === folder.id);
      }

      let analystCodeEditor = null;
      function colorAnalystEditor() {
        analystCodeEditor ??= mountCodeEditor(analystElements.content, analystElements.contentColors,
          () => codeViewSyntax(analystElements.kind.value === 'analyst-script' ? 'javascript' : analystElements.language.value));
        analystCodeEditor.refresh();
      }

      function renderAnalystEditor() {
        const file = analystFile();
        analystElements.editorEmpty.hidden = Boolean(file);
        analystElements.editorForm.hidden = !file;
        analystElements.editorBadge.dataset.kind = file ? '' : 'offline';
        analystElements.editorBadge.textContent = file ? file.kind === 'analyst-script' ? 'Runnable' : 'Note only' : 'No file';
        if (!file) return;
        if (!state.analystDraftDirty || analystElements.editorForm.dataset.fileId !== String(file.id)) {
          analystElements.editorForm.dataset.fileId = String(file.id);
          state.analystDraftBase = file;
          analystElements.name.value = file.name;
          analystElements.kind.value = file.kind;
          analystElements.language.value = file.language;
          analystElements.content.value = file.content;
        }
        const draftFolderId = state.analystDraftDirty ? Number(analystElements.folder.value) : file.folder_id;
        analystElements.folder.replaceChildren(...analystFolderOptions(draftFolderId));
        analystElements.folder.value = String(draftFolderId);
        const script = analystElements.kind.value === 'analyst-script';
        if (script) analystElements.language.value = 'javascript';
        analystElements.language.disabled = script || state.localAnalystSaving;
        analystElements.editorForm.querySelectorAll('input, textarea, select').forEach(field => {
          if (field !== analystElements.language) field.disabled = state.localAnalystSaving;
        });
        analystElements.save.disabled = state.localAnalystSaving || state.localAnalystNeedsReload || Boolean(state.localAnalystPendingSave) || !state.analystDraftDirty;
        analystElements.revert.disabled = state.localAnalystSaving || !state.analystDraftDirty;
        analystElements.deleteFile.disabled = state.localAnalystSaving;
        analystElements.deleteFile.textContent = state.analystDeleteFileId === file.id ? 'Confirm delete' : 'Delete';
        analystElements.deleteFile.dataset.confirm = String(state.analystDeleteFileId === file.id);
        analystElements.draftStatus.dataset.kind = state.analystDraftDirty ? 'dirty' : 'saved';
        analystElements.draftStatus.textContent = state.analystDraftDirty
          ? 'Unsaved changes cannot run. Save or discard them before choosing another item or closing the app.'
          : `${formatByteSize(file.content_bytes)} saved · file ${file.id} · ${new Date(file.updated_at_ms).toLocaleString()}`;
        colorAnalystEditor();
      }

      // Any stored artifact selected in Sources, text or binary, loaded in the
      // page or not: the runner's host reads its verified bytes from the store.
      function selectedAnalystArtifact() {
        const source = selectedSource();
        if (source?.source_type !== 'artifact' || typeof source.artifact_id !== 'string' ||
          !/^[0-9a-f]{64}$/u.test(source.sha256 ?? '')) return null;
        return source;
      }

      function analystVariables() {
        const source = analystElements.variables.value.trim();
        if (!source) return {};
        let variables;
        try { variables = JSON.parse(source); }
        catch { throw new TypeError('Private variables must be a JSON object.'); }
        if (!isPlainObject(variables)) throw new TypeError('Private variables must be a JSON object.');
        for (const [name, value] of Object.entries(variables)) {
          if (!/^[A-Za-z_][A-Za-z0-9_.-]*$/u.test(name) || typeof value !== 'string') {
            throw new TypeError('Each variable needs an identifier name and a text value.');
          }
        }
        return variables;
      }

      function analystArtifactMetadata(artifact) {
        const metadata = {};
        ['protocol_version', 'artifact_id', 'session_id', 'navigation_id', 'frame_id', 'parent_artifact_id',
          'creator_event_id', 'execution_context_id', 'capture_origin', 'kind', 'origin', 'url',
          'mime_type', 'byte_size', 'sha256', 'sensitive']
          .forEach(key => { if (artifact[key] !== undefined) metadata[key] = artifact[key]; });
        return metadata;
      }

      // Every stored record of one kind, as JSON text: one part for each page
      // read, because no single string can hold a large store. The page itself
      // keeps only the newest events, so a run reads the store from its first
      // record to where it ended when the read began; a live capture cannot
      // keep it going.
      async function readAnalystStore(path, key, signal, progress, record = value => value) {
        const parts = [];
        let after = '0', end = null, count = 0, unreadable = 0;
        for (;;) {
          const response = await fetch(`${path}?after=${after}&limit=5000`, {cache: 'no-store', signal});
          const body = await response.json();
          if (!response.ok) throw new Error(body?.error || `the evidence store returned ${response.status}`);
          const query = body?.query;
          if (!Array.isArray(body?.[key]) || ![query?.next_after, query?.store_end].every(offset => /^(0|[1-9][0-9]{0,19})$/u.test(offset))) {
            throw new TypeError('the evidence store returned a malformed page');
          }
          if (body[key].length) parts.push(JSON.stringify(body[key].map(record)).slice(1, -1));
          count += body[key].length;
          unreadable += query.malformed_lines ?? 0;
          end ??= BigInt(query.store_end);
          const next = BigInt(query.next_after);
          if (next >= end || !(query.limited || query.budget_exhausted)) return {parts, count, unreadable};
          if (next <= BigInt(after)) throw new Error('the evidence store repeated a page');
          progress(Number(next * 100n / end));
          after = query.next_after;
        }
      }

      // The stored events and artifact records whole, and for the other kinds
      // what the page has loaded now. The selected artifact is named, not
      // copied: its host reads the stored bytes. `parts` is the evidence's
      // JSON, in the pieces it was read in.
      async function buildAnalystEvidence(signal, progress = () => {}) {
        const selected = analystElements.includeSelected.checked ? selectedAnalystArtifact() : null;
        const traceEdges = analystElements.includeTrace.checked ? (state.originTrace?.steps ?? []) : [];
        const signalProfiles = analystElements.includeSignals.checked && state.signalProfile ? [state.signalProfile] : [];
        const summary = {
          captured_at_ms: Date.now(),
          workspace_generation: state.localAnalyst.generation,
          selected_request_id: state.selectedRequestId
        };
        const nothing = {parts: [], count: 0, unreadable: 0};
        const includeArtifacts = analystElements.includeArtifacts.checked;
        const includeEvents = analystElements.includeEvents.checked;
        const includeVm = analystElements.includeVm.checked;
        // The script gets an analysis of all that is stored now, whatever the
        // page last showed of it, and whether or not this screen stays open.
        // `store_changed` says that records were stored since.
        if (includeVm) {
          await refreshVmAnalysis(undefined, () => {
            const at = vmAnalysisProgressText(state.vmAnalysisProgress);
            progress(`VM analysis${at && `, ${at}`}`);
            return !signal.aborted;
          });
          signal.throwIfAborted();
        }
        const vmAnalysis = includeVm ? {
          status: state.vmAnalysisStatus,
          request_id: state.vmAnalysisRequestId,
          selection: state.vmAnalysisSelection,
          store_changed: state.vmAnalysisDocument?.store_changed === true,
          findings: state.vmFindings,
          malformed_findings: state.malformedVmFindings
        } : null;
        const stored = includeEvents
          ? await readAnalystStore('/api/events', 'events', signal, share => progress(`events, ${share}% read`)) : nothing;
        const catalog = includeArtifacts
          ? await readAnalystStore('/api/artifacts', 'artifacts', signal, share => progress(`artifacts, ${share}% read`), analystArtifactMetadata) : nothing;
        Object.assign(summary, {
          included: {events: stored.count, artifacts: catalog.count, trace_edges: traceEdges.length,
            signal_profiles: signalProfiles.length, selected_artifact_bytes: selected?.byte_size ?? 0},
          unreadable_event_lines: stored.unreadable
        });
        const list = parts => ['[', ...parts.flatMap((part, index) => index ? [',', part] : [part]), ']'];
        const fields = {
          events: list(stored.parts), artifacts: list(catalog.parts),
          trace_edges: list(traceEdges.map(edge => JSON.stringify(edge))),
          signal_profiles: list(signalProfiles.map(profile => JSON.stringify(profile))),
          vm_analysis: [JSON.stringify(vmAnalysis)],
          selected_artifact: [JSON.stringify(selected ? {artifact_id: selected.artifact_id, sha256: selected.sha256} : null)],
          summary: [JSON.stringify(summary)]
        };
        return {summary, parts: ['{', ...Object.entries(fields).flatMap(([name, parts], index) =>
          [`${index ? ',' : ''}"${name}":`, ...parts]), '}']};
      }

      // The run request, sent as the parts it was read in. The packaged app's
      // reb:// handler is never given a Blob's bytes, so there it is an array.
      async function analystRunBody(run, evidence) {
        const body = new Blob([JSON.stringify(run).slice(0, -1), ',"evidence":', ...evidence.parts, '}'], {type: 'application/json'});
        return location.protocol === 'reb:' ? body.arrayBuffer() : body;
      }

      // What keeps the chosen script from starting, and the field that
      // answers it; null when a run may start.
      function analystRunRefusal() {
        if (state.analystDraftDirty || state.localAnalystNeedsReload || state.localAnalystPendingSave) {
          return {message: 'Save or discard the draft, and reload any uncertain save, before running this script.', field: null};
        }
        try { analystVariables(); }
        catch (error) { return {message: error.message, field: analystElements.variables}; }
        const selected = analystElements.includeSelected.checked ? selectedAnalystArtifact() : null;
        if (analystElements.includeSelected.checked && !selected) {
          return {message: 'Select one stored artifact in Sources before including its bytes.', field: analystElements.includeSelected};
        }
        if (selected?.sensitive && !analystElements.confirmSensitive.checked) {
          return {message: 'Not run: the selected artifact is sensitive. Tick its own confirmation above.', field: analystElements.confirmSensitive};
        }
        if (!analystElements.confirm.checked) {
          return {message: 'Not run: tick the confirmation above to let this script read the evidence.', field: analystElements.confirm};
        }
        return null;
      }

      // Says why nothing ran beside the Run button, where the click was, and
      // puts focus on what to change. Any edit in the run form clears it.
      function showAnalystRunRefusal(refusal) {
        const previous = state.analystRunRefusal?.field;
        previous?.removeAttribute('aria-invalid');
        previous?.removeAttribute('aria-describedby');
        state.analystRunRefusal = refusal;
        analystElements.runStatus.hidden = !refusal;
        analystElements.runStatus.textContent = refusal?.message ?? '';
        if (!refusal?.field) return;
        const disclosure = refusal.field.closest('details');
        if (disclosure) disclosure.open = true;
        refusal.field.setAttribute('aria-invalid', 'true');
        refusal.field.setAttribute('aria-describedby', 'analyst-run-status');
        refusal.field.focus();
      }

      // What each kind contributes, from the same state a run reads. Events and
      // artifact records come whole from the store; the rest is what is loaded.
      function renderAnalystSnapshot(selected) {
        const loaded = (count, one, many, none) => count ? `${count.toLocaleString()} loaded ${count === 1 ? one : many}` : none;
        analystElements.snapshot.replaceChildren(...[
          ['Events', analystElements.includeEvents.checked && 'Every stored event'],
          ['Artifact metadata', analystElements.includeArtifacts.checked && 'Every stored artifact'],
          ['Origin Trace edges', analystElements.includeTrace.checked && loaded(state.originTrace?.steps?.length ?? 0, 'edge', 'edges', 'No trace loaded')],
          ['Signal profile', analystElements.includeSignals.checked && (state.signalProfile ? 'The loaded profile' : 'No profile loaded')],
          ['VM analysis', analystElements.includeVm.checked && (state.vmAnalysisStatus === 'loading' && !state.vmAnalysisDocument ? 'Loading'
            : loaded(state.vmFindings.length, 'finding', 'findings', 'No findings loaded'))],
          ['Selected artifact', selected && analystElements.includeSelected.checked && 'Whole, SHA-256 verified'],
          ['Result and logs', 'Kept whole'],
          ['Runtime', 'Until done or cancelled']
        ].map(([label, text]) => {
          const fact = document.createElement('div');
          fact.append(textElement('span', '', label), textElement('strong', '', text || 'Not included'));
          return fact;
        }));
      }

      function renderAnalystExecution() {
        const file = analystFile();
        const selected = selectedAnalystArtifact();
        const runnerAvailable = state.localAnalystRunner?.available === true;
        const runnerBusy = state.localAnalystRunner?.active_run_id !== null && state.localAnalystRunner?.active_run_id !== undefined &&
          state.localAnalystRunner?.active_run_id !== state.analystActiveRunId;
        analystElements.runnerBadge.textContent = runnerAvailable ? runnerBusy ? 'Runner busy' : 'Runner ready' : 'Runner unavailable';
        if (analystElements.runnerBadge.dataset) analystElements.runnerBadge.dataset.kind = runnerAvailable ? runnerBusy ? 'busy' : '' : 'offline';
        analystElements.includeSelected.disabled = !selected || state.analystRunPending;
        if (!selected) analystElements.includeSelected.checked = false;
        analystElements.sensitiveRow.hidden = !(selected?.sensitive && analystElements.includeSelected.checked);
        if (analystElements.sensitiveRow.hidden) analystElements.confirmSensitive.checked = false;
        const snapshotCount = (analystElements.includeEvents.checked ? state.events.length : 0) +
          (analystElements.includeArtifacts.checked ? state.artifacts.length : 0) +
          (analystElements.includeTrace.checked ? state.originTrace?.steps?.length ?? 0 : 0) +
          (analystElements.includeSignals.checked && state.signalProfile ? 1 : 0) +
          (analystElements.includeVm.checked && state.vmAnalysisStatus === 'ready' ? state.vmFindings.length : 0);
        // The page can hold less than the store; a run then reads more than this.
        const more = (analystElements.includeEvents.checked && state.eventsLimited) ||
          (analystElements.includeArtifacts.checked && state.artifactCatalogLimit > 0);
        analystElements.snapshotBadge.textContent = more
          ? `${snapshotCount.toLocaleString('en-US')}+ records` : countText(snapshotCount, 'record');
        analystElements.snapshotBadge.title = more ? 'Loaded in this window so far. A run also reads the older stored records.' : '';
        renderAnalystSnapshot(selected);
        // A refusal belongs to the script it was about.
        if (state.analystRunRefusal && state.analystRunRefusal.fileId !== file?.id) showAnalystRunRefusal(null);
        const runnable = file?.kind === 'analyst-script' && !state.analystDraftDirty && !state.localAnalystNeedsReload &&
          !state.localAnalystPendingSave && runnerAvailable && !runnerBusy &&
          !state.analystRunPending;
        analystElements.run.disabled = !runnable;
        analystElements.cancel.disabled = !state.analystRunPending ||
          (state.analystCancelRunId !== null && state.analystCancelRunId === state.analystActiveRunId);
        analystElements.clearHistory.disabled = state.analystRunPending || state.analystRuns.length === 0;
        analystElements.variables.disabled = state.analystRunPending;
        analystElements.includeEvents.disabled = state.analystRunPending;
        analystElements.includeArtifacts.disabled = state.analystRunPending;
        analystElements.includeTrace.disabled = state.analystRunPending;
        analystElements.includeSignals.disabled = state.analystRunPending;
        analystElements.includeVm.disabled = state.analystRunPending;
        analystElements.includeSelected.disabled = !selected || state.analystRunPending;
        analystElements.confirm.disabled = state.analystRunPending;
        analystElements.confirmSensitive.disabled = state.analystRunPending;
      }

      let analystResultView = null;
      function renderAnalystResult(run) {
        if (!run || run.pending) {
          analystResultView?.dispose(); analystResultView = null;
          analystElements.resultMeta.textContent = run ? analystRunPhaseText(run) : 'Select a completed run.';
          analystElements.resultBadge.dataset.kind = 'offline';
          analystElements.resultBadge.textContent = run ? ANALYST_RUN_PHASES[run.phase] : 'No result';
          analystElements.result.replaceChildren(textElement('div', 'analyst-empty', run ? 'Waiting for the runner result…' : 'No run selected.'));
          return;
        }
        analystElements.resultMeta.textContent = `run ${run.run_id} · script ${run.script_id} · generation ${run.library_generation} · ${run.duration_ms} ms · ${analystEvidenceText(run.evidence_summary)}`;
        analystElements.resultBadge.dataset.kind = run.ok ? '' : 'error';
        analystElements.resultBadge.textContent = run.outcome.replaceAll('_', ' ');
        // The result or error and every log entry are whole: the text in the
        // shared code view, which mounts only the rows near view, and the log
        // a page of entries at a time.
        analystResultView?.dispose();
        analystResultView = createCodeView({text: run.ok ? run.result_text || '(undefined)' : run.error,
          syntax: codeViewSyntax(run.ok && run.result_text ? 'json' : 'text'), label: run.ok ? 'Analyst result' : 'Analyst error',
          className: 'analyst-result-code', wrap: true});
        const nodes = [analystResultView.box];
        if (run.logs.length) {
          const logs = document.createElement('div'); logs.className = 'analyst-log-list';
          const appendLogs = () => {
            logs.querySelector('.analyst-show-more')?.remove();
            for (const log of run.logs.slice(logs.childElementCount, state.analystLogsShown)) {
              const row = document.createElement('div'); row.className = 'analyst-log-row'; row.dataset.level = log.level; row.tabIndex = -1;
              row.textContent = `${log.level}: ${log.text}`; logs.append(row);
            }
            if (logs.childElementCount < run.logs.length) logs.append(analystShowMore(run.logs.length - logs.childElementCount, 'log entries', () => {
              state.analystLogsShown += ANALYST_LIST_PAGE; appendLogs();
            }, logs, '.analyst-log-row'));
          };
          appendLogs();
          nodes.push(logs);
        }
        if (run.result_truncated || run.logs_truncated) nodes.push(textElement('p', 'experiment-privacy',
          `${run.result_truncated ? 'The result' : 'A log entry'} could not be serialized; those values are marked.`));
        analystElements.result.replaceChildren(...nodes);
      }

      function analystEvidenceText(summary) {
        if (!summary) return 'no evidence read';
        const included = summary.included ?? {};
        const parts = [[included.events, 'event'], [included.artifacts, 'artifact'], [included.trace_edges, 'trace edge'],
          [included.signal_profiles, 'signal profile']].filter(([count]) => count)
          .map(([count, noun]) => `${count.toLocaleString()} ${noun}${count === 1 ? '' : 's'}`);
        if (included.selected_artifact_bytes) parts.push(`${formatByteSize(included.selected_artifact_bytes)} of artifact bytes`);
        const unreadable = summary.unreadable_event_lines ?? 0;
        return `read ${parts.join(', ') || 'no records'}${unreadable
          ? `, not ${unreadable.toLocaleString()} unreadable event ${unreadable === 1 ? 'line' : 'lines'}` : ''}`;
      }

      function renderAnalystHistory() {
        if (!state.analystRuns.some(run => run.run_id === state.analystSelectedRunId)) {
          state.analystSelectedRunId = state.analystRuns[0]?.run_id ?? null;
        }
        const count = state.analystRuns.length;
        analystElements.historyBadge.textContent = `${count.toLocaleString()} ${count === 1 ? 'run' : 'runs'}`;
        analystElements.historyBadge.dataset.kind = count ? '' : 'offline';
        // Every run is kept; the list shows them a page at a time, newest
        // first, and always reaches the selected run.
        const selectedAt = state.analystRuns.findIndex(run => run.run_id === state.analystSelectedRunId);
        state.analystHistoryShown = Math.max(state.analystHistoryShown, selectedAt + 1);
        const shown = state.analystRuns.slice(0, state.analystHistoryShown);
        if (!count) analystElements.history.replaceChildren(
          emptyListboxOption('analyst-empty', 'Run a saved script to see results and logs.')
        );
        else analystElements.history.replaceChildren(...shown.map(run => {
          const row = document.createElement('button'); row.type = 'button'; row.className = 'analyst-history-row';
          row.setAttribute('role', 'option'); row.setAttribute('aria-selected', String(run.run_id === state.analystSelectedRunId));
          row.tabIndex = run.run_id === state.analystSelectedRunId ? 0 : -1;
          const outcome = textElement('strong', '', run.pending ? ANALYST_RUN_PHASES[run.phase].toLowerCase() : run.outcome.replaceAll('_', ' '));
          if (!run.pending && !run.ok) outcome.dataset.kind = 'error';
          row.append(textElement('span', '', run.file_name), outcome,
            textElement('small', '', `run ${run.run_id} · script ${run.script_id} · generation ${run.library_generation} · ${analystEvidenceText(run.evidence_summary)}${run.completed_at_ms ? ` · ${new Date(run.completed_at_ms).toLocaleTimeString()}` : ''}`));
          row.addEventListener('click', () => {
            if (state.analystSelectedRunId !== run.run_id) state.analystLogsShown = ANALYST_LIST_PAGE;
            state.analystSelectedRunId = run.run_id; renderAnalystHistory();
          });
          row.addEventListener('keydown', event => {
            if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            const rows = [...analystElements.history.querySelectorAll('.analyst-history-row')];
            const index = rows.indexOf(row);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
              : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
            rows[next].click(); analystElements.history.querySelectorAll('.analyst-history-row')[next]?.focus();
          });
          return row;
        }));
        analystElements.historyMore.replaceChildren(...(shown.length < count ? [analystShowMore(count - shown.length, 'older runs', () => {
          state.analystHistoryShown += ANALYST_LIST_PAGE; renderAnalystHistory();
        }, analystElements.history, '.analyst-history-row')] : []));
        renderAnalystResult(state.analystRuns.find(run => run.run_id === state.analystSelectedRunId) ?? null);
      }

      /** A Show more control for a paged list: `more` shows the next page,
       * after which the first newly shown row in `list` takes focus. */
      function analystShowMore(remaining, noun, more, list, rowSelector) {
        const button = document.createElement('button'); button.type = 'button'; button.className = 'secondary-button analyst-show-more';
        button.textContent = `Show ${Math.min(remaining, ANALYST_LIST_PAGE).toLocaleString()} more ${noun} (${remaining.toLocaleString()} not shown)`;
        button.addEventListener('click', () => {
          const position = list.querySelectorAll(rowSelector).length;
          more();
          list.querySelectorAll(rowSelector)[position]?.focus();
        });
        return button;
      }

      function renderLocalAnalyst() {
        if (!analystElements.tree) return;
        const firstUse = state.localAnalyst.files.length === 0 && state.localAnalyst.folders.length === 1;
        analystElements.editorEmpty.parentElement?.parentElement?.setAttribute('data-state', firstUse ? 'empty' : 'ready');
        analystElements.reload.disabled = state.localAnalystSaving || state.localAnalystRefreshing;
        analystElements.reload.hidden = !state.localAnalystLoadFailed && !state.localAnalystNeedsReload &&
          (state.localAnalystSaving || !state.localAnalystPendingSave);
        analystElements.generation.textContent = `Generation ${state.localAnalyst.generation}`;
        const fileCount = state.localAnalyst.files.length, folderCount = state.localAnalyst.folders.length;
        analystElements.fileCount.textContent = `${fileCount.toLocaleString()} ${fileCount === 1 ? 'file' : 'files'}`;
        analystElements.folderUsage.textContent = folderCount.toLocaleString();
        analystElements.fileUsage.textContent = fileCount.toLocaleString();
        analystElements.contentUsage.textContent = formatByteSize(state.localAnalyst.files.reduce((sum, file) => sum + file.content_bytes, 0));
        const deepest = analystIndex().deepest;
        analystElements.depthUsage.textContent = `${deepest.toLocaleString()} ${deepest === 1 ? 'level' : 'levels'}`;
        analystElements.notice.dataset.kind = state.localAnalystStatus;
        analystElements.notice.textContent = state.localAnalystMessage;
        analystElements.newFolder.disabled = state.localAnalystSaving;
        analystElements.newScript.disabled = state.localAnalystSaving;
        analystElements.newNote.disabled = state.localAnalystSaving;
        renderAnalystTree();
        renderAnalystFolderForm();
        renderAnalystEditor();
        renderAnalystExecution();
        renderAnalystHistory();
      }
