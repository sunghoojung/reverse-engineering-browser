// The local Analyst workspace's model: document and runner validation, the
// folder and file index, drafts and unsaved-work guards, and its reads,
// replacements and selection. Declarations only: loading it uses nothing that
// app.js or a later script defines.

      const analystExactKeys = (value, keys) => isPlainObject(value) &&
        Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));

      // Accept legacy results and only the bounded failure annotation this API emits.
      function resultHasOptionalReason(value, keys, code, phase = null) {
        const annotated = isPlainObject(value) && (Object.hasOwn(value, 'code') || Object.hasOwn(value, 'details'));
        if (!annotated) return analystExactKeys(value, keys);
        return value.ok === false && value.code === code &&
          analystExactKeys(value, [...keys, 'code', 'details']) &&
          analystExactKeys(value.details, phase === null ? [] : ['phase']) &&
          (phase === null || value.details.phase === phase);
      }

      function isLocalAnalystWorkspace(workspace) {
        const expectedLimits = emptyLocalAnalystWorkspace().limits;
        if (!analystExactKeys(workspace, ['contract_version', 'document_kind', 'generation', 'updated_at_ms',
          'folders', 'files', 'limits']) || workspace.contract_version !== 1 ||
          workspace.document_kind !== 'local-analyst-workspace' ||
          !isSafeIntegerInRange(workspace.generation, 0, Number.MAX_SAFE_INTEGER) ||
          !isSafeIntegerInRange(workspace.updated_at_ms, 0, Number.MAX_SAFE_INTEGER) ||
          !isPlainObject(workspace.limits) || Object.keys(workspace.limits).length !== Object.keys(expectedLimits).length ||
          Object.keys(expectedLimits).some(key => workspace.limits[key] !== expectedLimits[key]) ||
          !Array.isArray(workspace.folders) || workspace.folders.length < 1 ||
          !Array.isArray(workspace.files)) return false;
        const validName = name => isBoundedText(name, 128) && name.trim() === name && name.length > 0 &&
          !name.includes('/') && !/[\x00-\x1f\x7f]/u.test(name);
        const folders = new Map();
        for (const folder of workspace.folders) {
          if (!analystExactKeys(folder, ['id', 'name', 'parent_id']) ||
            !isSafeIntegerInRange(folder.id, 1, Number.MAX_SAFE_INTEGER) || folders.has(folder.id) ||
            !validName(folder.name) || (folder.parent_id !== null &&
              !isSafeIntegerInRange(folder.parent_id, 1, Number.MAX_SAFE_INTEGER))) return false;
          folders.set(folder.id, folder);
        }
        const root = folders.get(1);
        if (!root || root.name !== 'Analyst Workspace' || root.parent_id !== null ||
          [...folders.values()].some(folder => folder.id !== 1 && folder.parent_id === null)) return false;
        // A walk toward the root stops at a folder already reached, so a
        // hierarchy of any depth is checked in linear time.
        const reached = new Set();
        for (const folder of folders.values()) {
          const walked = new Set();
          let current = folder;
          while (!reached.has(current.id)) {
            if (walked.has(current.id)) return false;
            walked.add(current.id);
            if (current.parent_id === null) break;
            if (!folders.has(current.parent_id)) return false;
            current = folders.get(current.parent_id);
          }
          walked.forEach(id => reached.add(id));
        }
        const siblingNames = new Set();
        for (const folder of folders.values()) {
          const key = `${folder.parent_id ?? 'root'}\u0000${folder.name.toLocaleLowerCase()}`;
          if (siblingNames.has(key)) return false;
          siblingNames.add(key);
        }
        const fileIds = new Set();
        for (const file of workspace.files) {
          if (!analystExactKeys(file, ['id', 'folder_id', 'name', 'kind', 'language', 'content',
            'content_bytes', 'created_at_ms', 'updated_at_ms']) ||
            !isSafeIntegerInRange(file.id, 1, Number.MAX_SAFE_INTEGER) || fileIds.has(file.id) ||
            !folders.has(file.folder_id) || !validName(file.name) ||
            !['analyst-script', 'scratchpad'].includes(file.kind) ||
            !['javascript', 'json', 'markdown', 'text'].includes(file.language) ||
            (file.kind === 'analyst-script' && file.language !== 'javascript') ||
            typeof file.content !== 'string' || /[\x00-\x08\x0b\x0c\x0e-\x1f]/u.test(file.content) ||
            file.content_bytes !== utf8ByteLength(file.content) ||
            !isSafeIntegerInRange(file.created_at_ms, 0, Number.MAX_SAFE_INTEGER) ||
            !isSafeIntegerInRange(file.updated_at_ms, file.created_at_ms, Number.MAX_SAFE_INTEGER)) return false;
          const key = `${file.folder_id}\u0000${file.name.toLocaleLowerCase()}`;
          if (siblingNames.has(key)) return false;
          siblingNames.add(key);
          fileIds.add(file.id);
        }
        return workspace.generation !== 0 || (workspace.updated_at_ms === 0 && workspace.files.length === 0 &&
          workspace.folders.length === 1);
      }

      function isLocalAnalystRunner(runner) {
        const limits = emptyLocalAnalystWorkspace().limits;
        return analystExactKeys(runner, ['protocol_version', 'available', 'active_run_id', 'limits']) &&
          runner.protocol_version === 1 && typeof runner.available === 'boolean' &&
          (runner.active_run_id === null || isSafeIntegerInRange(runner.active_run_id, 1, Number.MAX_SAFE_INTEGER)) &&
          isPlainObject(runner.limits) && Object.keys(runner.limits).length === Object.keys(limits).length &&
          Object.keys(limits).every(key => runner.limits[key] === limits[key]);
      }

      function isLocalAnalystResult(result, run) {
        const code = result?.outcome === 'cancelled' ? 'cancelled' : 'application_failed';
        if (!resultHasOptionalReason(result, ['protocol_version', 'run_id', 'script_id', 'library_generation', 'ok',
          'outcome', 'result_type', 'result_text', 'result_truncated', 'logs', 'logs_truncated',
          'duration_ms', 'error'], code, 'worker') || result.protocol_version !== 1 || result.run_id !== run.run_id ||
          result.script_id !== run.script_id || result.library_generation !== run.library_generation ||
          typeof result.ok !== 'boolean' || !['completed', 'failed', 'cancelled'].includes(result.outcome) ||
          result.ok !== (result.outcome === 'completed') || !isBoundedText(result.result_type, 64) ||
          typeof result.result_text !== 'string' || typeof result.result_truncated !== 'boolean' ||
          !Array.isArray(result.logs) || typeof result.logs_truncated !== 'boolean' ||
          !isSafeIntegerInRange(result.duration_ms, 0, Number.MAX_SAFE_INTEGER) || typeof result.error !== 'string' ||
          (result.ok ? result.error.length !== 0 : result.error.length === 0)) return false;
        return result.logs.every(log => analystExactKeys(log, ['level', 'text']) &&
          ['log', 'info', 'warn', 'error'].includes(log.level) && typeof log.text === 'string');
      }

      // The library's folders and files by ID and by parent, with each
      // folder's sort path, built once for each loaded library (it is only
      // ever replaced whole), so the tree and folder lists of a library of any
      // size cost linear time.
      let analystIndexFor = null, analystIndexValue = null;
      function analystIndex() {
        if (analystIndexFor === state.localAnalyst) return analystIndexValue;
        const folders = new Map(), children = new Map(), files = new Map(), paths = new Map(), depths = new Map();
        const listed = (map, key) => map.get(key) ?? map.set(key, []).get(key);
        for (const folder of state.localAnalyst.folders) folders.set(folder.id, folder);
        for (const folder of state.localAnalyst.folders) if (folder.parent_id !== null) listed(children, folder.parent_id).push(folder);
        for (const file of state.localAnalyst.files) listed(files, file.folder_id).push(file);
        const byName = (left, right) => left.name.localeCompare(right.name);
        children.forEach(list => list.sort(byName)); files.forEach(list => list.sort(byName));
        let deepest = 0;
        const pending = state.localAnalyst.folders.filter(folder => folder.parent_id === null);
        pending.forEach(folder => { paths.set(folder.id, folder.name); depths.set(folder.id, 0); });
        while (pending.length) {
          const folder = pending.pop();
          for (const child of children.get(folder.id) ?? []) {
            const depth = depths.get(folder.id) + 1;
            paths.set(child.id, `${paths.get(folder.id)}/${child.name}`); depths.set(child.id, depth);
            deepest = Math.max(deepest, depth);
            pending.push(child);
          }
        }
        analystIndexFor = state.localAnalyst;
        analystIndexValue = {folders, children, files, paths, depths, deepest};
        return analystIndexValue;
      }

      function analystFolder(folderId = state.analystSelectedFolderId) {
        return analystIndex().folders.get(folderId) ?? null;
      }

      function analystFile(fileId = state.analystSelectedFileId) {
        return state.localAnalyst.files.find(file => file.id === fileId) ?? null;
      }

      function analystFolderLineage(folderId) {
        const lineage = [];
        const seen = new Set();
        let folder = analystFolder(folderId);
        while (folder && !seen.has(folder.id)) {
          lineage.unshift(folder);
          seen.add(folder.id);
          folder = folder.parent_id === null ? null : analystFolder(folder.parent_id);
        }
        return lineage;
      }

      function analystDescendantIds(folderId) {
        const {children} = analystIndex(), descendants = new Set(), pending = [folderId];
        while (pending.length) {
          for (const folder of children.get(pending.pop()) ?? []) { descendants.add(folder.id); pending.push(folder.id); }
        }
        return descendants;
      }

      function analystNextId(values) {
        return values.reduce((maximum, value) => Math.max(maximum, value.id), 0) + 1;
      }

      function analystUniqueName(folderId, base) {
        const names = new Set([
          ...state.localAnalyst.folders.filter(folder => folder.parent_id === folderId).map(folder => folder.name.toLocaleLowerCase()),
          ...state.localAnalyst.files.filter(file => file.folder_id === folderId).map(file => file.name.toLocaleLowerCase())
        ]);
        let name = base;
        for (let suffix = 2; names.has(name.toLocaleLowerCase()); suffix += 1) name = `${base} ${suffix}`;
        return name;
      }

      function setAnalystNotice(kind, message) {
        state.localAnalystNoticeRevision = (state.localAnalystNoticeRevision ?? 0) + 1;
        state.localAnalystStatus = kind;
        state.localAnalystMessage = message;
        analystElements.notice.dataset.kind = kind;
        analystElements.notice.textContent = message;
      }

      function analystReplacement(folders = state.localAnalyst.folders, files = state.localAnalyst.files) {
        return {
          action: 'replace_local_analyst_workspace',
          expected_generation: state.localAnalyst.generation,
          folders: folders.map(folder => ({id: folder.id, name: folder.name, parent_id: folder.parent_id})),
          files: files.map(file => ({
            id: file.id, folder_id: file.folder_id, name: file.name, kind: file.kind,
            language: file.language, content: file.content
          }))
        };
      }

      function analystFileInput(file) {
        return file ? {id: file.id, folder_id: file.folder_id, name: file.name, kind: file.kind,
          language: file.language, content: file.content} : null;
      }

      function analystWorkspaceContents(workspace) {
        return JSON.stringify({
          folders: workspace.folders.map(folder => ({id: folder.id, name: folder.name, parent_id: folder.parent_id}))
            .sort((left, right) => left.id - right.id),
          files: workspace.files.map(analystFileInput).sort((left, right) => left.id - right.id)
        });
      }

      function analystFileDraft() {
        const file = analystFile();
        return file ? {...analystFileInput(file), folder_id: Number(analystElements.folder.value),
          name: analystElements.name.value.trim(), kind: analystElements.kind.value,
          language: analystElements.kind.value === 'analyst-script' ? 'javascript' : analystElements.language.value,
          content: analystElements.content.value} : null;
      }

      function analystFolderDraft() {
        const folder = analystFolder();
        return folder ? {...folder, name: analystElements.folderName.value.trim(),
          parent_id: folder.id === 1 ? null : Number(analystElements.folderParent.value)} : null;
      }

      function analystHasUnsavedWork() {
        return state.analystDraftDirty || state.analystFolderDirty || state.localAnalystSaving ||
          Boolean(state.localAnalystPendingSave);
      }

      // Every unsaved draft and unconfirmed save in this document. The native
      // shell asks before it closes the window or replaces this document; a
      // browser asks through beforeunload. A script that stopped before the
      // notebook mounted throws here, which the native shell reports as unknown.
      function hasUnsavedWork() {
        return Boolean(analystHasUnsavedWork() || state.collectionDraftDirty || state.collectionFolderDirty ||
          state.apiCollectionSaving || (typeof investigationNotebook === 'object' && investigationNotebook.hasUnsavedWork()));
      }

      function guardUnsavedWorkUnload(event) {
        if (!hasUnsavedWork()) return;
        event.preventDefault();
        event.returnValue = '';
      }

      // No deadline or size limit: the library grows with the researcher's
      // files, and the backend can be slow to answer while long analyses hold
      // its readers. A write whose transport fails is reconciled against the
      // stored generation, never retried.
      async function analystReadJSON(path, options = {}) {
        const response = await fetch(path, options);
        if (response.status === 304) return {response, body: null};
        const bytes = new Uint8Array(await response.arrayBuffer());
        return {response, body: JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes))};
      }

      function admitAnalystWorkspace({response, body}, confirmed = false) {
        if (body.generation < state.localAnalyst.generation) throw new Error('An older workspace generation was returned');
        const file = body.files.find(item => item.id === state.analystSelectedFileId);
        const folder = body.folders.find(item => item.id === state.analystSelectedFolderId);
        const savedFileDraft = confirmed && state.analystDraftDirty &&
          JSON.stringify(analystFileDraft()) === JSON.stringify(analystFileInput(file));
        const savedFolderDraft = confirmed && state.analystFolderDirty &&
          JSON.stringify(analystFolderDraft()) === JSON.stringify(folder);
        const changedFile = state.analystDraftDirty && !savedFileDraft && (!file ||
          file.created_at_ms !== state.analystDraftBase?.created_at_ms ||
          JSON.stringify(analystFileInput(file)) !== JSON.stringify(analystFileInput(state.analystDraftBase)));
        const changedFolder = state.analystFolderDirty && !savedFolderDraft && JSON.stringify(folder) !== JSON.stringify(state.analystFolderBase);
        if (changedFile || changedFolder) {
          state.localAnalystNeedsReload = true;
          state.localAnalystEtag = null;
          setAnalystNotice('conflict', 'The edited file or folder changed in another window. Your draft and its original saved version remain here. Copy any edits you need, then choose Discard changes and Retry load before saving.');
          return false;
        }
        if (savedFileDraft) state.analystDraftDirty = false;
        if (savedFolderDraft) state.analystFolderDirty = false;
        state.localAnalyst = body;
        // Names live in this library; a newer admitted generation refreshes them.
        globalThis.RebEvidenceNames?.observeLibrary(body, response.headers.get('ETag'));
        state.localAnalystLoaded = true;
        state.localAnalystLoadFailed = false;
        state.localAnalystNeedsReload = false;
        state.localAnalystEtag = response.headers.get('ETag');
        if (!analystFolder()) state.analystSelectedFolderId = 1;
        if (!analystFile()) state.analystSelectedFileId = null;
        return true;
      }

      function reconcileAnalystSave(answer) {
        const {body} = answer, pending = state.localAnalystPendingSave;
        if (!pending) return null;
        if (body.generation < pending.request.expected_generation) throw new Error('Recovery returned an older generation');
        const contents = analystWorkspaceContents(body);
        if (contents === pending.contents && (body.generation > pending.request.expected_generation ||
            pending.contents === pending.baseContents)) {
          state.localAnalystPendingSave = null;
          const admitted = admitAnalystWorkspace(answer, true);
          if (admitted) setAnalystNotice('ready', `${pending.message} Saved contents verified by reloading generation ${body.generation}.`);
          return admitted;
        }
        if (body.generation === pending.request.expected_generation && contents === pending.baseContents) {
          // A delayed original write and a deliberate retry still use this same
          // expected generation. Compare-and-swap can commit only one of them.
          state.localAnalystPendingSave = null;
          const admitted = admitAnalystWorkspace(answer);
          if (admitted) setAnalystNotice('error', pending.refusal
            ? `Not saved: ${pending.refusal}. The saved files are unchanged and your draft is kept.`
            : `Save could not be confirmed: ${pending.reason || 'acknowledgement unavailable'}. Reload still shows the original generation; your draft is retained. An explicit retry will use the same generation check.`);
          return false;
        }
        state.localAnalystPendingSave = null;
        state.localAnalystNeedsReload = true;
        state.localAnalystEtag = null;
        setAnalystNotice('conflict', `${pending.refusal ? `Not saved: ${pending.refusal}.` : 'The workspace changed while this save was unconfirmed.'} Your draft and its original saved version remain here. Copy any edits you need, then discard changes and Retry load. Nothing was retried.`);
        return false;
      }

      async function refreshLocalAnalyst(force = false) {
        if (state.localAnalystRefreshing || state.localAnalystSaving || location.protocol === 'file:') return false;
        state.localAnalystRefreshing = true;
        const version = state.localAnalystVersion;
        // Only a first load, an asked-for one, or one that recovers from a
        // failure says what it loaded. The re-check after a run or a visit
        // keeps the notice that is there, such as the run's outcome.
        const receipt = force || state.localAnalystEtag === null;
        if (!state.localAnalystLoaded) setAnalystNotice('loading', 'Loading the local analyst workspace…');
        const noticeRevision = state.localAnalystNoticeRevision ?? 0;
        let loaded = false;
        try {
          try {
            const headers = !force && !state.localAnalystPendingSave && !state.localAnalystNeedsReload && state.localAnalystEtag
              ? {'If-None-Match': state.localAnalystEtag} : {};
            const answer = await analystReadJSON('/api/local-analyst', {cache: 'no-store', headers}), {response, body} = answer;
            if (version !== state.localAnalystVersion) return false;
            if (response.status === 304) {
              if (!headers['If-None-Match']) throw new Error('Recovery returned no workspace contents');
              loaded = true;
              state.localAnalystLoadFailed = false;
            } else {
              if (!response.ok) throw new Error(`Analyst workspace store returned ${response.status}`);
              if (!isLocalAnalystWorkspace(body)) throw new TypeError('Malformed analyst workspace response');
              if (state.localAnalystPendingSave) loaded = reconcileAnalystSave(answer);
              else if (admitAnalystWorkspace(answer)) {
                const count = body.files.length;
                // Admit fresh data, but a routine load receipt must not erase a
                // newer interaction warning. Conflicts and recovery errors above
                // still publish their actionable outcome through their own path.
                if (receipt && noticeRevision === (state.localAnalystNoticeRevision ?? 0)) {
                  setAnalystNotice(count ? 'ready' : 'empty', count
                    ? `${count} saved ${count === 1 ? 'file' : 'files'} loaded from the permission-restricted local workspace.`
                    : 'Start by saving a script or note.');
                }
                loaded = true;
              }
            }
          } catch (error) {
            if (version !== state.localAnalystVersion) return false;
            state.localAnalystEtag = null;
            state.localAnalystLoadFailed = true;
            setAnalystNotice('error', state.localAnalystPendingSave
              ? `Save outcome remains uncertain: ${error.message}. Your draft is retained. Retry load before another write; nothing is retried automatically.`
              : `Analyst workspace unavailable: ${error.message}. The last valid generation and your drafts remain visible.`);
          }
          if (version !== state.localAnalystVersion) return loaded;
          // The visible form and its base must follow admitted data before the
          // independent runner request yields to another user edit.
          renderLocalAnalyst();
          try {
            const {response, body: runner} = await analystReadJSON('/api/local-analyst/runner', {cache: 'no-store'});
            if (version !== state.localAnalystVersion) return loaded;
            if (!response.ok) throw new Error(`runner returned ${response.status}`);
            if (!isLocalAnalystRunner(runner)) throw new TypeError('malformed runner state');
            state.localAnalystRunner = runner;
          } catch (error) {
            if (version !== state.localAnalystVersion) return loaded;
            state.localAnalystRunner = {protocol_version: 1, available: false, active_run_id: null,
              limits: emptyLocalAnalystWorkspace().limits, error: error.message};
          }
          return loaded;
        } finally {
          state.localAnalystRefreshing = false;
          renderLocalAnalyst();
        }
      }

      async function replaceLocalAnalyst(folders, files, successMessage) {
        if (state.localAnalystSaving) return false;
        if (!state.localAnalystLoaded || state.localAnalystNeedsReload || state.localAnalystPendingSave) {
          setAnalystNotice('conflict', 'Resolve the current draft and Retry load before changing this workspace.'); return false;
        }
        const request = analystReplacement(folders, files);
        const pending = {request, contents: analystWorkspaceContents(request),
          baseContents: analystWorkspaceContents(state.localAnalyst), message: successMessage};
        state.localAnalystPendingSave = pending;
        state.localAnalystSaving = true;
        state.localAnalystVersion += 1;
        setAnalystNotice('saving', 'Saving one atomic analyst workspace generation…');
        renderLocalAnalyst();
        try {
          const answer = await analystReadJSON('/api/local-analyst/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(request)
          }), {response, body} = answer;
          // A transport may replay a request after losing its acknowledgement.
          // Even a 409 can follow the first attempt's commit. Reconcile the exact
          // submitted contents instead of assuming this generation never saved.
          // A 400 is about the contents themselves, so no attempt can have
          // saved them and the loaded library is still the stored one.
          if (response.status === 400 && typeof body?.error === 'string') {
            state.localAnalystPendingSave = null;
            setAnalystNotice('error', `Not saved: ${body.error.replace(/\.$/u, '')}. The saved files are unchanged and your draft is kept.`);
            return false;
          }
          if (!response.ok) {
            pending.refusal = saveRefusal(response, body);
            throw new Error(body?.error || `Analyst workspace store returned ${response.status}`);
          }
          const expectedGeneration = pending.contents === pending.baseContents
            ? request.expected_generation : request.expected_generation + 1;
          if (!isLocalAnalystWorkspace(body) || body.generation !== expectedGeneration ||
              analystWorkspaceContents(body) !== pending.contents) throw new TypeError('The save acknowledgement did not match the submitted generation and contents');
          state.localAnalystPendingSave = null;
          if (!admitAnalystWorkspace(answer, true)) return false;
          setAnalystNotice('ready', successMessage);
          return true;
        } catch (error) {
          state.localAnalystEtag = null;
          pending.reason = String(error.message).slice(0, 512).replace(/\.$/u, '');
          setAnalystNotice('error', `${pending.refusal ? 'Not saved' : 'Save outcome is uncertain'}: ${pending.reason}. Your draft is retained; checking the saved generation without retrying the write…`);
          try {
            const answer = await analystReadJSON('/api/local-analyst', {cache: 'no-store'});
            if (!answer.response.ok || !isLocalAnalystWorkspace(answer.body)) throw new Error('Recovery did not return a valid workspace');
            return reconcileAnalystSave(answer);
          } catch (recoveryError) {
            setAnalystNotice('error', `${pending.refusal ? `Not saved: ${pending.refusal}. The saved files could not be read back` : 'Save outcome remains uncertain'}: ${recoveryError.message}. Your draft is retained. Retry load before another write; nothing is retried automatically.`);
            return false;
          }
        } finally {
          state.localAnalystSaving = false;
          renderLocalAnalyst();
        }
      }

      function analystMayLeaveDraft() {
        if (state.localAnalystSaving) return false;
        if (!state.localAnalystLoaded || state.localAnalystNeedsReload || state.localAnalystPendingSave) {
          setAnalystNotice('conflict', 'Resolve the current draft and Retry load before changing the selected item.'); return false;
        }
        if (state.analystDraftDirty || state.analystFolderDirty) {
          setAnalystNotice('conflict', 'Unsaved edits remain with the selected item. Save or choose Discard changes before switching, creating or deleting.');
          return false;
        }
        return true;
      }

      function discardAnalystDraft(folder = false) {
        if (state.localAnalystSaving) return;
        state[folder ? 'analystFolderDirty' : 'analystDraftDirty'] = false;
        state.analystDeleteFileId = null;
        state.analystDeleteFolderId = null;
        renderLocalAnalyst();
        (folder ? analystElements.folderName : analystElements.content).focus({preventScroll: true});
        if (state.localAnalystNeedsReload || state.localAnalystPendingSave) {
          setAnalystNotice('conflict', 'Draft changes discarded. Retry load to review the current saved workspace before editing or saving.');
        }
      }

      function selectAnalystFolder(folderId, focus = false) {
        if (!analystFolder(folderId)) return false;
        if (folderId === state.analystSelectedFolderId && state.analystSelectedFileId === null) return true;
        if (!analystMayLeaveDraft()) return false;
        state.analystSelectedFolderId = folderId;
        state.analystSelectedFileId = null;
        state.analystFolderDraftId = null;
        state.analystDeleteFolderId = null;
        renderLocalAnalyst();
        if (focus) analystElements.tree.querySelector(`[data-folder-id="${folderId}"]`)?.focus({preventScroll: true});
        return true;
      }

      function selectAnalystFile(fileId, focus = false) {
        const file = analystFile(fileId);
        if (!file) return false;
        if (fileId === state.analystSelectedFileId) return true;
        if (!analystMayLeaveDraft()) return false;
        state.analystSelectedFileId = fileId;
        state.analystSelectedFolderId = file.folder_id;
        analystFolderLineage(file.folder_id).forEach(folder => state.analystExpandedFolderIds.add(folder.id));
        state.analystDeleteFileId = null;
        renderLocalAnalyst();
        if (focus) analystElements.tree.querySelector(`[data-file-id="${fileId}"]`)?.focus({preventScroll: true});
        return true;
      }
