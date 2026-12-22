// The API Collection screen: folders and requests with their drafts, forms,
// variables and headers, and the reads and replacements of the local collection
// document. Declarations only: loading it uses nothing that app.js or a later
// script defines.

      function collectionFolder(folderId) {
        return collectionIndex().folders.get(folderId) ?? null;
      }

      // A collection has no count or depth limit, so its folders and requests
      // are indexed once per loaded document rather than searched per row.
      let collectionIndexFolders = null, collectionIndexRequests = null, collectionIndexValue = null;
      function collectionIndex() {
        const {folders: allFolders, requests: allRequests} = state.apiCollection;
        if (collectionIndexFolders === allFolders && collectionIndexRequests === allRequests) return collectionIndexValue;
        const folders = new Map(), children = new Map(), requests = new Map(), paths = new Map();
        const listed = (map, key) => map.get(key) ?? map.set(key, []).get(key);
        for (const folder of allFolders) folders.set(folder.id, folder);
        for (const folder of allFolders) if (folder.parent_id !== null) listed(children, folder.parent_id).push(folder);
        for (const request of allRequests) listed(requests, request.folder_id).push(request);
        const byName = (left, right) => left.name.localeCompare(right.name);
        children.forEach(list => list.sort(byName)); requests.forEach(list => list.sort(byName));
        const pending = allFolders.filter(folder => folder.parent_id === null);
        pending.forEach(folder => paths.set(folder.id, folder.name));
        while (pending.length) {
          const folder = pending.pop();
          for (const child of children.get(folder.id) ?? []) {
            paths.set(child.id, `${paths.get(folder.id)} / ${child.name}`);
            pending.push(child);
          }
        }
        collectionIndexFolders = allFolders; collectionIndexRequests = allRequests;
        collectionIndexValue = {folders, children, requests, paths,
          byPath: [...paths].sort((left, right) => left[1].localeCompare(right[1]))};
        return collectionIndexValue;
      }

      function collectionRequest(requestId = state.collectionSelectedRequestId) {
        return state.apiCollection.requests.find(request => request.id === requestId) ?? null;
      }

      function collectionFolderLineage(folderId) {
        const lineage = [];
        const seen = new Set();
        let folder = collectionFolder(folderId);
        while (folder && !seen.has(folder.id)) {
          lineage.unshift(folder);
          seen.add(folder.id);
          folder = folder.parent_id === null ? null : collectionFolder(folder.parent_id);
        }
        return lineage;
      }

      function collectionDescendantIds(folderId) {
        const {children} = collectionIndex(), descendants = new Set(), pending = [folderId];
        while (pending.length) {
          for (const folder of children.get(pending.pop()) ?? []) { descendants.add(folder.id); pending.push(folder.id); }
        }
        return descendants;
      }

      function collectionCountText(count) {
        return `${count.toLocaleString()} saved ${count === 1 ? 'request' : 'requests'}`;
      }

      function collectionNextId(values) {
        return values.reduce((maximum, value) => Math.max(maximum, value.id), 0) + 1;
      }

      function collectionNextRequestId() { return collectionNextId(state.apiCollection.requests); }

      function collectionVariablesFromText(value, label) {
        const source = value.trim();
        if (!source) return [];
        let variables;
        try { variables = JSON.parse(source); }
        catch { throw new TypeError(`${label} must be a JSON object.`); }
        if (!isPlainObject(variables) || Object.values(variables).some(item => typeof item !== 'string')) {
          throw new TypeError(`${label} must map variable names to text values.`);
        }
        const entries = Object.entries(variables).sort(([left], [right]) => left.localeCompare(right));
        if (entries.some(([name, value]) => !/^[A-Za-z_][A-Za-z0-9_.-]*$/u.test(name) ||
          /[\x00-\x1f\x7f]/u.test(value))) {
          throw new TypeError(`${label} need names that start with a letter or underscore, and values without control characters.`);
        }
        return entries.map(([name, value]) => ({name, value}));
      }

      function collectionVariablesText(variables) {
        return variables.length ? JSON.stringify(Object.fromEntries(
          variables.map(variable => [variable.name, variable.value])
        ), null, 2) : '';
      }

      function collectionHeadersFromText(value) {
        let headers;
        try { headers = value.trim() ? JSON.parse(value) : {}; }
        catch { throw new TypeError('Request headers must be a JSON object.'); }
        if (!isPlainObject(headers) || Object.values(headers).some(item => typeof item !== 'string')) {
          throw new TypeError('Request headers must map names to text values.');
        }

        // The HTTP client computes framing and connection headers; credentials,
        // cookies and browser headers are kept as the researcher wrote them.
        const framing = new Set(['connection', 'content-length', 'host', 'keep-alive', 'proxy-connection',
          'te', 'trailer', 'transfer-encoding', 'upgrade']);
        const entries = Object.entries(headers);
        if (entries.some(([name, headerValue]) =>
          !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/u.test(name) || framing.has(name.toLowerCase()) ||
            utf8ByteLength(name) > 128 || /[\x00-\x1f\x7f]/u.test(headerValue)
        )) throw new TypeError('Request headers need valid names of at most 128 bytes and values without control characters; Host, Content-Length, Connection, Transfer-Encoding and hop-by-hop headers belong to the HTTP client.');
        return entries.map(([name, headerValue]) => ({name, value: headerValue}));
      }

      function collectionRequestDraft() {
        const request = collectionRequest();
        if (!request) throw new TypeError('Select a saved request first.');
        if (state.apiCollectionNeedsReload || state.collectionRequestDraftId !== request.id ||
            state.collectionRequestDraftCreatedAt !== request.created_at_ms) {
          throw new TypeError('The request draft owner changed. Discard these edits and retry load before saving.');
        }
        const timeout = Number(elements.collectionRequestTimeout.value);
        if (!Number.isInteger(timeout) || timeout < 100 || timeout > 30000) {
          throw new TypeError('Timeout must be between 100 and 30000 ms.');
        }
        return {
          id: request.id,
          folder_id: Number(elements.collectionRequestFolder.value),
          name: elements.collectionRequestName.value.trim(),
          url: elements.collectionRequestUrl.value.trim(),
          method: elements.collectionRequestMethod.value.trim(),
          headers: collectionHeadersFromText(elements.collectionRequestHeaders.value),
          body: elements.collectionRequestBody.value,
          timeout_ms: timeout,
          variables: collectionVariablesFromText(elements.collectionRequestVariables.value, 'Request variables')
        };
      }

      function collectionReplacement(folders = state.apiCollection.folders, requests = state.apiCollection.requests) {
        return {
          action: 'replace_api_collection',
          expected_generation: state.apiCollection.generation,
          folders: folders.map(folder => ({
            id: folder.id, name: folder.name, parent_id: folder.parent_id, variables: folder.variables
          })),
          requests: requests.map(request => ({
            id: request.id, folder_id: request.folder_id, name: request.name, url: request.url,
            method: request.method, headers: request.headers, body: request.body,
            timeout_ms: request.timeout_ms, variables: request.variables
          }))
        };
      }

      // The notice is text for the researcher, never operation state; whether a
      // save or load runs is apiCollectionSaving and apiCollectionRefreshing.
      function setCollectionNotice(kind, message) {
        state.apiCollectionStatus = kind;
        state.apiCollectionMessage = message;
        state.apiCollectionNoticeRevision += 1;
        elements.collectionNotice.dataset.kind = kind;
        elements.collectionNotice.textContent = message;
      }

      // A save that met a conflict reloads while it still holds
      // apiCollectionSaving, so no second save can start until it has settled.
      async function refreshApiCollection(force = false, conflictReload = false) {
        if (state.apiCollectionRefreshing || (state.apiCollectionSaving && !conflictReload) || location.protocol === 'file:') return false;
        state.apiCollectionRefreshing = true;
        const version = state.apiCollectionVersion;
        if (!state.apiCollectionLoaded) setCollectionNotice('loading', 'Loading your local collection…');
        try {
          const headers = !force && state.apiCollectionEtag ? {'If-None-Match': state.apiCollectionEtag} : {};
          const response = await fetch('/api/api-collection', {cache: 'no-store', headers});
          if (version !== state.apiCollectionVersion) return false;
          if (response.status === 304) return true;
          if (!response.ok) throw new Error(`Collection store returned ${response.status}`);
          const body = await response.json();
          if (version !== state.apiCollectionVersion) return false;
          if (!isApiCollection(body)) throw new TypeError('Malformed Collection response');
          if (body.generation < state.apiCollection.generation) return false;
          const missingRequest = state.collectionDraftDirty && !body.requests.some(item => item.id === state.collectionRequestDraftId &&
            item.created_at_ms === state.collectionRequestDraftCreatedAt);
          const missingFolder = state.collectionFolderDirty && !body.folders.some(item => item.id === state.collectionFolderDraftId);
          if (missingRequest || missingFolder) {
            state.apiCollectionEtag = null;
            state.apiCollectionNeedsReload = true;
            setCollectionNotice('conflict', 'The edited item was removed or replaced in another window. Your edits remain here. Discard them, then retry load to see the current collection.');
            return false;
          }
          state.apiCollection = body;
          state.apiCollectionNeedsReload = false;
          state.apiCollectionLoaded = true;
          state.apiCollectionEtag = response.headers.get('ETag');
          if (!collectionFolder(state.collectionSelectedFolderId)) state.collectionSelectedFolderId = 1;
          if (!collectionRequest()) state.collectionSelectedRequestId = null;
          else state.collectionSelectedFolderId = collectionRequest().folder_id;
          setCollectionNotice(body.requests.length ? 'ready' : 'empty', body.requests.length
            ? `${collectionCountText(body.requests.length)} · local collection loaded.`
            : 'Create a saved request, or import a method and query-free URL from Requests.');
          return true;
        } catch (error) {
          if (version !== state.apiCollectionVersion) return false;
          state.apiCollectionEtag = null;
          setCollectionNotice('error', `Collection load failed: ${error.message}. The last valid collection and your edits remain visible.`);
          return false;
        } finally {
          state.apiCollectionRefreshing = false;
          renderApiCollection();
        }
      }

      async function replaceApiCollection(folders, requests, successMessage) {
        if (state.apiCollectionSaving) return false;
        if (state.apiCollectionNeedsReload) {
          setCollectionNotice('conflict', 'Discard the stale edits and retry load before changing this collection.'); return false;
        }
        state.apiCollectionSaving = true;
        state.apiCollectionVersion += 1;
        setCollectionNotice('saving', 'Saving collection changes locally…');
        renderApiCollection();
        try {
          const response = await fetch('/api/api-collection/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify(collectionReplacement(folders, requests))
          });
          const body = await response.json();
          if (response.status === 409) {
            state.apiCollectionEtag = null;
            const noticeRevision = state.apiCollectionNoticeRevision;
            const refreshed = await refreshApiCollection(true, true);
            // Keep a notice the reload published itself (a load error or a
            // removed draft); otherwise name the conflict.
            if (refreshed || noticeRevision === state.apiCollectionNoticeRevision) setCollectionNotice('conflict', `${body.error || 'The collection changed in another window.'} Your edits are retained; retry load and review them before saving again.`);
            return false;
          }
          // Any other 4xx is a refusal of this document, decided before it was
          // written: the loaded collection is still the saved one.
          if (response.status >= 400 && response.status < 500 && typeof body?.error === 'string') {
            setCollectionNotice('error', `Not saved: ${body.error.replace(/\.$/u, '')}. The saved collection is unchanged and your edits are kept.`);
            return false;
          }
          if (!response.ok) throw new Error(body.error || `API Collection store returned ${response.status}`);
          if (!isApiCollection(body)) throw new TypeError('Malformed API Collection response');
          state.apiCollection = body;
          state.apiCollectionLoaded = true;
          state.apiCollectionEtag = `"api-collection-${body.generation}"`;
          setCollectionNotice('ready', successMessage);
          return true;
        } catch (error) {
          state.apiCollectionEtag = null;
          setCollectionNotice('error', `Save could not be confirmed: ${error.message}. Your edits are retained. Retry load before saving again.`);
          return false;
        } finally {
          state.apiCollectionSaving = false;
          renderApiCollection();
        }
      }

      function collectionFolderOptions(selectedId, excludedIds = new Set()) {
        const options = collectionIndex().byPath
          .filter(([folderId]) => !excludedIds.has(folderId))
          .map(([folderId, path]) => {
            const option = document.createElement('option'); option.value = String(folderId);
            option.textContent = path;
            option.selected = folderId === selectedId;
            return option;
          });
        if (selectedId && !options.some(option => option.value === String(selectedId))) {
          const unavailable = document.createElement('option'); unavailable.value = String(selectedId);
          unavailable.textContent = `Unavailable folder #${selectedId}`; unavailable.selected = true; unavailable.disabled = true;
          options.push(unavailable);
        }
        return options;
      }

      function collectionMayLeaveDraft() {
        if (state.apiCollectionSaving) return false;
        if (!state.apiCollectionLoaded) { setCollectionNotice('error', 'Load the local collection before changing it.'); return false; }
        if (state.apiCollectionNeedsReload) { setCollectionNotice('conflict', 'Discard stale edits and retry load before changing the selected item.'); return false; }
        if (state.collectionDraftDirty || state.collectionFolderDirty) {
          setCollectionNotice('conflict', 'Unsaved edits remain with the selected item. Save or discard them before switching, creating, duplicating or deleting.');
          return false;
        }
        return true;
      }

      function selectCollectionFolder(folderId, focus = false) {
        if (!collectionFolder(folderId)) return false;
        if (folderId === state.collectionSelectedFolderId && state.collectionSelectedRequestId === null) return true;
        if (!collectionMayLeaveDraft()) return false;
        state.collectionSelectedFolderId = folderId;
        state.collectionSelectedRequestId = null;
        state.collectionFolderDraftId = null;
        state.collectionDeleteFolderId = null;
        state.collectionSelectionVersion += 1;
        renderApiCollection();
        if (focus) elements.collectionTree.querySelector(`[data-folder-id="${folderId}"]`)?.focus({preventScroll: true});
        return true;
      }

      function selectCollectionRequest(requestId, focus = false) {
        const request = collectionRequest(requestId);
        if (!request) return false;
        if (requestId === state.collectionSelectedRequestId) return true;
        if (!collectionMayLeaveDraft()) return false;
        state.collectionSelectedRequestId = requestId;
        state.collectionSelectedFolderId = request.folder_id;
        collectionFolderLineage(request.folder_id).forEach(folder => state.collectionExpandedFolderIds.add(folder.id));
        state.collectionRequestDraftId = null;
        state.collectionDeleteRequestId = null;
        state.collectionSelectionVersion += 1;
        renderApiCollection();
        if (focus) elements.collectionTree.querySelector(`[data-request-id="${requestId}"]`)?.focus({preventScroll: true});
        return true;
      }

      function moveCollectionTreeSelection(event) {
        if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        const row = event.currentTarget;
        const rows = [...elements.collectionTree.querySelectorAll('.collection-tree-row')];
        const index = rows.indexOf(row);
        if (index < 0) return;
        event.preventDefault();
        if (['ArrowLeft', 'ArrowRight'].includes(event.key)) {
          const folderId = Number(row.dataset.folderId);
          if (!folderId) {
            if (event.key === 'ArrowLeft') selectCollectionFolder(collectionRequest(Number(row.dataset.requestId))?.folder_id, true);
            return;
          }
          const expanded = folderId === 1 || state.collectionExpandedFolderIds.has(folderId);
          if (event.key === 'ArrowRight' && !expanded) state.collectionExpandedFolderIds.add(folderId);
          else if (event.key === 'ArrowLeft' && expanded && folderId !== 1) state.collectionExpandedFolderIds.delete(folderId);
          else if (event.key === 'ArrowLeft') {
            selectCollectionFolder(collectionFolder(folderId)?.parent_id, true); return;
          } else if (rows[index + 1]) { rows[index + 1].focus(); return; }
          renderCollectionTree();
          elements.collectionTree.querySelector(`[data-folder-id="${folderId}"]`)?.focus();
          return;
        }
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
          : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
        const target = rows[next];
        if (target.dataset.requestId) selectCollectionRequest(Number(target.dataset.requestId), true);
        else selectCollectionFolder(Number(target.dataset.folderId), true);
      }

      function selectCollectionContent(tab, focus = false) {
        if (!['headers', 'body', 'variables'].includes(tab)) return;
        state.collectionRequestTab = tab;
        document.querySelectorAll('[data-collection-tab]').forEach(button => {
          const selected = button.dataset.collectionTab === tab;
          button.setAttribute('aria-selected', String(selected)); button.tabIndex = selected ? 0 : -1;
          document.getElementById(button.getAttribute('aria-controls')).hidden = !selected;
          if (selected && focus) button.focus({preventScroll: true});
        });
      }

      function renderCollectionTree() {
        const focused = elements.collectionTree.contains(document.activeElement) ? document.activeElement?.dataset : null;
        const scrollTop = elements.collectionTree.scrollTop;
        const rows = [];
        const index = collectionIndex();
        const appendFolder = (folder, level) => {
          const children = index.children.get(folder.id) ?? [];
          const requests = index.requests.get(folder.id) ?? [];
          const hasChildren = children.length > 0 || requests.length > 0;
          const expanded = folder.id === 1 || state.collectionExpandedFolderIds.has(folder.id);
          const row = document.createElement('button'); row.type = 'button'; row.className = 'collection-tree-row';
          row.disabled = state.apiCollectionSaving;
          row.title = index.paths.get(folder.id);
          row.dataset.folderId = String(folder.id); row.style.setProperty('--collection-depth', String(level - 1));
          row.setAttribute('role', 'treeitem'); row.setAttribute('aria-level', String(level));
          row.setAttribute('aria-selected', String(!state.collectionSelectedRequestId && state.collectionSelectedFolderId === folder.id));
          if (hasChildren) row.setAttribute('aria-expanded', String(expanded));
          row.tabIndex = !state.collectionSelectedRequestId && state.collectionSelectedFolderId === folder.id ? 0 : -1;
          row.append(textElement('span', 'collection-tree-glyph', hasChildren ? expanded ? '▾' : '▸' : '·'),
            textElement('span', 'collection-tree-name', folder.name),
            textElement('span', 'collection-tree-meta', `${requests.length}`));
          row.addEventListener('click', () => selectCollectionFolder(folder.id, true));
          row.addEventListener('dblclick', () => { if (!state.apiCollectionSaving && hasChildren && folder.id !== 1) {
            if (expanded) state.collectionExpandedFolderIds.delete(folder.id); else state.collectionExpandedFolderIds.add(folder.id);
            renderApiCollection();
          }});
          row.addEventListener('keydown', moveCollectionTreeSelection);
          rows.push(row);
          if (!expanded) return;
          children.forEach(child => appendFolder(child, level + 1));
          requests.forEach(request => {
            const requestRow = document.createElement('button'); requestRow.type = 'button'; requestRow.className = 'collection-tree-row';
            requestRow.disabled = state.apiCollectionSaving;
            requestRow.title = `${request.name} · ${request.method} ${request.url}`;
            requestRow.dataset.requestId = String(request.id); requestRow.style.setProperty('--collection-depth', String(level));
            requestRow.setAttribute('role', 'treeitem'); requestRow.setAttribute('aria-level', String(level + 1));
            requestRow.setAttribute('aria-selected', String(state.collectionSelectedRequestId === request.id));
            requestRow.tabIndex = state.collectionSelectedRequestId === request.id ? 0 : -1;
            requestRow.append(textElement('span', 'collection-tree-glyph', ''),
              textElement('span', 'collection-tree-name', request.name),
              textElement('span', 'collection-tree-meta', request.method));
            requestRow.addEventListener('click', () => selectCollectionRequest(request.id, true));
            requestRow.addEventListener('keydown', moveCollectionTreeSelection);
            rows.push(requestRow);
          });
        };
        appendFolder(collectionFolder(1), 1);
        elements.collectionTree.replaceChildren(...rows);
        elements.collectionTree.scrollTop = scrollTop;
        if (focused?.requestId) elements.collectionTree.querySelector(`[data-request-id="${focused.requestId}"]`)?.focus({preventScroll: true});
        else if (focused?.folderId) elements.collectionTree.querySelector(`[data-folder-id="${focused.folderId}"]`)?.focus({preventScroll: true});
      }

      function renderCollectionFolderForm() {
        const folder = collectionFolder(state.collectionFolderDirty ? state.collectionFolderDraftId : state.collectionSelectedFolderId) ?? collectionFolder(1);
        const keepDraft = state.collectionFolderDraftId === folder.id && state.collectionFolderDirty;
        const parentId = keepDraft ? Number(elements.collectionFolderParent.value) : folder.parent_id ?? 1;
        if (!keepDraft) {
          state.collectionFolderDraftId = folder.id;
          elements.collectionFolderName.value = folder.name;
          elements.collectionFolderVariables.value = collectionVariablesText(folder.variables);
        }
        const excluded = collectionDescendantIds(folder.id); excluded.add(folder.id);
        elements.collectionFolderParent.replaceChildren(...collectionFolderOptions(parentId, excluded));
        elements.collectionFolderParent.value = String(parentId);
        const root = folder.id === 1;
        elements.collectionFolderName.disabled = root || state.apiCollectionSaving;
        elements.collectionFolderParent.disabled = root || state.apiCollectionSaving;
        elements.collectionFolderVariables.disabled = state.apiCollectionSaving;
        elements.collectionSaveFolder.disabled = state.apiCollectionSaving || state.apiCollectionNeedsReload;
        elements.collectionDiscardFolder.disabled = state.apiCollectionSaving || !state.collectionFolderDirty;
        elements.collectionFolderDraftStatus.textContent = state.collectionFolderDirty ? `· ${folder.name} · Unsaved` : '';
        elements.collectionDeleteFolder.disabled = root || state.apiCollectionSaving;
        elements.collectionDeleteFolder.textContent = state.collectionDeleteFolderId === folder.id ? 'Confirm delete' : 'Delete folder';
        elements.collectionDeleteFolder.dataset.confirm = String(state.collectionDeleteFolderId === folder.id);
      }

      function renderCollectionVariableStatus() {
        const request = collectionRequest();
        if (!request) return;
        const scopes = new Map();
        let invalid = false;
        collectionFolderLineage(Number(elements.collectionRequestFolder.value) || request.folder_id).forEach(folder =>
          folder.variables.forEach(variable => scopes.set(variable.name, {value: variable.value, scope: 'folder'})));
        try {
          collectionVariablesFromText(elements.collectionRequestVariables.value, 'Request variables')
            .forEach(variable => scopes.set(variable.name, {value: variable.value, scope: 'request'}));
        } catch { invalid = true; }
        const source = [elements.collectionRequestUrl.value, elements.collectionRequestMethod.value,
          elements.collectionRequestHeaders.value, elements.collectionRequestBody.value].join('\n');
        const names = new Set();
        for (const match of source.matchAll(/\{\{(=)?([^{}]+)\}\}/g)) if (!match[1]) names.add(match[2]);
        const chips = [];
        if (invalid) {
          const chip = textElement('span', 'collection-variable-chip', 'Invalid request variable JSON');
          chip.dataset.kind = 'missing'; chips.push(chip);
        }
        [...names].sort().forEach(name => {
          const resolution = scopes.get(name);
          const chip = textElement('span', 'collection-variable-chip', resolution
            ? `${resolution.scope} · {{${name}}}` : `missing · {{${name}}}`);
          if (resolution) chip.dataset.scope = resolution.scope; else chip.dataset.kind = 'missing';
          chips.push(chip);
        });
        if (!chips.length) chips.push(textElement('span', 'collection-variable-chip', 'No variables used'));
        elements.collectionVariableStatus.replaceChildren(...chips);
      }

      function renderCollectionRequestForm() {
        const request = collectionRequest();
        elements.collectionEditorEmpty.hidden = Boolean(request);
        elements.collectionRequestForm.hidden = !request;
        elements.collectionRequestBadge.dataset.kind = request ? '' : 'offline';
        elements.collectionRequestBadge.textContent = request ? `#${request.id}` : 'No request';
        elements.collectionEditorTitle.textContent = request?.name ?? 'Request';
        elements.collectionDraftStatus.textContent = !request ? 'Select a saved request to edit.' : state.collectionDraftDirty
          ? 'Unsaved edits · Save or discard before switching.' : `${collectionIndex().paths.get(request.folder_id)} · Saved`;
        if (!request) return;
        const keepDraft = state.collectionRequestDraftId === request.id &&
          state.collectionRequestDraftCreatedAt === request.created_at_ms && state.collectionDraftDirty;
        const folderId = keepDraft ? Number(elements.collectionRequestFolder.value) : request.folder_id;
        if (!keepDraft) {
          state.collectionRequestDraftId = request.id;
          state.collectionRequestDraftCreatedAt = request.created_at_ms;
          elements.collectionRequestName.value = request.name;
          elements.collectionRequestFolder.value = String(request.folder_id);
          elements.collectionRequestUrl.value = request.url;
          elements.collectionRequestMethod.value = request.method;
          elements.collectionRequestTimeout.value = String(request.timeout_ms);
          elements.collectionRequestHeaders.value = request.headers.length
            ? JSON.stringify(Object.fromEntries(request.headers.map(header => [header.name, header.value])), null, 2) : '';
          elements.collectionRequestBody.value = request.body;
          elements.collectionRequestVariables.value = collectionVariablesText(request.variables);
        }
        elements.collectionRequestFolder.replaceChildren(...collectionFolderOptions(folderId));
        elements.collectionRequestFolder.value = String(folderId);
        elements.collectionRequestForm.querySelectorAll('input, textarea, select').forEach(field => {
          field.disabled = state.apiCollectionSaving;
        });
        elements.collectionSaveRequest.disabled = state.apiCollectionSaving || state.apiCollectionNeedsReload;
        elements.collectionDiscardRequest.disabled = state.apiCollectionSaving || !state.collectionDraftDirty;
        elements.collectionDuplicateRequest.disabled = state.apiCollectionSaving;
        elements.collectionDeleteRequest.disabled = state.apiCollectionSaving;
        elements.collectionDeleteRequest.textContent = state.collectionDeleteRequestId === request.id ? 'Confirm delete' : 'Delete request';
        elements.collectionDeleteRequest.dataset.confirm = String(state.collectionDeleteRequestId === request.id);
        renderCollectionVariableStatus();
      }

      function renderApiCollection() {
        if (!elements.collectionTree) return;
        const firstUse = state.apiCollection.requests.length === 0 && state.apiCollection.folders.length === 1;
        elements.collectionEditorEmpty.parentElement?.parentElement?.setAttribute('data-state', firstUse ? 'empty' : 'ready');
        if (state.apiCollectionLoaded && state.apiCollectionStatus === 'loading') {
          state.apiCollectionStatus = state.apiCollection.requests.length ? 'ready' : 'empty';
          state.apiCollectionMessage = state.apiCollection.requests.length
            ? `${collectionCountText(state.apiCollection.requests.length)} loaded from the permission-restricted local store.`
            : 'Start by creating a saved request or importing one from Traffic.';
        }

        elements.collectionCount.textContent = state.apiCollection.requests.length.toLocaleString();
        for (const button of [elements.collectionNewFolder, elements.collectionNewRequest, elements.collectionEmptyNewRequest]) {
          button.disabled = !state.apiCollectionLoaded || state.apiCollectionNeedsReload || state.apiCollectionSaving;
        }
        elements.collectionNotice.dataset.kind = state.apiCollectionStatus;
        elements.collectionNotice.textContent = state.apiCollectionMessage;
        // A refused save or edit left the loaded collection known, so there
        // is nothing to load again; a failed load or save forgets its ETag.
        elements.collectionRetry.hidden = state.apiCollectionStatus !== 'conflict' &&
          (state.apiCollectionStatus !== 'error' || state.apiCollectionEtag !== null);
        elements.collectionRetry.disabled = state.apiCollectionRefreshing || state.apiCollectionSaving;
        renderCollectionTree();
        renderCollectionFolderForm();
        renderCollectionRequestForm();

      }

      async function createCollectionFolder() {
        if (!collectionMayLeaveDraft()) return;
        const name = elements.collectionNewFolderName.value.trim();
        if (!name) { setCollectionNotice('error', 'Enter a folder name.'); return; }
        const parentId = state.collectionSelectedFolderId;
        const folder = {id: collectionNextId(state.apiCollection.folders), name, parent_id: parentId, variables: []};
        if (await replaceApiCollection([...state.apiCollection.folders, folder], state.apiCollection.requests, `Folder “${name}” created.`)) {
          selectCollectionFolder(folder.id);
          state.collectionExpandedFolderIds.add(parentId);
          elements.collectionNewFolderForm.hidden = true;
          elements.collectionNewFolderName.value = '';
          renderApiCollection();
        }
      }

      async function saveCollectionFolder() {
        const folder = collectionFolder(state.collectionFolderDraftId);
        if (!folder) return;
        try {
          const replacement = {
            ...folder,
            name: folder.id === 1 ? folder.name : elements.collectionFolderName.value.trim(),
            parent_id: folder.id === 1 ? null : Number(elements.collectionFolderParent.value),
            variables: collectionVariablesFromText(elements.collectionFolderVariables.value, 'Folder variables')
          };
          const folders = state.apiCollection.folders.map(candidate => candidate.id === folder.id ? replacement : candidate);
          if (await replaceApiCollection(folders, state.apiCollection.requests, `Folder “${replacement.name}” saved.`)) {
            state.collectionFolderDirty = false;
            state.collectionExpandedFolderIds.add(replacement.parent_id ?? 1);
            renderApiCollection();
          }
        } catch (error) { setCollectionNotice('error', error.message); renderApiCollection(); }
      }

      async function saveCollectionRequest() {
        try {
          const request = collectionRequest();
          const draft = collectionRequestDraft();
          if (state.collectionFolderDirty && draft.folder_id !== state.collectionFolderDraftId) {
            setCollectionNotice('conflict', 'Save or discard the current folder edits before moving this request.');
            return false;
          }
          const requests = state.apiCollection.requests.map(candidate => candidate.id === request.id ? draft : candidate);
          if (await replaceApiCollection(state.apiCollection.folders, requests, `Request “${draft.name}” saved.`)) {
            state.collectionSelectedFolderId = draft.folder_id;
            state.collectionDraftDirty = false;
            state.collectionRequestDraftId = null;
            state.collectionExpandedFolderIds.add(draft.folder_id);
            renderApiCollection();
            return true;
          }
        } catch (error) { setCollectionNotice('error', error.message); renderApiCollection(); }
        return false;
      }

      async function createCollectionRequest(template = null, {focus = true} = {}) {
        if (!collectionMayLeaveDraft()) return null;
        const folderId = state.collectionSelectedFolderId;
        const base = template?.name || 'New request';
        const siblingNames = new Set(state.apiCollection.requests.filter(request => request.folder_id === folderId)
          .map(request => request.name.toLocaleLowerCase()));
        let name = base;
        for (let suffix = 2; siblingNames.has(name.toLocaleLowerCase()); suffix += 1) name = `${base} ${suffix}`;
        const request = {
          id: collectionNextRequestId(), folder_id: folderId, name,
          url: template?.url || 'https://example.test/', method: template?.method || 'GET', headers: [], body: '',
          timeout_ms: 15000, variables: []
        };
        if (await replaceApiCollection(state.apiCollection.folders, [...state.apiCollection.requests, request], `Request “${name}” created.`)) {
          state.collectionSelectionVersion += 1;
          state.collectionSelectedRequestId = request.id;
          state.collectionExpandedFolderIds.add(folderId);
          state.collectionRequestDraftId = null;
          state.collectionDraftDirty = false;
          renderApiCollection();
          if (focus) requestAnimationFrame(() => elements.collectionRequestName.focus({preventScroll: true}));
          return request.id;
        }
        return null;
      }

      async function duplicateCollectionRequest() {
        if (!collectionMayLeaveDraft()) return;
        const source = collectionRequest();
        if (!source) return;
        const id = collectionNextRequestId();
        const siblingNames = new Set(state.apiCollection.requests.filter(request => request.folder_id === source.folder_id)
          .map(request => request.name.toLocaleLowerCase()));
        let name = `${source.name} copy`;
        for (let suffix = 2; siblingNames.has(name.toLocaleLowerCase()); suffix += 1) name = `${source.name} copy ${suffix}`;
        const duplicate = {...source, id, name};
        delete duplicate.created_at_ms; delete duplicate.updated_at_ms;
        if (await replaceApiCollection(state.apiCollection.folders, [...state.apiCollection.requests, duplicate], `Request “${name}” duplicated.`)) {
          state.collectionSelectionVersion += 1;
          state.collectionSelectedRequestId = id; state.collectionRequestDraftId = null; state.collectionDraftDirty = false;
          renderApiCollection();
        }
      }

      async function deleteCollectionRequest() {
        if (!collectionMayLeaveDraft()) return;
        const request = collectionRequest();
        if (!request) return;
        if (state.collectionDeleteRequestId !== request.id) {
          state.collectionDeleteRequestId = request.id; setCollectionNotice('ready', 'Select Delete again to remove this saved request.');
          renderApiCollection(); return;
        }
        if (await replaceApiCollection(state.apiCollection.folders,
          state.apiCollection.requests.filter(candidate => candidate.id !== request.id), `Request “${request.name}” deleted.`)) {
          state.collectionSelectionVersion += 1;
          state.collectionSelectedRequestId = null; state.collectionDeleteRequestId = null;
          state.collectionRequestDraftId = null; state.collectionDraftDirty = false;
          renderApiCollection();
        }
      }

      async function deleteCollectionFolder() {
        if (!collectionMayLeaveDraft()) return;
        const folder = collectionFolder(state.collectionSelectedFolderId);
        if (!folder || folder.id === 1) return;
        const hasContents = state.apiCollection.folders.some(candidate => candidate.parent_id === folder.id) ||
          state.apiCollection.requests.some(request => request.folder_id === folder.id);
        if (hasContents) { setCollectionNotice('error', 'Move or delete this folder’s contents first.'); renderApiCollection(); return; }
        if (state.collectionDeleteFolderId !== folder.id) {
          state.collectionDeleteFolderId = folder.id; setCollectionNotice('ready', 'Select Delete folder again to confirm.');
          renderApiCollection(); return;
        }
        if (await replaceApiCollection(state.apiCollection.folders.filter(candidate => candidate.id !== folder.id),
          state.apiCollection.requests, `Folder “${folder.name}” deleted.`)) {
          state.collectionSelectedFolderId = folder.parent_id ?? 1; state.collectionDeleteFolderId = null;
          state.collectionFolderDraftId = null; state.collectionFolderDirty = false; renderApiCollection();
        }
      }
