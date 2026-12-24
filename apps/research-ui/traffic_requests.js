// Traffic's rows: drawn from the newest window or the request index, kept in
// place across polls, and the selected row's summary strip. Declarations only:
// loading it uses nothing that app.js or a later script defines.

      function renderRequests(selectionOnly = false) {
        const previous = state.trafficRenderedView;
        const index = trafficIndexActive() ? state.trafficIndex : null;
        // Producers replace the retained request array on refresh. Reuse only
        // this exact rendered snapshot and filter/window; all other entry
        // points (polls, search, sort, scrolling and history) take the full path.
        if (selectionOnly === true && previous?.requests === state.requests && previous.retainedCount === state.requests.length &&
            previous.filterKey === trafficRequestFilterKey() && (previous.answer ?? null) === (index?.answer() ?? null) &&
            previous.start === state.trafficWindowStart && previous.anchor === state.trafficWindowAnchor &&
            (!previous.mounted || previous.mounted.has(state.selectedRequestId))) {
          renderTrafficRowSelection(elements.requestRows, state.selectedRequestId);
          renderTrafficWindowStatus(previous.visibleCount, previous.totalCount, previous.outside(state.selectedRequestId), previous.note, previous.totals);
          return;
        }
        state.trafficRenderedView = null;
        if (index && (index.answer() || !state.requests.length)) {
          renderIndexedRequests(index);
          return;
        }
        // Until the index first answers, the newest window's rows serve and the first read starts.
        if (index) wantTrafficIndex(index, {start: 0});
        const unread = state.requests.length === 0 ? trafficUnreadReason() : null;
        renderRequestScopes(undefined, !unread);
        const filter = trafficParseFilter(elements.requestFilter.value);
        const scoped = state.requests.filter(request =>
          requestInScope(request) &&
          (state.requestDomain === 'all' || requestDomain(request) === state.requestDomain) &&
          (state.requestType === 'all' || request.type === state.requestType)
        );
        // Researcher names are searchable too; captured fields stay as recorded.
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const nameOf = names?.has('captured-request') ? request => names.nameFor('request', request) : () => null;
        const search = trafficSearchRequests(scoped, filter.text, nameOf);
        const filtered = trafficApplyFilter(scoped, search.matches, filter, {flags: state.trafficFlags, range: state.trafficRange, all: state.requests});
        state.trafficSearchMatches = filtered.matches;
        const visible = trafficSortedRequests(scoped.filter(request => filtered.matches.has(request.id)), state.trafficSort, state.trafficSortDirection);
        const totals = {sizes: filtered.sizes, hiddenInternal: filtered.hiddenInternal, headersLost: trafficHeadersLostTotal(visible)};
        state.trafficOverview?.render(filtered.timeline, state.trafficRange,
          unread ? 'No request timeline yet' : trafficEmptyTimeline(state.requests.length));
        const filterKey = trafficRequestFilterKey();
        const filterChanged = filterKey !== state.trafficFilterKey;
        if (filterChanged) {
          state.trafficNewIds.clear(); state.trafficWindowStart = 0; state.trafficWindowAnchor = null;
          if (state.trafficFilterKey !== null) elements.requestRows.scrollTop = 0;
        }
        state.trafficFilterKey = filterKey;
        const selectedIsVisible = visible.some(request => request.id === state.selectedRequestId);
        const selectionCleared = state.selectedRequestId !== null && !state.requests.some(request => request.id === state.selectedRequestId);
        if (selectionCleared) resetRequestSelection();
        // Only a live capture can deliver new requests. Stored, demo and idle
        // evidence is a fixed set loaded at once, so none of it is "new".
        const knownIds = state.trafficKnownIds, live = state.sessionMode === 'live';
        const newIds = new Set(live && knownIds ? visible.filter(request => !knownIds.has(request.id)).map(request => request.id) : []);
        state.trafficKnownIds = new Set(state.requests.map(request => request.id));
        if (!live || trafficAtNewest()) state.trafficNewIds.clear();
        else if (!filterChanged) newIds.forEach(id => state.trafficNewIds.add(id));
        for (const id of state.trafficNewIds) if (!state.trafficKnownIds.has(id)) state.trafficNewIds.delete(id);
        // The block follows its first row when rows arrive above it, unless scrolled to the top.
        const start = trafficBlockStart(elements.requestRows, visible.length, state.trafficWindowStart);
        const anchor = start === state.trafficWindowStart && elements.requestRows.scrollTop > 0 ? state.trafficWindowAnchor : null;
        const window = trafficWindow(visible, start, anchor);
        state.trafficWindowStart = window.start;
        state.trafficWindowAnchor = window.rows[0]?.id ?? null;
        const outside = id => id !== null && !state.trafficSearchMatches.has(id);
        const positionOf = id => { const at = visible.findIndex(request => request.id === id); return at < 0 ? null : at; };
        const indexError = state.trafficIndex?.error();
        const note = unread ? `nothing read yet${indexError ? ` · request index unavailable (${indexError})` : ''}`
          : indexError ? 'request index unavailable; newest window shown' : 'newest window';
        const counted = unread ? {visible: null, total: null, totals: null} : {visible: visible.length, total: state.requests.length, totals};
        renderTrafficWindowStatus(counted.visible, counted.total, outside(state.selectedRequestId), note, counted.totals);
        const renderedView = {requests: state.requests, retainedCount: state.requests.length, filterKey, start: window.start, anchor: state.trafficWindowAnchor,
          answer: undefined, visibleCount: counted.visible, totalCount: counted.total, outside, positionOf, note, totals: counted.totals, mounted: null};
        renderTrafficSortButtons();
        elements.requestRows.setAttribute('role', 'listbox');
        if (visible.length === 0) {
          renderTrafficEmpty(unread ? `Nothing has been read yet: ${unread}.` : trafficEmptyText(state.requests.length), state.requests.length > 0);
          state.trafficPendingCount = 0;
          elements.requestLatest.hidden = true;
          renderRequestCount(counted.visible, counted.total);
          state.trafficRenderedView = renderedView;
          if (selectionCleared) {
            updateSelectionSummary(null);
            renderInspector();
            renderEvidence();
          }
          return;
        }
        renderTrafficRows(elements.requestRows, window.rows, {
          start: window.start, total: visible.length, selectedId: state.selectedRequestId, newIds,
          onSelect: id => { selectRequest(id); focusRequestRow(id); }, onKey: moveRequestSelection, nameOf,
          scale: trafficScale(filtered.timeline)
        });
        state.trafficPendingCount = state.trafficNewIds.size;
        renderTrafficLatest();
        renderRequestCount(visible.length, state.requests.length);
        state.trafficRenderedView = renderedView;
        finishTrafficFocus();
        finishTrafficReveal();
        if (selectionCleared) {
          updateSelectionSummary(null);
          renderInspector();
          renderEvidence();
        } else if (filterChanged && selectedIsVisible) renderInspector();
      }

      function trafficAtNewest() {
        return elements.requestRows.scrollTop === 0 && state.trafficSort === 'capture' && state.trafficSortDirection < 0;
      }

      function renderTrafficLatest() {
        elements.requestLatest.hidden = state.trafficPendingCount === 0;
        elements.requestLatest.textContent = `${state.trafficPendingCount.toLocaleString('en-US')} new ${state.trafficPendingCount === 1 ? 'request' : 'requests'}`;
      }

      // Researcher names live in the UI, so the index gets the named root events to match.
      function trafficNamedRoots(names, needle, origin) {
        if (!needle || !names) return [];
        return (names.model?.document?.requests ?? []).filter(entry => entry.origin === origin && entry.name.toLowerCase().includes(needle))
          .slice(0, 64).map(entry => `${entry.session}:${entry.process}:${entry.sequence}`);
      }

      function trafficNameOf(names) {
        if (!names?.has('captured-request')) return () => null;
        return request => {
          if (!request.indexRow) return names.nameFor('request', request);
          const identity = request.indexRow.root && RebEvidenceNames.requestIdentity(request, request.indexRow.root);
          return identity ? names.nameOf(identity) : null;
        };
      }

      function trafficIndexNote(answer, error) {
        if (error) return `request index unavailable (${error}); last rows kept`;
        const coverage = answer.index;
        const notes = [];
        if (!coverage.complete) {
          const end = Number(coverage.store_end);
          notes.push(`indexing ${end ? Math.floor(Number(coverage.indexed_end) * 100 / end) : 0}%`);
        }
        if (coverage.malformed_records !== '0') notes.push(countText(coverage.malformed_records, 'unreadable record'));
        return notes.join(' · ');
      }

      function trafficIndexQuery(origin, names = globalThis.RebEvidenceNames?.controller?.() ?? null) {
        const filter = trafficParseFilter(elements.requestFilter.value);
        return trafficIndexParameters({sort: state.trafficSort, direction: state.trafficSortDirection, needle: filter.needle,
          tabId: state.requestTabId, domain: state.requestDomain, type: state.requestType, named: trafficNamedRoots(names, filter.text, origin),
          flags: state.trafficFlags, range: state.trafficRange});
      }

      function wantTrafficIndex(index, {start, origin = state.sessionMode === 'demo' ? 'demo' : 'live', query = trafficIndexQuery(origin)}) {
        return index.want({query, start, origin, locate: [state.selectedRequestId]});
      }

      function renderIndexedRequests(index) {
        const container = elements.requestRows;
        const origin = state.sessionMode === 'demo' ? 'demo' : 'live', live = state.sessionMode === 'live';
        let answer = index.answer();
        if (answer && answer.document.index.epoch !== state.trafficIndexEpoch) {
          // A cleared or replaced store: rows read before it are not this session's.
          if (state.trafficIndexEpoch !== null) { state.trafficLoaded.clear(); rebuildTrafficRequests(); }
          state.trafficIndexEpoch = answer.document.index.epoch;
        }
        // Scopes first: a tab or domain the session no longer has resets its filter.
        if (answer) renderRequestScopes(trafficIndexScopes(answer.document));
        const filterKey = trafficRequestFilterKey();
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const query = trafficIndexQuery(origin, names);
        const covering = candidate => candidate?.query === query && candidate.origin === origin ? candidate : null;
        // The list moves to the new query only when it answers. Until then the
        // last rows and their scroll position stay, even if the read fails.
        if (covering(answer) && filterKey !== state.trafficFilterKey) {
          state.trafficNewIds.clear(); state.trafficPendingCount = 0; state.trafficSeenThrough = null;
          state.trafficWindowStart = 0; state.trafficWindowAnchor = null;
          if (state.trafficFilterKey !== null) container.scrollTop = 0;
          state.trafficFilterKey = filterKey;
        }
        const known = covering(answer)?.document.matching ?? 0;
        const start = trafficBlockStart(container, known, state.trafficWindowStart);
        state.trafficWindowStart = start;
        answer = wantTrafficIndex(index, {start, origin, query});
        const current = covering(answer);
        renderTrafficSortButtons();
        container.setAttribute('role', 'listbox');
        if (!current) {
          // Another query's rows stay until this one answers; they are never relabeled.
          if (!answer) renderTrafficEmpty('Reading the request index…');
          const failure = index.error();
          const block = container.trafficBlock;
          if (block) {
            const pending = failure ? 'Not loaded: the request index is unavailable' : 'Loading…';
            if (block.options.pending !== pending) renderTrafficRows(container, block.requests, {...block.options, pending, newIds: new Set()});
            renderTrafficRowSelection(container, state.selectedRequestId);
          }
          // The last answer's tab facets cover the whole session, so its count of
          // rows without a tab holds while another query is unanswered.
          const unresolved = answer?.document.facets?.tabs?.find(tab => tab.tab_id === '0')?.count;
          renderTrafficWindowStatus(null, answer ? answer.document.total : null, false,
            failure ? `${trafficIndexNote(null, failure)}, filter not applied` : 'reading the request index',
            answer ? {unresolved, headersLost: null} : null);
          return;
        }
        const page = current.document, matching = page.matching;
        if (current !== state.trafficAppliedAnswer) {
          if (live && state.trafficAppliedAnswer?.query === query && current.added > 0 && !trafficAtNewest()) state.trafficPendingCount += current.added;
          state.trafficAppliedAnswer = current;
        }
        if (!live || trafficAtNewest()) state.trafficPendingCount = 0;
        const length = Math.max(0, Math.min(TRAFFIC_ROW_LIMIT, matching - start));
        const rows = Array.from({length}, (_, offset) => {
          const at = start + offset - current.start;
          return at >= 0 && at < current.rows.length ? current.rows[at] : null;
        });
        const seen = state.trafficSeenThrough;
        const newIds = new Set(live && seen !== null ? rows.filter(row => row && row.indexRow.ordinal >= seen).map(row => row.id) : []);
        state.trafficSeenThrough = page.through;
        const mounted = new Set(rows.filter(Boolean).map(row => row.id));
        const located = page.located ?? {};
        const outside = id => id !== null && !mounted.has(id) && Object.hasOwn(located, id) && located[id] === null;
        // Undefined until an answer was asked for this row.
        const positionOf = id => mounted.has(id) ? start + rows.findIndex(row => row?.id === id) : located[id];
        const note = trafficIndexNote(page, index.error());
        const totals = {sizes: page.sizes, hiddenInternal: page.hidden_internal, headersLost: page.headers_lost,
          unresolved: page.facets.tabs.find(tab => tab.tab_id === '0')?.count ?? 0};
        const timeline = {first: page.timeline.first_time_ns === null ? null : BigInt(page.timeline.first_time_ns),
          last: page.timeline.last_time_ns === null ? null : BigInt(page.timeline.last_time_ns), buckets: page.timeline.buckets};
        state.trafficOverview?.render(timeline, state.trafficRange, trafficEmptyTimeline(page.total));
        renderTrafficWindowStatus(matching, page.total, outside(state.selectedRequestId), note, totals);
        renderTrafficLatest();
        renderRequestCount(matching, page.total, 'session');
        if (matching === 0) renderTrafficEmpty(trafficEmptyText(page.total), page.total > 0);
        else renderTrafficRows(container, rows, {start, total: matching, selectedId: state.selectedRequestId, newIds,
          onSelect: selectTrafficRow, onKey: moveRequestSelection, nameOf: trafficNameOf(names),
          pending: index.error() ? 'Not loaded: the request index is unavailable' : 'Loading…', scale: trafficScale(timeline)});
        state.trafficWindowAnchor = rows.find(Boolean)?.id ?? null;
        state.trafficRenderedView = {requests: state.requests, retainedCount: state.requests.length, filterKey, start,
          anchor: state.trafficWindowAnchor, answer: current, visibleCount: matching, totalCount: page.total, outside, positionOf, note, totals, mounted};
        finishTrafficFocus();
        finishTrafficReveal();
        // A loaded selection that gained records is read again, once per count.
        const selected = state.selectedRequestId !== null ? current.rows.find(row => row.id === state.selectedRequestId) : null;
        const loaded = selected && state.trafficLoaded.get(selected.id);
        const attempt = selected && `${selected.id}:${selected.indexRow.records}`;
        if (loaded && trafficRecordCount(loaded) < selected.indexRow.records && state.trafficLoadingId === null && state.trafficReloaded !== attempt) {
          state.trafficReloaded = attempt;
          loadTrafficRequest(selected, false);
        }
      }

      function updateSelectionSummary(request) {
        // A researcher name sits beside the raw URL and never replaces it.
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const researcherName = names?.nameFor('request', request) ?? null;
        const nameNode = document.querySelector('#selected-name'), rename = document.querySelector('#request-rename');
        if (nameNode) {
          nameNode.textContent = researcherName ?? '';
          nameNode.hidden = !researcherName;
          nameNode.title = researcherName ? `Researcher name: ${researcherName}. The captured URL beside it is unchanged.` : '';
        }
        if (rename) {
          const exact = Boolean(names?.identityFor('request', request));
          rename.disabled = !exact;
          rename.title = exact ? 'Rename this request (F2)' : request ? 'This request has no exact retained identity to name.' : 'Select a request to name it.';
        }
        if (!request) {
          elements.selectedMethod.textContent = '-';
          if (elements.selectedMethod.dataset) elements.selectedMethod.dataset.method = 'safe';
          elements.selectedStatus.textContent = '-';
          elements.selectedStatus.title = '';
          elements.selectedStatus.classList.remove('status-error', 'status-redirect', 'status-client', 'status-server');
          elements.selectedStatus.classList.add('status-neutral');
          elements.selectedUrl.textContent = state.trafficSelectionNotice || (state.requests.length ? 'Select a request to inspect its evidence.' : 'No request selected');
          elements.selectedUrl.title = '';
          elements.requestCopyUrl.disabled = true;
          return;
        }
        elements.selectedMethod.textContent = request.method;
        if (elements.selectedMethod.dataset) elements.selectedMethod.dataset.method = typeof trafficMethodClass === 'function' ? trafficMethodClass(request.method) : 'safe';
        const ended = typeof trafficSocketEnd === 'function' ? trafficSocketEnd(request)?.toLowerCase() : undefined;
        elements.selectedStatus.textContent = request.unfollowedRedirect ? request.status : request.shields ?? (request.blockedReason ? 'blocked' : request.endLost ? 'end lost' : ended ?? request.status);
        // Until an index answer holds the row, its Pending is the window's alone.
        elements.selectedStatus.title = request.status === 'pending' && !request.endLost &&
          typeof trafficIndexUnchecked === 'function' && trafficIndexUnchecked(request)
          ? 'Pending in the newest window. The request index, which alone records an end the renderer could not join (End lost), has not answered for this request yet.'
          : request.unfollowedRedirect && typeof trafficStatusCell === 'function' ? trafficStatusCell(request).title : '';
        const numericStatus = Number(request.status);
        const failed = Boolean(request.failed) || Number.isFinite(numericStatus) && numericStatus >= 400;
        elements.selectedStatus.classList.toggle('status-error', failed);
        // The strip shares the ledger's status classes, so a 404 reads the same in both.
        elements.selectedStatus.classList.toggle('status-redirect', !failed && numericStatus >= 300 && numericStatus < 400);
        elements.selectedStatus.classList.toggle('status-client', !request.failed && numericStatus >= 400 && numericStatus < 500);
        elements.selectedStatus.classList.toggle('status-server', Boolean(request.failed) || numericStatus >= 500);
        elements.selectedStatus.classList.toggle('status-neutral', !failed && (!Number.isFinite(numericStatus) || request.status === 'pending'));
        const fullUrl = request.urlTruncated ? requestFullUrl(request) : null;
        elements.selectedUrl.textContent = request.origin === 'sample'
          ? `https://checkout.acme.test${request.path}`
          : request.hostOnly ? `${request.path} (host only metadata)`
            : fullUrl ?? (request.urlTruncated ? `${request.path}… (truncated)` : request.path);
        elements.selectedUrl.title = elements.selectedUrl.textContent;
        // The menu says which of its copies this row allows.
        elements.requestCopyUrl.disabled = false;
      }
