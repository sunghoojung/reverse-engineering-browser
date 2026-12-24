// Selecting a Traffic row: Copy URL and Export, the row menu, store reads of
// rows the window does not hold, Backend map citations, keyboard focus, the
// request's root records, its signal profile and its fields. Declarations only:
// loading it uses nothing that app.js or a later script defines.

      // A truncated or scheme-less target is not a URL to copy until its full target is loaded.
      function trafficCopyUrl(request) {
        const fullUrl = request?.urlTruncated ? requestFullUrl(request) : null;
        if (!request || request.hostOnly || (request.urlTruncated && !fullUrl) || request.targetKind === 'path') return null;
        return request.origin === 'sample' ? `https://checkout.acme.test${request.path}` : fullUrl ?? request.path;
      }

      // What Export offers for Traffic: one exact row and the list as the index
      // last answered it, pinned to that answer's position. Null without an index.
      function trafficExportSnapshot(id = null) {
        if (!trafficIndexActive() || state.sessionMode === 'preview') return null;
        const origin = state.sessionMode === 'demo' ? 'demo' : 'live';
        const query = trafficIndexQuery(origin);
        const answer = state.trafficIndex.answer();
        const listed = answer?.query === query && answer.origin === origin ? answer.document : null;
        const chosen = id ?? state.selectedRequestId;
        const request = chosen === null ? null : state.requests.find(candidate => candidate.id === chosen) ?? state.trafficIndex.row(chosen);
        const target = request ? trafficCopyUrl(request) ?? request.path ?? '' : '';
        const label = request ? `${request.method} ${target.length > 140 ? `${target.slice(0, 139)}…` : target}` : '';
        const selected = request && request.origin !== 'sample' ? {id: request.id, label} : null;
        const list = listed ? {query, through: listed.through ?? null, matching: Number(listed.matching),
          filtered: [...new URLSearchParams(query).keys()].some(key => key !== 'sort' && key !== 'order')} : null;
        return selected || list ? {selected, list} : null;
      }

      // The row menu's actions. cURL and fetch read the row's HAR entry, so they
      // need the request index; a sample row has none.
      function trafficRowActions(id) {
        const request = state.requests.find(candidate => candidate.id === id) ?? state.trafficIndex?.row(id) ?? null;
        if (!request) return [];
        const url = trafficCopyUrl(request);
        const indexed = trafficIndexActive() && request.origin !== 'sample';
        const unindexed = 'This row has no request index entry to read its headers and body from.';
        const copy = (label, build) => async () => {
          const button = elements.requestCopyUrl;
          let gaps = [];
          try {
            await trafficClipboardWrite((async () => {
              const result = await build();
              gaps = result.gaps ?? [];
              return result.text;
            })());
            button.textContent = 'Copied';
            // A status other than ready opens the notice: a copy that lacks a body must not read as a whole one.
            if (gaps.length) investigationNotice(`Copied the ${label}, but ${gaps.join(', and ')}.`, 'unavailable');
            else if (state.trafficCopyNotice) investigationNotice(`Copied the ${label}.`);
            state.trafficCopyNotice = gaps.length > 0;
          } catch (error) {
            button.textContent = 'Copy failed';
            investigationNotice(`The ${label} was not copied: ${error?.message ?? error}.`, 'ambiguous');
            state.trafficCopyNotice = true;
          }
          clearTimeout(state.trafficCopyTimer);
          state.trafficCopyTimer = setTimeout(() => { button.textContent = 'Copy'; }, 1800);
        };
        const fromHar = render => async () => {
          const entry = await trafficHarEntry(id);
          return {text: render(entry), gaps: trafficCopyGaps(entry)};
        };
        return [
          {label: 'Copy URL', disabled: !url, title: url ? '' : 'This row has no complete URL to copy.', run: copy('URL', async () => ({text: url}))},
          {label: 'Copy as cURL', disabled: !indexed, title: indexed ? '' : unindexed, run: copy('cURL command', fromHar(trafficCurl))},
          {label: 'Copy as fetch', disabled: !indexed, title: indexed ? '' : unindexed, run: copy('fetch call', fromHar(trafficFetch))},
          {label: 'Export HAR…', separated: true, disabled: !indexed, title: indexed ? '' : unindexed,
            run: () => capturedExportPanel.openTraffic(state.trafficRowMenuOpener, id)}
        ];
      }

      function selectRequest(id, expectedIdentity = null) {
        if (expectedIdentity) {
          const candidates = state.requests.filter(candidate => candidate.id === id);
          if (candidates.length !== 1 || !investigationSame(expectedIdentity, investigationRequestIdentity(candidates[0]))) {
            investigationNotice('The exact request cannot be selected: its row identifier is missing, changed or ambiguous.', 'ambiguous'); return false;
          }
        }
        // A stale id selects nothing, so it must not cancel the current trace.
        const request = state.requests.find(candidate => candidate.id === id);
        if (!request) return;
        investigationBeforeSelection();
        state.originTraceController?.abort();
        // A store read still running for another row must not select it afterwards.
        if (state.trafficLoadingId !== id) cancelTrafficLoad();
        if (state.selectedRequestId !== id) state.requestRevision += 1;
        state.selectedRequestId = id;
        retainTrafficRequest(request);
        state.trafficDetailOpen = true;
        state.trafficSelectionNotice = null;
        clearTrafficUnreadSelection();
        state.originTrace = null;
        state.selectedTraceRow = null;
        state.originTraceStatus = 'idle';
        state.originTraceError = null;
        state.originTraceKey = null;
        state.originTraceEtag = null;
        state.originTraceGeneration += 1;
        state.signalProfile = null;
        state.signalProfileStatus = 'idle';
        state.signalProfileError = null;
        state.signalProfileKey = null;
        state.signalProfileEtag = null;
        state.signalProfileGeneration += 1;
        updateSelectionSummary(request);
        if (request.traceable) {
          elements.prompt.textContent = 'Choose a request value and trace where it came from';
          state.fieldTab = 'body';
          state.selectedField = fieldSets.body.find(field => field.traceable);
        } else {
          elements.prompt.textContent = request.origin === 'live'
            ? 'This live event has no captured field structure yet.'
            : request.origin === 'demo'
              ? 'This demo event has no captured field structure.'
              : 'This sample request has no trace target in the proof of concept.';
          state.selectedField = null;
        }
        renderRequests(true);
        renderInspector();
        renderEvidence();
        // Chosen on another screen: the list scrolls to it once Traffic shows.
        if (document.querySelector('#screen-traffic')?.hidden) state.trafficRevealId = id;
        refreshRequestSignalProfile();
      }

      function trafficRecordCount(request) {
        return (request?.events?.length ?? 0) + (request?.details?.length ?? 0);
      }

      function cancelTrafficLoad() {
        state.trafficLoadController?.abort();
        state.trafficLoadController = null;
        state.trafficLoadingId = null;
      }

      // Keeps a selected or store-read row selectable after the newest window moves on.
      function retainTrafficRequest(request) {
        const loaded = state.trafficLoaded;
        if (!loaded) return;
        loaded.delete(request.id);
        loaded.set(request.id, request);
        for (const key of loaded.keys()) {
          if (loaded.size <= 32) break;
          if (key !== state.selectedRequestId && key !== request.id) loaded.delete(key);
        }
      }

      // A row whose records could not be read keeps a notice that names it. The
      // notice goes once that row, or any other, is selected.
      function clearTrafficUnreadSelection() {
        const failed = state.trafficUnreadSelection;
        if (!failed) return;
        state.trafficUnreadSelection = null;
        const notice = document.querySelector('#investigation-notice');
        if (!notice || notice.textContent !== failed.message) return;
        notice.textContent = '';
        const bar = document.querySelector('#investigation-navigation');
        bar.dataset.status = 'ready';
        const details = bar.querySelector('details');
        if (details) details.open = false;
        if (failed.barWasHidden && document.querySelector('#investigation-back')?.disabled && document.querySelector('#investigation-forward')?.disabled) bar.hidden = true;
      }

      function trafficUnreadSelectionText(indexed, reason, previous) {
        const url = String(indexed.path ?? '');
        const name = `${indexed.method} ${url.length > 120 ? `${url.slice(0, 119)}…` : url} (request ${indexed.id})`;
        return `${name} was not opened: its records could not be read (${reason}).${previous ? ' The inspector still shows the request selected before it.' : ''} It opens when its records can be read.`;
      }

      // A request named outside the list (a Backend map citation, a cookie's
      // "Show request") opens its Traffic row, located through the request
      // index when the loaded page does not hold it.
      let trafficRowTicket = 0;
      async function openTrafficRow(id) {
        const ticket = ++trafficRowTicket;
        showScreen('traffic');
        if (typeof setConsoleTrafficView === 'function') setConsoleTrafficView(false);
        // The keyboard goes with the citation.
        holdRequestRowFocus(id);
        if (state.trafficIndex?.row?.(id) || state.requests.some(request => request.id === id)) {
          await selectTrafficRow(id);
          if (state.selectedRequestId === id) revealTrafficRow(id);
          return;
        }
        const ask = async parameters => {
          const response = await fetch(`/api/requests?${new URLSearchParams({sort: 'capture', order: 'asc', limit: '1', ...parameters})}`,
            {cache: 'no-store', signal: AbortSignal.timeout(10000)});
          const page = await response.json().catch(() => null);
          if (!response.ok || page?.format !== 'reb-request-index-v2' || !Array.isArray(page.requests)) throw new Error(`the request index answered HTTP ${response.status}`);
          return page;
        };
        // A row chosen while the lookup runs wins over this citation.
        const chosen = state.selectedRequestId, loadingId = state.trafficLoadingId;
        const superseded = () => ticket !== trafficRowTicket || state.selectedRequestId !== chosen || state.trafficLoadingId !== loadingId;
        try {
          const position = (await ask({offset: '0', locate: id})).located?.[id];
          if (superseded()) return;
          if (!Number.isSafeInteger(position)) { setNetworkNotice('empty', `Request ${id} is not in the request index, so it was not selected.`); return; }
          const row = (await ask({offset: String(position)})).requests[0];
          if (superseded()) return;
          if (row?.id !== id) { setNetworkNotice('empty', `Request ${id} moved in the request index while it was located. Nothing was selected.`); return; }
          loadTrafficRequest(trafficIndexRequest(row, state.sessionMode === 'demo' ? 'demo' : 'live'), true);
        } catch (error) {
          if (superseded()) return;
          setNetworkNotice('empty', `Request ${id} was not located: ${error?.message ?? error}.`);
        }
      }

      // A row the newest window does not hold whole is read from the store first.
      function selectTrafficRow(id) {
        const indexed = state.trafficIndex?.row(id) ?? null;
        const retained = state.requests.find(request => request.id === id);
        if (retained && (!indexed || trafficRecordCount(retained) >= indexed.indexRow.records)) {
          copyTrafficIndexFacts(retained, indexed);
          selectRequest(id);
          // A row chosen in the list is mounted, so its layout is not read.
          if (trafficRowOf(id)) focusRequestRow(id); else revealTrafficRow(id);
        } else if (indexed) return loadTrafficRequest(indexed, true);
      }

      async function loadTrafficRequest(indexed, select) {
        const id = indexed.id;
        state.trafficLoadController?.abort();
        const controller = new AbortController();
        state.trafficLoadController = controller;
        state.trafficLoadingId = id;
        const row = trafficRowOf(id);
        row?.setAttribute('aria-busy', 'true');
        try {
          const {events, partial} = await state.trafficIndex.events(indexed.indexRow, controller.signal);
          if (controller.signal.aborted) return;
          const request = requestsFromEvents(events, indexed.origin).find(candidate => candidate.id === id);
          if (!request) throw new Error('its stored records no longer form this request');
          // Tab sets and links have no request ID, so the store read lacks them;
          // the index row has them, now and in each later answer.
          // Where its records start in the store, for a read of the ones Traffic does not keep.
          Object.assign(request, {tabsFromIndex: true, recordsPartial: partial, firstOffset: indexed.indexRow.first_offset});
          copyTrafficIndexFacts(request, indexed);
          retainTrafficRequest(request);
          rebuildTrafficRequests();
          if (select) {
            selectRequest(id);
            // The read can finish after the researcher moved on; never take focus from another control.
            if (trafficListHoldsFocus()) focusRequestRow(id);
            // Selecting opens the inspector, which can cover the row.
            revealTrafficRow(id);
          } else if (state.selectedRequestId === id) {
            renderInspector();
          }
        } catch (error) {
          if (controller.signal.aborted) return;
          if (select) {
            const message = trafficUnreadSelectionText(indexed, error.message, state.selectedRequestId !== null);
            const bar = document.querySelector('#investigation-navigation');
            // A later valid poll reads it again (retryTrafficUnreadSelection).
            state.trafficUnreadSelection = {id, indexed, message,
              barWasHidden: state.trafficUnreadSelection?.barWasHidden ?? Boolean(bar?.hidden)};
            state.trafficSelectionNotice = message;
            if (state.selectedRequestId === null) updateSelectionSummary(null);
            else investigationNotice(message, 'unavailable');
          }
        } finally {
          row?.removeAttribute('aria-busy');
          if (state.trafficLoadController === controller) {
            state.trafficLoadController = null;
            state.trafficLoadingId = null;
          }
          renderRequests();
        }
      }

      function trafficRowAt(position) {
        return [...elements.requestRows.querySelectorAll('.request-row')].find(row => row.dataset.position === String(position)) ?? null;
      }

      // Positions span the whole filtered list; only rows near the view are mounted.
      function moveRequestSelection(event) {
        if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
        const container = elements.requestRows, view = state.trafficRenderedView;
        const row = event.currentTarget !== container && container.contains(event.currentTarget) ? event.currentTarget : null;
        if (!view || (!row?.dataset.position && event.currentTarget !== container)) return;
        event.preventDefault();
        const selected = container.dataset.selectedPosition;
        const from = row ? Number(row.dataset.position)
          : state.trafficFocusPosition ?? (selected === undefined ? Math.floor(container.scrollTop / trafficRowHeight(container)) : Number(selected));
        const position = event.key === 'Home' ? 0 : event.key === 'End' ? view.visibleCount - 1
          : from + (event.key === 'ArrowDown' ? 1 : -1);
        focusTrafficPosition(Math.max(0, Math.min(view.visibleCount - 1, position)));
      }

      function focusTrafficPosition(position) {
        const container = elements.requestRows;
        const slot = state.trafficRenderedView && trafficRowAt(position);
        delete container.dataset.focusId;
        if (slot?.dataset.requestId) {
          state.trafficFocusPosition = null;
          selectTrafficRow(slot.dataset.requestId);
          if (document.activeElement !== slot) slot.focus({preventScroll: true});
          slot.scrollIntoView({block: 'nearest'});
          return;
        }
        // The list keeps focus while the row's block mounts or loads.
        state.trafficFocusPosition = position;
        container.focus({preventScroll: true});
        if (slot) return;
        scrollTrafficTo(position);
      }

      function finishTrafficFocus() {
        const position = state.trafficFocusPosition, view = state.trafficRenderedView;
        if (position === null) return;
        if (!view || document.activeElement !== elements.requestRows || position >= view.visibleCount) state.trafficFocusPosition = null;
        else if (trafficRowAt(position)?.dataset.requestId) focusTrafficPosition(position);
      }

      // A selected row chosen outside the list (a citation, Flow, a link) can be
      // anywhere in it, and only the rows near the view are mounted. The list
      // scrolls to it once: now, when the request index says where it is, or
      // when Traffic is next on screen.
      function revealTrafficRow(id) {
        state.trafficRevealId = id;
        finishTrafficReveal();
      }

      function finishTrafficReveal() {
        const id = state.trafficRevealId, container = elements.requestRows, view = state.trafficRenderedView;
        if (!id) return;
        if (state.selectedRequestId !== id) { state.trafficRevealId = null; return; }
        if (!view || !container.clientHeight) return;
        const row = trafficRowOf(id), position = row ? Number(row.dataset.position) : view.positionOf(id);
        if (position === undefined) return;
        state.trafficRevealId = null;
        if (row) { row.scrollIntoView({block: 'nearest'}); return; }
        // Outside the filter, as the status line says.
        if (position === null) return;
        scrollTrafficTo(position);
      }

      // The inspector and a longer status line take height from the foot of the
      // list, after the choice that brought them. A selected row that was in view
      // stays in view.
      function trafficListResized() {
        const container = elements.requestRows, before = state.trafficListHeight ?? 0, height = container.clientHeight;
        // A hidden list has no height, and keeps the one it had.
        if (height) state.trafficListHeight = height;
        if (height && height < before) {
          const row = trafficRowOf(state.selectedRequestId);
          const foot = row ? row.getBoundingClientRect().bottom - container.getBoundingClientRect().top - container.clientTop : 0;
          if (foot > height && foot <= before + 1) row.scrollIntoView({block: 'nearest'});
        }
        remountTrafficRows(container);
      }

      function scrollTrafficTo(position) {
        const container = elements.requestRows, height = trafficRowHeight(container);
        container.scrollTop = Math.max(0, (position + 1) * height - (container.clientHeight || 0) / 2);
        renderRequests();
      }

      function trafficListHoldsFocus() {
        const active = document.activeElement;
        return !active || active === document.body || elements.requestRows.contains(active);
      }

      function trafficRowOf(id) {
        return [...elements.requestRows.querySelectorAll('.request-row')].find(row => row.dataset.requestId === id) ?? null;
      }

      /** Focuses a row, or the list until that row mounts. */
      function holdRequestRowFocus(id) {
        if (trafficRowOf(id)) { focusRequestRow(id); return; }
        elements.requestRows.dataset.focusId = id;
        elements.requestRows.focus({preventScroll: true});
      }

      function focusRequestRow(id) {
        trafficRowOf(id)?.focus({ preventScroll: true });
      }

      function requestTraceRoot(request) {
        return request?.origin === 'live' ? requestRootEvent(request) : null;
      }

      // The browser start, else the renderer initiation, else any event with a
      // request ID. Flow lineage needs a live root; researcher names also accept
      // demo rows, whose identity then records that origin.
      function requestRootEvent(request) {
        const candidates = request?.events ?? [];
        return candidates.find(event => event.type === 'request_started' && integerText(event, 'request_id') !== '0') ??
          candidates.find(event => event.type === 'request_initiated' && integerText(event, 'request_id') !== '0') ??
          candidates.find(event => integerText(event, 'request_id') !== '0') ?? null;
      }

      /** The renderer request {process, request} a captured row's
       * request_initiated record names, which Flow's stacks are keyed by. */
      function rendererRequestOf(request) {
        const initiated = request?.events?.find(event => event.type === 'request_initiated');
        const id = investigationId(initiated?.request_id);
        return id && id !== '0' ? {process: initiated.process_id, request: id} : null;
      }

      /** The renderer process that made a captured row. The browser's records
       * name it too, for a row whose request_initiated record was lost. */
      function rendererProcessOf(request) {
        return rendererRequestOf(request)?.process ?? request?.events?.find(event => event.initiator_process_id > 0)?.initiator_process_id ?? null;
      }

      function requestSignalProfileSelection() {
        const candidates = state.requests.filter(candidate => candidate.id === state.selectedRequestId);
        const request = candidates.length === 1 ? candidates[0] : null;
        const root = requestSignalRoot(request);
        if (!request || !root) return null;
        const requestID = integerText(root, 'request_id');
        const sessionID = integerText(root, 'session_id');
        const rootProcessID = root.process_id;
        const rootSequenceNumber = integerText(root, 'sequence_number');
        return {
          requestID, sessionID, rootProcessID, rootSequenceNumber,
          key: JSON.stringify([request.id, sessionID, requestID, rootProcessID, rootSequenceNumber])
        };
      }

      async function refreshRequestSignalProfile() {
        const generation = ++state.signalProfileGeneration;
        const selection = requestSignalProfileSelection();
        const render = () => {
          if (state.inspectorTab === 'signals') renderInspector();
          if (!document.querySelector('#screen-signals').hidden) renderFingerprintActivity();
        };
        if (state.signalProfileKey !== selection?.key || location.protocol === 'file:') {
          state.signalProfile = null;
          state.signalProfileKey = null;
          state.signalProfileEtag = null;
        }
        if (!selection || location.protocol === 'file:') {
          state.signalProfile = null;
          state.signalProfileStatus = 'empty';
          state.signalProfileError = null;
          render();
          return;
        }
        const ownsSelection = () => {
          if (generation !== state.signalProfileGeneration) return false;
          if (requestSignalProfileSelection()?.key === selection.key) return true;
          state.signalProfileGeneration += 1;
          state.signalProfile = null;
          state.signalProfileKey = null;
          state.signalProfileEtag = null;
          state.signalProfileStatus = 'error';
          state.signalProfileError = 'The selected request event changed while reading its signal profile. Select the request again.';
          render();
          return false;
        };
        state.signalProfileStatus = 'loading';
        state.signalProfileError = null;
        render();
        try {
          const headers = state.signalProfileKey === selection.key && state.signalProfileEtag
            ? { 'If-None-Match': state.signalProfileEtag }
            : {};
          const parameters = new URLSearchParams({
            session_id: selection.sessionID,
            request_id: selection.requestID,
            root_process_id: String(selection.rootProcessID),
            root_sequence_number: selection.rootSequenceNumber
          });
          const response = await fetch(`/api/request-signal-profile?${parameters}`, { cache: 'no-store', headers });
          if (!ownsSelection()) return;
          if (response.status === 304) {
            if (!headers['If-None-Match'] || state.signalProfileKey !== selection.key) {
              throw new TypeError('Request signal profile returned an unowned cached response');
            }
            state.signalProfileStatus = state.signalProfile ? 'ready' : 'empty';
          } else if (response.status === 404) {
            state.signalProfile = null;
            state.signalProfileStatus = 'empty';
            state.signalProfileKey = selection.key;
            state.signalProfileEtag = response.headers.get('ETag');
          } else {
            if (!response.ok) {
              // The answer says why: how far the profile index has got, a store that is missing or damaged.
              const failure = await response.json().catch(() => null);
              throw new Error(typeof failure?.error === 'string' ? failure.error.slice(0, 1024)
                : `Request signal profile store returned ${response.status}`);
            }
            const body = await response.json();
            if (!ownsSelection()) return;
            if (!isRequestSignalProfile(body)) throw new TypeError('Malformed request signal profile');
            if (body.session_id !== selection.sessionID || body.request_id !== selection.requestID ||
                body.root_event.process_id !== selection.rootProcessID || body.root_event.sequence_number !== selection.rootSequenceNumber) {
              throw new TypeError('Signal profile belongs to a different captured request or event. Exact linkage is unavailable.');
            }
            state.signalProfile = body;
            state.signalProfileStatus = 'ready';
            state.signalProfileKey = selection.key;
            state.signalProfileEtag = response.headers.get('ETag');
          }
        } catch (error) {
          if (!ownsSelection()) return;
          state.signalProfileEtag = null;
          state.signalProfileStatus = 'error';
          state.signalProfileError = error.message;
        }
        render();
      }

      function renderFields() {
        document.querySelectorAll('.field-tab').forEach(tab => {
          const selected = tab.dataset.fieldTab === state.fieldTab;
          tab.setAttribute('aria-selected', String(selected));
          tab.tabIndex = selected ? 0 : -1;
        });
        const request = state.requests.find(candidate => candidate.id === state.selectedRequestId);
        if (state.inspectorTab === 'evidence' && request?.traceable) {
          elements.fieldTree.setAttribute('role', 'tabpanel');
          elements.fieldTree.setAttribute('aria-labelledby', `field-tab-${state.fieldTab}`);
          elements.fieldTree.tabIndex = 0;
        } else {
          elements.fieldTree.removeAttribute('role');
          elements.fieldTree.removeAttribute('aria-labelledby');
          elements.fieldTree.tabIndex = -1;
        }
        if (!request?.traceable) {
          const empty = document.createElement('div');
          empty.className = 'field-empty';
          empty.textContent = request?.origin === 'live'
            ? 'Tracing starts from the whole request, not from one of its fields. The Payload tab shows its captured query and body.'
            : request?.origin === 'demo'
              ? 'Demo request fields are not traceable. Select a live request for broker-backed origin evidence.'
              : request
                ? 'This sample request has no trace target in the proof of concept.'
                : 'Select a request to inspect its fields.';
          elements.fieldTree.replaceChildren(empty);
          const root = requestTraceRoot(request);
          elements.traceTarget.textContent = root
            ? `${request.method} ${request.path} · request ${integerText(root, 'request_id')}`
            : 'No broker-backed trace target selected';
          elements.traceButton.disabled = !root;
          // It decodes a selected field, and this request has none to select.
          elements.requestDecoderPivot.hidden = true;
          return;
        }

        const fields = fieldSets[state.fieldTab];
        elements.fieldTree.replaceChildren(...fields.map(field => {
          const row = document.createElement(field.traceable ? 'button' : 'div');
          if (field.traceable) row.type = 'button';
          row.className = `field-row${field.traceable ? ' selectable' : ''}`;
          if (field.traceable) row.setAttribute('aria-pressed', String(state.selectedField?.path === field.path));
          const key = document.createElement('span'); key.className = `field-key${field.group ? ' group' : ''}${field.traceable ? ' traceable' : ''}`; key.style.setProperty('--depth', field.depth); key.textContent = field.key;
          const value = document.createElement('span'); value.className = 'field-value'; value.textContent = field.value;
          const type = document.createElement('span'); type.className = 'field-type'; type.textContent = field.type;
          row.append(key, value, type);
          if (field.traceable) row.addEventListener('click', () => { state.selectedField = field; renderFields(); renderEvidence(); });
          return row;
        }));
        const selected = state.selectedField;
        elements.traceTarget.textContent = selected
          ? `request-${state.selectedRequestId} · ${selected.label} · ${selected.path}`
          : 'Select a traceable field';
        elements.traceButton.disabled = !selected;
        elements.requestDecoderPivot.hidden = false;
        elements.requestDecoderPivot.disabled = !selected;
      }
