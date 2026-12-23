// The Analyst screen's actions: creating, saving and deleting folders and
// files, and running a script with its progress tick and Cancel. Declarations
// only: loading it uses nothing that app.js or a later script defines.

      async function createAnalystFolder() {
        if (!analystMayLeaveDraft()) return false;
        const parentId = state.analystSelectedFolderId;
        const name = analystUniqueName(parentId, 'New folder');
        const folder = {id: analystNextId(state.localAnalyst.folders), name, parent_id: parentId};
        if (await replaceLocalAnalyst([...state.localAnalyst.folders, folder], state.localAnalyst.files, `Folder “${name}” created.`)) {
          state.analystSelectedFolderId = folder.id;
          state.analystSelectedFileId = null;
          state.analystExpandedFolderIds.add(parentId);
          state.analystExpandedFolderIds.add(folder.id);
          state.analystFolderDraftId = null;
          renderLocalAnalyst();
          requestAnimationFrame(() => { analystElements.folderName.focus(); analystElements.folderName.select(); });
        }
      }

      async function createAnalystFile(kind) {
        if (!analystMayLeaveDraft()) return false;
        const folderId = state.analystSelectedFolderId;
        const script = kind === 'analyst-script';
        const name = analystUniqueName(folderId, script ? 'inspect evidence.js' : 'research notes.md');
        const file = {
          id: analystNextId(state.localAnalyst.files), folder_id: folderId, name, kind,
          language: script ? 'javascript' : 'markdown',
          content: script ? "const events = WB.Node.Evidence.events();\nconsole.info('events', events.length);\nreturn {event_count: events.length};" : ''
        };
        if (await replaceLocalAnalyst(state.localAnalyst.folders, [...state.localAnalyst.files, file], `${script ? 'Script' : 'Scratchpad'} “${name}” created.`)) {
          state.analystSelectedFileId = file.id;
          state.analystExpandedFolderIds.add(folderId);
          state.analystDraftDirty = false;
          renderLocalAnalyst();
          requestAnimationFrame(() => { analystElements.name.focus(); analystElements.name.select(); });
        }
      }

      async function saveAnalystFolder() {
        if (!state.analystFolderDirty) return false;
        const folder = analystFolder();
        if (!folder || folder.id === 1) return;
        if (JSON.stringify(folder) !== JSON.stringify(state.analystFolderBase)) {
          state.localAnalystNeedsReload = true;
          setAnalystNotice('conflict', 'The folder draft no longer matches its saved owner. Copy any edits you need, discard changes and Retry load.');
          return false;
        }
        const replacement = {...folder, name: analystElements.folderName.value.trim(),
          parent_id: Number(analystElements.folderParent.value)};
        const folders = state.localAnalyst.folders.map(candidate => candidate.id === folder.id ? replacement : candidate);
        if (await replaceLocalAnalyst(folders, state.localAnalyst.files, `Folder “${replacement.name}” saved.`)) {
          state.analystFolderDirty = false;
          state.analystFolderDraftId = null;
          state.analystExpandedFolderIds.add(replacement.parent_id);
          renderLocalAnalyst();
        }
      }

      async function saveAnalystFile() {
        if (!state.analystDraftDirty) return false;
        const file = analystFile();
        if (!file) return false;
        if (analystElements.editorForm.dataset.fileId !== String(file.id) ||
            file.created_at_ms !== state.analystDraftBase?.created_at_ms ||
            JSON.stringify(analystFileInput(file)) !== JSON.stringify(analystFileInput(state.analystDraftBase))) {
          state.localAnalystNeedsReload = true;
          setAnalystNotice('conflict', 'The file draft no longer matches its saved owner. Copy any edits you need, discard changes and Retry load.');
          return false;
        }
        if (state.analystFolderDirty && Number(analystElements.folder.value) !== state.analystSelectedFolderId) {
          setAnalystNotice('conflict', 'Save or discard the folder changes before moving this file. Both drafts remain here.');
          return false;
        }
        const kind = analystElements.kind.value;
        const replacement = {
          ...file,
          folder_id: Number(analystElements.folder.value),
          name: analystElements.name.value.trim(),
          kind,
          language: kind === 'analyst-script' ? 'javascript' : analystElements.language.value,
          content: analystElements.content.value
        };
        const files = state.localAnalyst.files.map(candidate => candidate.id === file.id ? replacement : candidate);
        if (await replaceLocalAnalyst(state.localAnalyst.folders, files, `File “${replacement.name}” saved.`)) {
          state.analystSelectedFolderId = replacement.folder_id;
          state.analystExpandedFolderIds.add(replacement.folder_id);
          state.analystDraftDirty = false;
          renderLocalAnalyst();
          return true;
        }
        return false;
      }

      async function deleteAnalystFile() {
        if (!analystMayLeaveDraft()) return false;
        const file = analystFile();
        if (!file) return;
        if (state.analystDeleteFileId !== file.id) {
          state.analystDeleteFileId = file.id;
          setAnalystNotice('ready', 'Select Delete again to remove this local file.');
          renderLocalAnalyst();
          return;
        }
        if (await replaceLocalAnalyst(state.localAnalyst.folders,
          state.localAnalyst.files.filter(candidate => candidate.id !== file.id), `File “${file.name}” deleted.`)) {
          state.analystSelectedFileId = null;
          state.analystDeleteFileId = null;
          state.analystDraftDirty = false;
          renderLocalAnalyst();
        }
      }

      async function deleteAnalystFolder() {
        if (!analystMayLeaveDraft()) return false;
        const folder = analystFolder();
        if (!folder || folder.id === 1) return;
        const hasContents = state.localAnalyst.folders.some(candidate => candidate.parent_id === folder.id) ||
          state.localAnalyst.files.some(file => file.folder_id === folder.id);
        if (hasContents) { setAnalystNotice('error', 'Move or delete this folder’s contents first.'); renderLocalAnalyst(); return; }
        if (state.analystDeleteFolderId !== folder.id) {
          state.analystDeleteFolderId = folder.id;
          setAnalystNotice('ready', 'Select Delete empty folder again to confirm.');
          renderLocalAnalyst();
          return;
        }
        if (await replaceLocalAnalyst(state.localAnalyst.folders.filter(candidate => candidate.id !== folder.id),
          state.localAnalyst.files, `Folder “${folder.name}” deleted.`)) {
          state.analystSelectedFolderId = folder.parent_id ?? 1;
          state.analystDeleteFolderId = null;
          state.analystFolderDirty = false;
          renderLocalAnalyst();
        }
      }

      async function runLocalAnalystScript() {
        const file = analystFile();
        if (!file || file.kind !== 'analyst-script' || state.analystRunPending) return;
        const refusal = analystRunRefusal();
        showAnalystRunRefusal(refusal && {...refusal, fileId: file.id});
        if (refusal) return;
        try {
          const run = {
            action: 'run_local_analyst_script', protocol_version: 2,
            run_id: state.analystNextRunId++, script_id: file.id,
            library_generation: state.localAnalyst.generation, source: file.content,
            variables: analystVariables(), confirmed: true,
            confirmed_sensitive: Boolean(selectedAnalystArtifact()?.sensitive && analystElements.includeSelected.checked &&
              analystElements.confirmSensitive.checked)
          };
          const reader = new AbortController();
          const reading = buildAnalystEvidence(reader.signal, text => { state.analystReading = text; });
          state.analystReader = reader;
          state.analystReading = '';
          state.analystRunPending = true;
          state.analystActiveRunId = run.run_id;
          const pending = {
            run_id: run.run_id,
            script_id: run.script_id,
            library_generation: run.library_generation,
            evidence_summary: null,
            file_name: file.name,
            pending: true,
            phase: 'reading'
          };
          state.analystRuns.unshift(pending);
          state.analystSelectedRunId = run.run_id;
          state.analystLogsShown = ANALYST_LIST_PAGE;
          state.analystRunStartedAt = performance.now();
          analystRunTick(run.run_id);
          renderLocalAnalyst();
          let evidence, content;
          try {
            evidence = await reading;
            content = await analystRunBody(run, evidence);
            reader.signal.throwIfAborted();
          } catch (error) {
            if (reader.signal.aborted) throw error;
            throw new Error(`The stored evidence could not be read: ${error.message}. The script did not start.`);
          }
          state.analystReader = null;
          state.analystReading = null;
          pending.evidence_summary = evidence.summary;
          pending.phase = 'sending';
          showAnalystRunProgress(run.run_id);
          renderLocalAnalyst();
          const sender = state.analystSender = new AbortController();
          const response = await fetch('/api/local-analyst/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: content, signal: sender.signal
          });
          state.analystSender = null;
          const body = await response.json();
          if (!response.ok) throw new Error(body.error || `Analyst runner returned ${response.status}`);
          if (!isLocalAnalystResult(body, run)) throw new TypeError('The analyst runner returned a malformed or mismatched result.');
          Object.assign(pending, body, {pending: false, file_name: file.name, completed_at_ms: Date.now()});
          setAnalystNotice(body.ok ? 'ready' : 'error', body.ok
            ? `Run ${body.run_id} completed in ${body.duration_ms} ms without changing captured evidence.`
            : `Run ${body.run_id} ${body.outcome.replaceAll('_', ' ')}: ${body.error}`);
        } catch (error) {
          const pending = state.analystRuns.find(run => run.run_id === state.analystActiveRunId);
          const unread = state.analystReader?.signal.aborted === true;
          const cancelled = unread || state.analystSender?.signal.aborted === true;
          const message = unread ? 'Cancelled while its evidence was read. The script did not start.'
            : cancelled ? 'Cancelled while it was sent to the runner. There is no result.' : error.message;
          if (pending) Object.assign(pending, {
            pending: false, ok: false, outcome: cancelled ? 'cancelled' : 'failed', result_type: 'error', result_text: '',
            result_truncated: false, logs: [], logs_truncated: false, duration_ms: 0,
            error: message, completed_at_ms: Date.now()
          });
          setAnalystNotice(cancelled ? 'ready' : 'error', cancelled ? `Run ${state.analystActiveRunId}: ${message}` : `Analyst run failed: ${message}`);
        } finally {
          state.analystReader = null;
          state.analystSender = null;
          state.analystReading = null;
          state.analystRunPending = false;
          state.analystRunStartedAt = null;
          state.analystActiveRunId = null;
          state.analystCancelRunId = null;
          analystElements.confirm.checked = false;
          analystElements.confirmSensitive.checked = false;
          await refreshLocalAnalyst();
          renderLocalAnalyst();
        }
      }

      // What a run waits for: its evidence, its way to the runner, or its script.
      const ANALYST_RUN_PHASES = {reading: 'Reading evidence', sending: 'Sending', running: 'Running'};
      function analystRunPhaseText(run) {
        return run.phase === 'reading' ? `Run ${run.run_id} is reading the stored evidence`
          : run.phase === 'sending' ? `Run ${run.run_id} is being sent to the runner. Its script has not started`
            : `Run ${run.run_id} is running in a fresh isolated helper process`;
      }

      // A run has no deadline, so the notice counts its seconds until it
      // settles or is cancelled.
      function analystRunTick(runId) {
        if (state.analystActiveRunId !== runId || state.analystRunStartedAt === null) return;
        showAnalystRunProgress(runId);
        void checkAnalystRunStarted(runId);
        setTimeout(() => analystRunTick(runId), 1000);
      }

      // The runner knows a run once its whole request arrived and was checked,
      // and names it from then on. Until it does, the run is still being sent.
      async function checkAnalystRunStarted(runId) {
        const run = state.analystRuns.find(candidate => candidate.run_id === runId);
        if (run?.phase !== 'sending') return;
        try {
          const {response, body} = await analystReadJSON('/api/local-analyst/runner', {cache: 'no-store'});
          if (!response.ok || !isLocalAnalystRunner(body) || body.active_run_id !== runId || !run.pending) return;
          run.phase = 'running';
          showAnalystRunProgress(runId);
          renderAnalystHistory();
        } catch { /* The next tick asks again. */ }
      }

      function showAnalystRunProgress(runId) {
        if (state.analystCancelRunId === runId) return;
        const run = state.analystRuns.find(candidate => candidate.run_id === runId);
        if (!run?.pending) return;
        const seconds = Math.floor((performance.now() - state.analystRunStartedAt) / 1000);
        setAnalystNotice('running', `${analystRunPhaseText(run)}${state.analystReading ? ` · ${state.analystReading}` : ''} · ${seconds} s. Cancel stops it.`);
      }

      // A requested cancellation is state, so a render while the run is
      // pending cannot re-enable Cancel for the same run.
      async function cancelLocalAnalystScript() {
        const runId = state.analystActiveRunId;
        if (!runId || state.analystCancelRunId === runId) return;
        state.analystCancelRunId = runId;
        setAnalystNotice('running', `Cancelling analyst run ${runId}…`);
        renderAnalystExecution();
        // Nothing reached the runner yet, so there is only this read to stop.
        if (state.analystReader) { state.analystReader.abort(); return; }
        try {
          const response = await fetch('/api/local-analyst/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify({action: 'cancel_local_analyst_script', run_id: runId})
          });
          const body = await response.json();
          if (!response.ok || body.ok !== true || body.run_id !== runId || body.cancel_requested !== true) {
            throw new Error(body.error || 'The runner rejected cancellation.');
          }
        } catch {
          // The runner knows a run only once its whole request arrived and was
          // checked, which takes a while for a large one. Until then ending the
          // request is what stops it, and a runner started meanwhile ends with
          // it. A run whose answer began is over: its result says how it ended.
          if (state.analystActiveRunId === runId) state.analystSender?.abort();
        }
      }
