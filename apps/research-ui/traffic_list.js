// The Traffic list's state around its rows: the requests rebuilt from each poll
// and request index answer with the index-only facts, the tab and domain scope
// strip, the footer's window status and its bodies-not-kept notice, the sort
// buttons and the empty and unread states. Declarations only: loading it uses
// nothing that app.js or a later script defines.

      function rebuildTrafficRequests() {
        // Hidden Traffic must not keep the previous request snapshot alive.
        state.trafficRenderedView = null;
        const loaded = state.trafficLoaded;
        // The selection keeps its last window copy, so it survives leaving the window (#437).
        const selected = state.selectedRequestId === null ? null : state.nativeRequests.find(request => request.id === state.selectedRequestId);
        if (loaded && selected && trafficRecordCount(selected) >= trafficRecordCount(loaded.get(selected.id))) loaded.set(selected.id, selected);
        // Without an index answer this list is state.requests itself, so only the selection may stay.
        if (loaded && !trafficIndexActive()) for (const id of loaded.keys()) if (id !== state.selectedRequestId) loaded.delete(id);
        if (!loaded?.size) {
          state.requests = state.nativeRequests;
          applyTrafficIndexAnswer();
          return;
        }
        // Rows read on selection stay selectable and replace a window copy with fewer records.
        const merged = state.nativeRequests.map(request => {
          const read = loaded.get(request.id);
          return read && trafficRecordCount(read) > trafficRecordCount(request) ? read : request;
        });
        const windowIds = new Set(state.nativeRequests.map(request => request.id));
        for (const [id, request] of loaded) if (!windowIds.has(id)) merged.push(request);
        state.requests = merged;
        applyTrafficIndexAnswer();
      }

      // A service_worker_end_lost gap names its row by initiator fields, not
      // request ID, so neither the network window nor a row's store read holds
      // it; the index row does (protocol/native-network-v3.md). In place, since
      // each poll builds fresh rows and the rebuild marks them again.
      function markTrafficEndLost(request) {
        if (request.endLost) return;
        request.endLost = true;
        if (request.rank < 5 && !request.failed && !request.interrupted) request.status = 'incomplete';
      }

      // Every retained row takes the index-only facts of its row in the last
      // index answer. Polls and index answers arrive in either order, so both
      // run this: a poll for its fresh rows, an answer for the rows it names.
      function applyTrafficIndexAnswer() {
        const rows = state.trafficIndex?.answer?.()?.rows ?? [];
        const indexed = new Map(rows.map(row => [row.id, row]));
        if (indexed.size) for (const request of state.requests) if (indexed.has(request.id)) copyTrafficIndexFacts(request, indexed.get(request.id));
      }

      // The index alone knows End lost, every row's body answer (a window row
      // can lack its response_started), the row a reuse names with its body,
      // and a store copy's tabs (protocol/request-index-v2.md). Copied in
      // place; the row is then checked against the index.
      function copyTrafficIndexFacts(request, indexed) {
        if (!indexed) return;
        if (indexed.endLost) markTrafficEndLost(request);
        if (indexed.shields) request.shields = indexed.shields;
        if (indexed.headersLost) request.headersLost = indexed.headersLost;
        if (indexed.socket) request.socket = indexed.socket;
        // A watch match's rule, where no decode came with the record (the
        // stored-evidence window's own event window carries none).
        if (indexed.watch && (!request.watch || request.watch.ruleRead === false)) request.watch = indexed.watch;
        if (indexed.memoryCacheSourceRow) request.memoryCacheSourceRow = indexed.memoryCacheSourceRow;
        // The other row of a CORS preflight, which a store copy or a window that lost it cannot name.
        if (indexed.preflightFor) request.preflightFor = indexed.preflightFor;
        if (indexed.preflights?.length) request.preflights = indexed.preflights;
        if (indexed.responseBodyIndex) request.responseBodyIndex = indexed.responseBodyIndex;
        // A window row without its response_started cannot tell that a
        // stopped request's zero lengths say nothing (requestSizes).
        if ((indexed.failed || indexed.interrupted) && indexed.transferSize === null) {
          Object.assign(request, {transferSize: null, resourceSize: indexed.resourceSize});
        }
        // Tab sets and links have no request ID, so a store read lacks them;
        // window rows link their own from the window's tab records.
        if (request.tabsFromIndex) {
          Object.assign(request, {tabIds: indexed.tabIds, tabLink: indexed.tabLink, tabLinkLabel: indexed.tabLinkLabel,
            extensionId: indexed.extensionId, tabReason: indexed.tabReason});
        }
        request.indexChecked = true;
      }

      // The newest window keeps no gap records (event_window.rs), so until an
      // index answer has held a row, its Pending cannot rule out End lost.
      function trafficIndexUnchecked(request) {
        return Boolean(request && state.trafficIndex && state.sessionMode !== 'preview' && request.origin !== 'sample' &&
          !request.indexRow && request.indexChecked !== true);
      }

      // What the selected row shows from the index: an answer that changes it
      // redraws the strip and the inspector, as the table already follows it.
      function trafficIndexFactsKey(request) {
        return request ? JSON.stringify([request.endLost, request.status, request.indexChecked, request.tabIds, request.tabLink,
          request.extensionId, request.tabReason, request.shields, request.responseBodyIndex, request.memoryCacheSourceRow, request.watch,
          request.preflightFor, request.preflights, request.headersLost, request.socket]) : null;
      }

      // Each index answer, first or later, reaches the rows retained for
      // selection, so the inspector never keeps a Pending the table has
      // replaced with End lost.
      function trafficIndexChanged() {
        const selected = state.selectedRequestId === null ? null : state.requests.find(request => request.id === state.selectedRequestId);
        const before = trafficIndexFactsKey(selected);
        applyTrafficIndexAnswer();
        renderRequests();
        renderNetworkNotice();
        const current = state.selectedRequestId === null ? null : state.requests.find(request => request.id === state.selectedRequestId);
        if (current && (current !== selected || trafficIndexFactsKey(current) !== before)) {
          updateSelectionSummary(current);
          renderInspector();
        }
      }

      function requestDomain(request) { return trafficRequestDomain(request); }

      function requestTabGroups() {
        const groups = new Map();
        state.requests.forEach(request => requestTabsOf(request).forEach(id => {
          const group = groups.get(id) ?? {id, requests: [], firstTimestamp: request.firstTimestamp};
          group.requests.push(request);
          if (request.firstTimestamp < group.firstTimestamp) group.firstTimestamp = request.firstTimestamp;
          groups.set(id, group);
        }));
        return [...groups.values()].sort((left, right) =>
          left.firstTimestamp < right.firstTimestamp ? -1 : left.firstTimestamp > right.firstTimestamp ? 1 : 0);
      }

      function trafficLocalScopes() {
        const groups = requestTabGroups().map(group => ({id: group.id, count: group.requests.length,
          domains: [...new Set(group.requests.map(requestDomain))],
          title: group.requests.map(request => String(request.tabTitle ?? '').trim()).find(Boolean),
          page: globalThis.RebRequestTabs?.tabPage(group.requests) ?? null}));
        const scoped = state.requests.filter(requestInScope);
        const domainCounts = new Map();
        for (const request of scoped) { const domain = requestDomain(request); domainCounts.set(domain, (domainCounts.get(domain) ?? 0) + 1); }
        return {total: state.requests.length, groups, scopedCount: scoped.length,
          domains: [...domainCounts.keys()].sort((left, right) => left.localeCompare(right)).map(domain => [domain, domainCounts.get(domain)])};
      }

      function trafficIndexScopes(answer) {
        // Rows with no tab are a capture error listed from the footer, not a tab.
        const groups = answer.facets.tabs.filter(tab => tab.tab_id !== '0').map(tab => ({id: tab.tab_id,
          count: tab.count, domains: tab.domains, title: null, page: tab.page ?? null}));
        const unresolved = answer.facets.tabs.find(tab => tab.tab_id === '0')?.count ?? 0;
        return {total: answer.through, groups, unresolved, domains: answer.facets.domains.map(entry => [entry.domain, entry.count]),
          scopedCount: state.requestTabId === 'all' ? answer.through
            : state.requestTabId === 'unresolved' ? unresolved : groups.find(group => group.id === state.requestTabId)?.count ?? 0};
      }

      // What Traffic calls each browser tab, by tab ID ({label, full, menu}). Every
      // screen that names a tab asks here, so a tab has one name in the app.
      const trafficTabNames = groups => new Map(RebRequestTabs.tabNames(groups, requestDomain, trafficShortName)
        .map((names, index) => [groups[index].id, names]));

      // The names over the whole session once the request index answered, over the
      // newest requests before that. Kept until either changes.
      let namedTabs = {source: null, names: new Map()};
      function browserTabNames() {
        const source = (trafficIndexActive() ? state.trafficIndex.answer() : null) ?? state.requests;
        if (namedTabs.source !== source) {
          namedTabs = {source, names: trafficTabNames((source.document ? trafficIndexScopes(source.document) : trafficLocalScopes()).groups)};
        }
        return namedTabs.names;
      }

      // A strip of tab chips, one per scope {id, label, count, title, menu}. Chips
      // stay the same elements across polls, so focus and hover do.
      function renderTabChips(strip, scopes, selectedId, className, select) {
        const old = new Map([...strip.children].map(button => [button.dataset.scopeId, button]));
        const focused = strip.contains(document.activeElement) ? document.activeElement : null;
        const chips = scopes.map(scope => {
          let button = old.get(scope.id);
          if (!button) {
            button = document.createElement('button');
            button.type = 'button';
            button.className = className;
            button.dataset.scopeId = scope.id;
            button.setAttribute('role', 'tab');
            button.append(document.createElement('strong'), document.createElement('span'));
            button.addEventListener('click', () => {
              select(scope.id);
              strip.querySelector('[aria-selected="true"]')?.focus({preventScroll: true});
            });
            button.addEventListener('keydown', event => {
              if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
              event.preventDefault();
              const tabs = [...strip.children], current = tabs.indexOf(button);
              const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
                : (current + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
              tabs[next].click();
            });
          }
          button.setAttribute('aria-selected', String(selectedId === scope.id));
          button.tabIndex = selectedId === scope.id ? 0 : -1;
          if (button.children[0].textContent !== scope.label) button.children[0].textContent = scope.label;
          if (button.children[1].textContent !== scope.count) button.children[1].textContent = scope.count;
          button.title = scope.title;
          button.dataset.menuLabel = scope.menu ?? scope.label;
          return button;
        });
        chips.forEach((chip, index) => {
          if (strip.children[index] !== chip) strip.insertBefore(chip, strip.children[index] ?? null);
        });
        while (strip.children.length > chips.length) strip.lastElementChild.remove();
        fitTabChips(strip);
        if (focused && document.activeElement !== focused) (chips.includes(focused) ? focused : chips[0])?.focus({preventScroll: true});
      }

      // `countsKnown` is false until anything has been read; zero would misstate the session.
      function renderRequestScopes(scopes = trafficLocalScopes(), countsKnown = true) {
        const groups = scopes.groups;
        const availableTabs = new Set(groups.map(group => group.id));
        if (state.requestTabId !== 'all' && !availableTabs.has(state.requestTabId) &&
            !(state.requestTabId === 'unresolved' && (scopes.unresolved === undefined
              ? state.requests.some(request => !requestTabsOf(request).length) : scopes.unresolved > 0))) state.requestTabId = 'all';
        const names = trafficTabNames(groups);
        renderTabChips(elements.requestTabScopes, [
          {id: 'all', label: 'All tabs', count: countsKnown ? String(scopes.total) : '', title: 'Show requests from every captured browser tab, each once'},
          ...groups.map(group => ({id: group.id, ...names.get(group.id), count: countsKnown ? String(group.count) : '',
            title: group.id.startsWith('extension:') ? `Extension ${group.id.slice(10)} · ${group.domains.join(', ')}`
              : `${names.get(group.id).full} · ${group.domains.join(', ')} · tab id ${group.id}`}))
        ], state.requestTabId, 'request-tab-scope', id => {
          state.requestTabId = id;
          state.requestDomain = 'all';
          renderRequests();
        });

        const domains = scopes.domains.map(([domain]) => domain);
        if (state.requestDomain !== 'all' && !domains.includes(state.requestDomain)) state.requestDomain = 'all';
        const oldOptions = new Map([...elements.requestDomain.children].map(option => [option.value, option]));
        const options = [['all', countsKnown ? `All domains (${scopes.scopedCount})` : 'All domains'], ...scopes.domains.map(([domain, count]) => [domain, `${domain} (${count})`])]
          .map(([value, label]) => {
            const option = oldOptions.get(value) ?? document.createElement('option'); option.value = value;
            if (option.textContent !== label) option.textContent = label;
            return option;
          });
        options.forEach((option, index) => {
          if (elements.requestDomain.children[index] !== option) elements.requestDomain.insertBefore(option, elements.requestDomain.children[index] ?? null);
        });
        while (elements.requestDomain.children.length > options.length) elements.requestDomain.lastElementChild.remove();
        elements.requestDomain.value = state.requestDomain;
        // A long domain truncates in the closed control; the tooltip holds the full value.
        elements.requestDomain.title = elements.requestDomain.selectedOptions?.[0]?.textContent ?? '';
      }

      // The strip shows whole chips only, never one cut at its edge. Chips past
      // its width are hidden and listed in the "+N tabs" menu after it, which
      // selects them; the selected chip always stays in the strip. Widths are
      // read only when the chips or the selection change, or the row resizes.
      function fitTabChips(strip, force = false) {
        const more = strip?.nextElementSibling;
        if (!more?.classList?.contains('request-tab-more')) return;
        const chips = [...strip.children];
        const key = JSON.stringify(chips.map(chip => [chip.dataset.scopeId, chip.dataset.menuLabel, chip.textContent, chip.getAttribute('aria-selected')]));
        if (!more.fitObserver && typeof ResizeObserver === 'function') {
          more.fitObserver = new ResizeObserver(() => fitTabChips(strip, true));
          more.fitObserver.observe(strip.parentElement);
        }
        if (!more.fitWired) {
          more.fitWired = true;
          more.addEventListener('change', () => {
            const chip = [...strip.children].find(node => node.dataset.scopeId === more.value);
            more.value = '';
            chip?.click();
          });
        }
        if (!force && more.fitKey === key) return;
        const width = strip.parentElement.clientWidth;
        // Off screen there is nothing to fit; the observer fits it once shown.
        if (!(width > 0)) { more.fitKey = null; return; }
        more.fitKey = key;
        for (const chip of chips) chip.hidden = false;
        more.hidden = true;
        strip.dataset.measuring = 'true';
        const widths = chips.map(chip => chip.getBoundingClientRect().width);
        delete strip.dataset.measuring;
        const gap = parseFloat(getComputedStyle(strip).columnGap) || 0;
        const selected = chips.findIndex(chip => chip.getAttribute('aria-selected') === 'true');
        // The menu is measured at its widest label before the chips are fitted,
        // and keeps that width: a closed select otherwise widens to its longest option.
        let menuWidth = 0;
        if (chips.length > 1) {
          more.hidden = false;
          more.style.width = '';
          more.replaceChildren(new Option(`+${countText(chips.length - 1, 'tab')}`, ''));
          menuWidth = more.getBoundingClientRect().width;
        }
        // The strip at its narrowest: the selected tab whole and, beside other
        // tabs, the menu. watchTrafficSplit (traffic_view.js) puts the strip on
        // the filter's line only where this much fits.
        const kept = selected >= 0 ? widths[selected] : chips.length === 1 ? widths[0] : 0;
        const need = String(Math.ceil(kept + (menuWidth ? (kept ? gap : 0) + menuWidth : 0)));
        if (strip.parentElement.dataset.need !== need) strip.parentElement.dataset.need = need;
        if (widths.reduce((sum, value) => sum + value, 0) + gap * Math.max(0, chips.length - 1) <= width + 0.5) { more.hidden = true; return; }
        more.style.width = `${menuWidth}px`;
        const budget = width - menuWidth - gap;
        let used = selected >= 0 ? widths[selected] : -gap, full = false;
        const hidden = chips.filter((chip, index) => {
          if (index === selected) return false;
          if (!full && used + gap + widths[index] <= budget) { used += gap + widths[index]; return false; }
          full = true;
          return true;
        });
        for (const chip of hidden) chip.hidden = true;
        const label = `+${hidden.length} ${hidden.length === 1 ? 'tab' : 'tabs'}`;
        more.replaceChildren(new Option(label, ''), ...hidden.map(chip =>
          new Option(`${chip.dataset.menuLabel}${chip.children[1].textContent ? ` (${chip.children[1].textContent})` : ''}`, chip.dataset.scopeId)));
        more.value = '';
        more.title = `${hidden.length} more browser ${hidden.length === 1 ? 'tab' : 'tabs'}`;
      }

      // A row linked to several tabs is in each of them; no tab is a capture error.
      function requestTabsOf(request) {
        return globalThis.RebRequestTabs?.rowTabs(request) ?? (request.tabId && request.tabId !== '0' ? [request.tabId] : []);
      }

      function requestInScope(request) {
        if (state.requestTabId === 'all') return true;
        const tabs = requestTabsOf(request);
        return state.requestTabId === 'unresolved' ? tabs.length === 0 : tabs.includes(state.requestTabId);
      }

      function trafficRequestFilterKey() {
        const range = state.trafficRange;
        return JSON.stringify([state.requestTabId, state.requestDomain, state.requestType,
          elements.requestFilter.value.trim().toLowerCase(),
          state.trafficSort, state.trafficSortDirection, state.trafficFlags, range && `${range.from}:${range.to}`]);
      }

      // Bodies and full URLs a session listed but did not keep: the artifact
      // receiver refused them to keep its free-disk reserve, or a session an
      // older browser recorded used a content budget of that browser. The
      // counts are the session summary's, which covers the whole session (its
      // newest 64 MiB of events); until it answers, or when it is older than
      // the loaded rows, the loaded rows give a lower bound.
      const TRAFFIC_NOT_KEPT = [
        {key: 'disk_reserve', label: 'Disk reserve reached', one: 'body', many: 'bodies',
          meaning: 'not stored, to keep the free-disk reserve. Free disk space to keep later bodies',
          reasons: [['request_body', 'not_captured_disk_reserve'], ['response_body', 'not_captured_disk_reserve']],
          refused: (request, late) => [request.body, request.responseBody].some(body => body?.state === 'not_captured_disk_reserve' ||
            (body && late.has(`${body.sessionId}:${body.artifactId}`)))},
        {key: 'session_budget', label: 'Older content budget', one: 'body or URL', many: 'bodies or URLs',
          meaning: 'not kept by the browser that recorded this session. Current capture keeps every body whole',
          reasons: [['request_body', 'not_captured_session_budget'], ['request_target', 'not_retained_session_budget'],
            ['response_body', 'not_captured_session_budget']],
          refused: request => request.body?.state === 'not_captured_session_budget' ||
            request.fullTarget?.retention === 'not_retained_session_budget' || request.responseBody?.state === 'not_captured_session_budget'},
      ];
      function renderTrafficNotKept() {
        const notice = document.querySelector('#request-not-kept');
        if (!notice) return;
        const loaded = TRAFFIC_NOT_KEPT.map(() => 0);
        // A body the browser had read before the refusal arrived says
        // `captured`; a later failure of its artifact names the reserve.
        const late = new Set(state.events.filter(event => event.type === 'artifact_capture_failed' && decodePayload(event) === 'disk_reserve')
          .map(event => `${event.session_id}:${event.artifact_id}`));
        for (const request of state.requests) TRAFFIC_NOT_KEPT.forEach((entry, index) => { if (entry.refused(request, late)) loaded[index] += 1; });
        // Every session's summary is read once, a stored one included, since a
        // refusal can be outside the loaded rows; it is read again, at most
        // every 30 s, in a content session or while a refusal shows.
        const last = state.trafficNotKept?.use ?? null;
        const counted = last && Object.values(last.counts).some(Boolean);
        if (!last || counted || state.requestContentCaptureEnabled || loaded.some(Boolean)) refreshTrafficNotKept();
        const use = state.trafficNotKept?.use ?? null;
        // Exact only while nothing has arrived since the summary was read: a
        // live session whose event store changed, or a read that failed after
        // it, makes the figure a lower bound. Other backends gain no events.
        const current = Boolean(use) && !use.stale &&
          (state.sessionMode !== 'live' || (use.marker !== null && use.marker === (state.eventEtag ?? null)));
        const shown = TRAFFIC_NOT_KEPT.map((entry, index) => {
          const summary = use ? use.counts[entry.key] ?? 0 : null;
          const count = Math.max(loaded[index], summary ?? 0);
          return {entry, count, exact: summary !== null && current && !use.bounded && summary >= loaded[index]};
        }).filter(item => item.count > 0);
        notice.hidden = shown.length === 0;
        const toggle = notice.querySelector('#request-not-kept-toggle'), line = notice.querySelector('#request-not-kept-text');
        if (!shown.length) {
          if (line) line.textContent = '';
          toggleTrafficNotKept(false);
          return;
        }
        const text = `${shown.map(({entry, count, exact}) => `${entry.label}: ${exact ? '' : 'at least '}`
          + `${count.toLocaleString('en-US')} ${count === 1 ? entry.one : entry.many} ${entry.meaning}`).join(' · ')}.`;
        if (line && line.textContent !== text) line.textContent = text;
        // The short stacked layout shows only this one-line button while a
        // request is open; it opens the sentence beside it (placeTrafficNotKept).
        const label = shown.length === 1 ? shown[0].entry.label : 'Bodies not kept';
        if (toggle && toggle.textContent !== label) toggle.textContent = label;
        placeTrafficNotKept();
      }

      function toggleTrafficNotKept(open) {
        const notice = document.querySelector('#request-not-kept');
        const toggle = notice?.querySelector('#request-not-kept-toggle');
        if (!toggle) return;
        const next = open ?? notice.dataset.expanded !== 'true';
        notice.dataset.expanded = String(next);
        toggle.setAttribute('aria-expanded', String(next));
        placeTrafficNotKept();
      }

      // The stacked layout's open sentence is fixed to the window (traffic_ledger.css):
      // above its button when it fits there or that side has more room, below
      // it otherwise, and always inside the window. Elsewhere the sentence is
      // in the footer's flow and keeps no placement.
      function placeTrafficNotKept() {
        const notice = document.querySelector('#request-not-kept');
        const toggle = notice?.querySelector('#request-not-kept-toggle');
        const line = notice?.querySelector('#request-not-kept-text');
        if (!toggle || !line) return;
        line.style.left = line.style.top = '';
        if (notice.dataset.expanded !== 'true' || getComputedStyle(line).position !== 'fixed') return;
        const anchor = toggle.getBoundingClientRect(), gap = 6, edge = 4;
        const width = line.offsetWidth, height = line.offsetHeight;
        const above = anchor.top - gap - edge, below = innerHeight - anchor.bottom - gap - edge;
        const top = height <= above || above >= below ? anchor.top - gap - height : anchor.bottom + gap;
        line.style.left = `${Math.max(edge, Math.min(anchor.right - width, innerWidth - width - edge))}px`;
        line.style.top = `${Math.max(edge, Math.min(top, innerHeight - height - edge))}px`;
      }

      // The summary's counts of bodies not kept, whether they cover less than
      // the whole store (still indexing, or stopped at a record it cannot
      // read), and the event poll's tag when it was read (`marker`), so a later
      // store change is known. Read at most every 30 s while Traffic shows; a
      // refused or malformed read keeps the last answer, marked stale.
      function refreshTrafficNotKept() {
        const use = state.trafficNotKept;
        if (typeof fetch !== 'function' || use?.pending || (use && Date.now() - use.at < 30000)) return;
        if (document.querySelector('#screen-traffic')?.hidden === true) return;
        state.trafficNotKept = {at: Date.now(), pending: true, use: use?.use ?? null};
        const marker = state.eventEtag ?? null;
        const integer = text => /^(0|[1-9][0-9]{0,19})$/.test(text ?? '') ? Number(text) : null;
        fetch('/api/session/summary', {cache: 'no-store'})
          .then(response => response.ok ? response.json() : null)
          .then(summary => {
            if (!Array.isArray(summary?.checks)) throw new Error('No session summary');
            // The Cookies tab names Chromium's numbers itself and says when they may be named wrongly.
            state.chromiumNamesDiffer = summary.checks.some(check => check?.code === 'chromium_names_of_another_version');
            const next = {counts: {}, marker, stale: false,
              bounded: summary.events?.scope !== 'store'};
            for (const entry of TRAFFIC_NOT_KEPT) {
              for (const check of summary.checks) {
                if (check?.code !== 'request_content_not_retained' ||
                    !entry.reasons.some(([category, reason]) => check.category === category && check.reason === reason)) continue;
                next.counts[entry.key] = (next.counts[entry.key] ?? 0) + (integer(check.count) ?? 0);
              }
            }
            state.trafficNotKept = {at: Date.now(), pending: false, use: next};
          })
          .catch(() => {
            const kept = state.trafficNotKept?.use ?? null;
            state.trafficNotKept = {at: Date.now(), pending: false, use: kept && {...kept, stale: true}};
          })
          .finally(renderTrafficNotKept);
      }

      // How many matching requests each total leaves out, or '' for none.
      function trafficUnknownSizes(sizes) {
        const transfer = sizes?.transferred_unknown ?? 0, resource = sizes?.resources_unknown ?? 0;
        const named = (count, kind) => `${count.toLocaleString('en-US')}\u00a0${kind}`;
        if (!transfer && !resource) return '';
        const counts = transfer === resource ? named(transfer, 'size')
          : [transfer && named(transfer, 'transfer'), resource && named(resource, 'resource')].filter(Boolean).join(' and ') + ' size';
        return `${counts}${Math.max(transfer, resource) === 1 ? '' : 's'} unknown`;
      }

      // A null visible count is a query the request index has not answered yet.
      // `totals`: the index's matching sizes, hidden browser-internal rows, rows that lost
      // headers or cookies (null while they are not counted yet) and rows without a tab.
      function renderTrafficWindowStatus(visibleCount, totalCount, outside, note = '', totals = null) {
        const bytes = value => trafficBytesLabel(value).replace(' ', '\u00a0');
        // A count is [text, true]: it stays on one line. Other items may wrap, and one may have a tooltip.
        const items = [];
        // A null total is a session nothing has been read from yet: no counts, the note leads.
        if (totalCount !== null) {
          // The part that is listed is named only while a filter leaves some out.
          items.push([`${visibleCount === null || visibleCount === totalCount ? '' : `${visibleCount.toLocaleString('en-US')} / `}${countText(totalCount, 'request')}`, true]);
          if (totals?.sizes) items.push([`${bytes(totals.sizes.transferred)} transferred`, true], [`${bytes(totals.sizes.resources)} resources`, true]);
          if (totals?.hiddenInternal) items.push([`${totals.hiddenInternal.toLocaleString('en-US')}\u00a0browser-internal hidden`, true]);
        }
        const unknown = trafficUnknownSizes(totals?.sizes);
        if (totalCount !== null && unknown) items.push([unknown, false, 'Left out of the totals: still open, or ended before the browser recorded a size.']);
        // An item's leading number stays on the line of the word it counts.
        for (const [text, why] of globalThis.RebNetworkScope?.captureExclusionItems(state.captureExclusions) ?? []) items.push([text.replace(' ', '\u00a0'), false, why]);
        if (outside) items.push(['Selection outside filter', false]);
        if (note) items.push([note, false]);
        if (totalCount === null && items.length) items[0][0] = items[0][0].replace(/^./, letter => letter.toUpperCase());
        // Each item is its own span, so a narrow footer breaks lines between
        // items and never inside a count, such as "98.0 kB transferred". The
        // text is the items joined by " · ", each separator ending the item
        // before it in a span of its own. Beside a short stacked inspector the
        // footer's buttons follow the counts (traffic_ledger.css), which hides the last
        // count's separator.
        const status = document.querySelector('#request-window-status');
        if (status.textContent !== items.map(([text]) => text).join(' · ')) {
          const lastCount = items.findLastIndex(([, count]) => count);
          status.replaceChildren(...items.map(([text, count, title], index) => {
            const span = document.createElement('span');
            if (count) span.className = 'request-window-count';
            if (title) span.title = title;
            const label = document.createElement('span');
            label.textContent = text;
            span.append(label);
            if (index < items.length - 1) {
              const separator = document.createElement('span');
              separator.className = 'request-window-separator';
              if (index === lastCount) separator.dataset.lastCount = 'true';
              separator.textContent = ' · ';
              span.append(separator);
            }
            return span;
          }));
        }
        const unresolved = totals?.unresolved ?? state.requests.filter(request => globalThis.RebRequestTabs?.isUnresolved(request)).length;
        const errors = document.querySelector('#request-unresolved');
        errors.hidden = unresolved === 0;
        errors.textContent = globalThis.RebRequestTabs?.unresolvedNotice(unresolved) ?? '';
        errors.setAttribute('aria-pressed', String(state.requestTabId === 'unresolved'));
        // Lost headers and cookies are one footer item, with their reasons a click
        // away. Rows that wait for another query's answer keep the count of theirs.
        if (typeof renderTrafficHeadersLost === 'function' && totals?.headersLost !== null) {
          renderTrafficHeadersLost(document.querySelector('#request-header-gaps'),
            document.querySelector('#request-header-gaps-detail'), totals?.headersLost, state.lateHeaderRecords);
        }
        renderTrafficNotKept();
      }

      // The waterfall spans the selected time range, else the timeline of every matching start.
      function trafficScale(timeline) {
        if (!timeline || timeline.first === null) return null;
        const range = state.trafficRange;
        const [start, end] = range ? [range.from, range.to] : [timeline.first, timeline.last];
        return {start, end: end > start ? end : start + 1n, origin: timeline.first};
      }

      function renderTrafficSortButtons() {
        document.querySelectorAll('[data-request-sort]').forEach(button => {
          const active = button.dataset.requestSort === state.trafficSort;
          button.setAttribute('aria-pressed', String(active));
          button.setAttribute('aria-label', `${button.dataset.column ?? button.dataset.requestSort}: ${active ? state.trafficSortDirection === 1 ? 'ascending' : 'descending' : 'not sorted'}. Activate to ${
            active ? state.trafficSortDirection === 1 ? 'reverse' : 'restore capture order' : 'sort'}.`);
          button.querySelector('span').textContent = active ? state.trafficSortDirection === 1 ? ' ↑' : ' ↓' : '';
        });
      }

      function renderTrafficEmpty(text, filtered = false) {
        const shown = elements.requestRows.children[0];
        // A poll that changes nothing keeps the button and its focus.
        if (elements.requestRows.trafficBlock === null && shown?.className === 'request-empty' && shown.textContent === `${text}${filtered ? 'Clear filters' : ''}`) return;
        const empty = document.createElement('div');
        empty.className = 'request-empty';
        empty.setAttribute('role', 'status');
        const reason = document.createElement('span');
        reason.textContent = text;
        empty.append(reason);
        if (filtered) {
          const clear = document.createElement('button');
          clear.type = 'button';
          clear.className = 'secondary-button';
          clear.textContent = 'Clear filters';
          clear.addEventListener('click', clearTrafficFilters);
          empty.append(clear);
        }
        const hadFocus = elements.requestRows.contains(document.activeElement);
        // A later resize must not remount rows this empty state replaced.
        elements.requestRows.trafficBlock = null;
        elements.requestRows.replaceChildren(empty);
        elements.requestRows.tabIndex = 0;
        if (hadFocus) elements.requestRows.focus({preventScroll: true});
      }

      // Every filter that can hide a row, in the words of its control.
      function trafficActiveFilters() {
        const text = elements.requestFilter.value.trim(), flags = state.trafficFlags ?? {};
        return [text && `${flags.invert ? 'the inverted filter' : 'the filter'} ${text}`,
          state.requestType !== 'all' && `type ${trafficTypeLabel(state.requestType)}`,
          state.requestTabId !== 'all' && 'the selected tab', state.requestDomain !== 'all' && `domain ${state.requestDomain}`,
          state.trafficRange && 'the time range', flags.failed && 'Failed', flags.thirdParty && '3rd-party',
          flags.hideInternal && 'Hide internal'].filter(Boolean);
      }

      function clearTrafficFilters() {
        elements.requestFilter.value = '';
        Object.assign(state, {requestType: 'all', requestTabId: 'all', requestDomain: 'all', trafficRange: null,
          trafficFlags: {...state.trafficFlags, invert: false, thirdParty: false, failed: false}});
        document.querySelectorAll('.type-filter').forEach(button => button.setAttribute('aria-pressed', String(button.dataset.filter === 'all')));
        document.querySelectorAll('.request-flag[data-flag]').forEach(button => button.setAttribute('aria-pressed', 'false'));
        elements.requestFilter.focus();
        // Sources shares this one; it draws both lists again.
        setHideBrowserInternal(false);
        renderNetworkNotice();
      }

      // Why an empty list of WebSockets does not mean that none was opened.
      function trafficSocketsUnrecorded() {
        const recorded = state.trafficIndex?.answer()?.document.connections?.recorded;
        return recorded ? null : recorded === false ? 'This browser did not record WebSockets, so an empty list does not mean that no page opened one.'
          : 'Whether this browser recorded WebSockets is not read yet.';
      }

      // Why no row shows: the filters, or a session without requests. Only a
      // session still capturing can add one.
      function trafficEmptyText(total) {
        const unrecorded = state.requestType === 'socket' && state.sessionMode !== 'demo' ? trafficSocketsUnrecorded() : null;
        if (unrecorded) return unrecorded;
        if (total > 0) return `No requests match ${new Intl.ListFormat('en').format(trafficActiveFilters())}.`;
        if (state.sessionMode === 'demo') return 'No developer evidence is available.';
        if (state.sessionMode !== 'live') return state.events.length ? 'This session has no recorded requests.' : 'No capture session is running.';
        return state.sessionEnded ? 'This session ended without a recorded request.'
          : state.captureStopped ? 'No requests were recorded. Capture is stopped.'
            : 'No requests yet. Open a page in the session\'s browser.';
      }

      function trafficEmptyTimeline(total) {
        return total > 0 ? 'No requests match'
          : state.sessionMode === 'live' && !state.sessionEnded && !state.captureStopped ? 'No request timeline yet' : 'No requests recorded';
      }

      // Until a poll or an index read answers, the session's requests are
      // unknown, not zero: say so with the connection reason and show no counts.
      function trafficUnreadReason() {
        if (state.eventPollAnswered || state.trafficIndex?.answer()) return null;
        return {connecting: 'the local evidence broker has not answered yet',
          unresponsive: 'the local evidence broker did not answer within 10 seconds',
          unreachable: 'the local evidence broker is disconnected', malformed: 'the broker returned malformed event data'}[state.connection] ?? null;
      }

      // Until the index first answers, or without a backend, the newest window serves Traffic.
      function trafficIndexActive() {
        const index = state.trafficIndex;
        return Boolean(index) && state.sessionMode !== 'preview' && !(index.error() && !index.answer());
      }
