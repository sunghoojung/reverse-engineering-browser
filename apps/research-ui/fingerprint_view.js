// The Fingerprinting screen: the Rendering gallery, the signal surface overview
// and request profile, an event's detail, tab scopes and the activity list.
// Declarations only: loading it uses nothing that app.js or a later script
// defines.

      function renderFingerprintRendering(signalEvents) {
        // Every readback, newest first, a page at a time.
        const all = canvasRenderCaptures(signalEvents);
        const pages = Math.max(1, Math.ceil(all.length / nativeCanvasCaptureDisplayLimit));
        const page = state.canvasGalleryPage = Math.min(state.canvasGalleryPage ?? 0, pages - 1);
        const first = page * nativeCanvasCaptureDisplayLimit;
        const captures = all.slice(first, first + nativeCanvasCaptureDisplayLimit);
        syncCanvasPreviews(captures);
        if (!canvasGalleryVisible()) return;
        renderSignalSurfaceOverview(signalEvents);
        // Count only the exact current owners and prioritize newest captures.
        // Old DOM sources are removed below before any new source is assigned.
        for (const owner of state.canvasPreviewOwners?.values() ?? []) {
          delete owner.mounted;
        }
        let pixels = 0;
        for (const capture of captures) {
          const owner = capture.artifact && state.canvasPreviewOwners?.get(sourceIdentity(capture.artifact));
          if (!owner || owner.artifact !== capture.artifact || !owner.imageInfo || owner.imageError) continue;
          if (pixels + owner.imageInfo.pixels > canvasGalleryPixelLimit) {
            capture.previewReason = 'Preview omitted by the 16 Mi-pixel gallery budget. Original evidence is unchanged.';
            continue;
          }
          pixels += owner.imageInfo.pixels;
          owner.mounted = true;
          capture.width = owner.imageInfo.width; capture.height = owner.imageInfo.height;
        }
        const pageText = `Readbacks ${(first + 1).toLocaleString()}-${(first + captures.length).toLocaleString()} of ${all.length.toLocaleString()}, newest first`;
        elements.signalRenderCount.textContent = String(all.length);
        elements.signalRenderSummary.textContent = pages > 1 ? pageText : all.length
          ? `${all.length} canvas ${all.length === 1 ? 'readback' : 'readbacks'}` : 'No canvas readbacks';
        // Keep the native activation target alive across unchanged polling,
        // including a refresh between pointer-down and pointer-up. The stamp
        // contains only bounded render inputs, never another copy of image text.
        // Owner/object identity also matters: a replaced source must retire its
        // old image and handlers even when its visible metadata is unchanged.
        const owners = captures.map(capture => capture.artifact &&
          state.canvasPreviewOwners?.get(sourceIdentity(capture.artifact)));
        const stamp = JSON.stringify([state.canvasImageCaptureEnabled, state.artifactReceiverError, page, pages, all.length, captures.map((capture, index) => {
          const artifact = capture.artifact, owner = owners[index];
          return [capture.id, capture.context, capture.width, capture.height, capture.readback,
            capture.demo, capture.calls, capture.callsTruncated, capture.operationHash,
            signalEventKey(capture.evidenceEvent), matchingSignalProfileFamily(capture.evidenceEvent)?.confidence,
            capture.previewReason, artifact && sourceIdentity(artifact), artifact && sourceIsCurrent(artifact),
            artifact?.artifact_id, artifact?.content !== undefined, artifact?.contentTruncated,
            artifact?.loading, artifact?.loadError, artifact?.canvasPreviewNotice,
            owner?.mounted, owner?.imageInfo, owner?.imageError];
        })]);
        const previous = elements.signalRenderList.canvasRender;
        if (captures.length && previous?.stamp === stamp &&
            owners.every((owner, index) => owner === previous.owners[index] &&
              captures[index].artifact === previous.artifacts[index])) return;
        delete elements.signalRenderList.canvasRender;
        for (const owner of state.canvasPreviewOwners?.values() ?? []) { delete owner.image; delete owner.progress; }
        if (!captures.length) {
          elements.signalRenderList.querySelectorAll('img').forEach(image => image.removeAttribute('src'));
          elements.signalRenderList.replaceChildren(textElement(
            'div', 'signal-render-empty',
            'No Canvas readback has been captured. Activity from other fingerprint-relevant surfaces remains available.'
          ));
          return;
        }
        // Refreshing evidence must not close a researcher's expanded details or lose focus.
        const expanded = new Set([...elements.signalRenderList.querySelectorAll('details[open]')]
          .map(detail => detail.dataset.captureKey));
        const focused = document.activeElement?.matches('summary')
          ? document.activeElement.parentElement.dataset.captureKey : null;
        const focusedPage = document.activeElement?.dataset?.canvasPage ?? null;
        elements.signalRenderList.querySelectorAll('img').forEach(image => image.removeAttribute('src'));
        const pager = [];
        if (pages > 1) {
          const nav = document.createElement('nav');
          nav.className = 'signal-render-pager';
          nav.setAttribute('aria-label', 'Canvas readback pages');
          const button = (label, direction, disabled) => {
            const control = textElement('button', 'secondary-button signal-render-page', label);
            control.type = 'button'; control.disabled = disabled; control.dataset.canvasPage = label.toLowerCase();
            control.addEventListener('click', showCanvasGalleryPage.bind(null, direction));
            return control;
          };
          nav.append(button('Newer', -1, page === 0), textElement('span', '', `Page ${(page + 1).toLocaleString()} of ${pages.toLocaleString()}`),
            button('Older', 1, page === pages - 1));
          pager.push(nav);
        }
        elements.signalRenderList.replaceChildren(...pager, ...captures.map(renderCanvasCapture));
        if (focusedPage) {
          // Paging replaces its buttons; keep focus on one the researcher can press.
          const controls = [...elements.signalRenderList.querySelectorAll('.signal-render-page')];
          (controls.find(control => control.dataset.canvasPage === focusedPage && !control.disabled) ??
            controls.find(control => !control.disabled))?.focus({preventScroll: true});
        }
        elements.signalRenderList.querySelectorAll('details').forEach(detail => {
          detail.open = expanded.has(detail.dataset.captureKey);
          if (focused && detail.dataset.captureKey === focused) detail.querySelector('summary').focus({preventScroll: true});
        });
        elements.signalRenderList.canvasRender = {stamp, owners, artifacts: captures.map(capture => capture.artifact)};
      }

      function renderSignalSurfaceOverview(signalEvents) {
        const uniqueOperations = new Set(signalEvents.map(event =>
          `${event.category}:${decodePayload(event) || event.type}`));
        elements.signalOperationSummary.textContent = signalEvents.length
          ? `${uniqueOperations.size} unique operations` : 'No operations';
        const cards = [];
        fingerprintSignalLabels.forEach((label, category) => {
          const familyEvents = signalEvents.filter(event => event.category === category);
          const operations = new Map();
          familyEvents.forEach(event => {
            const operation = decodePayload(event) || signalTypeLabel(event.type);
            operations.set(operation, (operations.get(operation) ?? 0) + 1);
          });
          const top = [...operations.entries()].sort((left, right) =>
            right[1] - left[1] || left[0].localeCompare(right[0]))[0];
          const card = document.createElement('button');
          card.type = 'button';
          card.className = 'signal-surface-card';
          card.dataset.category = category;
          card.dataset.present = String(familyEvents.length > 0);
          card.title = `${operations.size} unique operations${top ? ` · ${top[0]} × ${top[1]}` : ' · Not observed'}`;
          card.setAttribute('aria-label', `${label}, ${familyEvents.length} events. Open activity.`);
          card.append(
            textElement('span', 'signal-surface-name', label),
            textElement('strong', '', String(familyEvents.length))
          );
          card.addEventListener('click', () => {
            state.signalCategoryFilter = category;
            state.signalView = 'activity';
            renderFingerprintActivity();
          });
          cards.push(card);
        });
        elements.signalSurfaceOverview.replaceChildren(...cards);
      }

      function renderSignalRequestProfile() {
        const selectedRequest = state.requests.find(request => request.id === state.selectedRequestId);
        if (state.signalProfileStatus === 'loading') {
          elements.signalRequestProfile.replaceChildren(textElement('div', 'signal-render-empty', 'Building the selected request profile…'));
          return;
        }
        if (!state.signalProfile || !selectedRequest) {
          elements.signalRequestProfile.replaceChildren(textElement(
            'div', 'signal-render-empty', 'Select a captured request to inspect its fingerprint-surface relationships.'
          ));
          return;
        }
        const summary = document.createElement('article');
        summary.className = 'signal-request-card';
        const head = document.createElement('header');
        const identity = document.createElement('div');
        identity.append(
          textElement('span', '', 'Selected request'),
          textElement('h3', '', `${selectedRequest.method} ${selectedRequest.path}`),
          textElement('p', '', `${state.signalProfile.signals.length} linked surface ${state.signalProfile.signals.length === 1 ? 'family' : 'families'} · ${signalCoverageLabel().toLowerCase()} coverage`)
        );
        const open = textElement('button', 'secondary-button', 'Open in Traffic');
        open.type = 'button';
        open.addEventListener('click', () => {
          state.inspectorTab = 'signals';
          state.trafficDetailOpen = true;
          showScreen('traffic', open);
          renderInspector();
        });
        head.append(identity, open);
        const grid = document.createElement('div');
        grid.className = 'signal-request-grid';
        fingerprintSignalLabels.forEach((label, category) => {
          const family = state.signalProfile.signals.find(signal => signal.category === category);
          const item = document.createElement('div');
          item.className = 'signal-request-family';
          item.dataset.present = String(Boolean(family));
          item.append(
            textElement('span', '', label),
            textElement('strong', '', family ? family.event_count : '0'),
            textElement('small', '', family
              ? `${family.confidence} · ${family.relation === 'parent_chain' ? 'parent chain' : 'same context'}`
              : 'not observed')
          );
          grid.append(item);
        });
        summary.append(head, grid);
        elements.signalRequestProfile.replaceChildren(summary);
      }

      function renderFingerprintDetail(event) {
        if (!event) {
          elements.signalDetail.replaceChildren(textElement(
            'div', 'signal-detail-empty',
            'Select a captured operation to inspect its evidence identifiers and request context.'
          ));
          return;
        }

        const familyLabel = fingerprintSignalLabels.get(event.category) ?? event.category;
        const payload = decodePayload(event) || signalTypeLabel(event.type);
        const profileFamily = matchingSignalProfileFamily(event);
        const selectedRequest = state.requests.find(request => request.id === state.selectedRequestId);
        const eyebrow = textElement('div', 'signal-detail-eyebrow', 'Fingerprint-relevant surface');
        const title = textElement('h2', '', payload);
        const subtitle = textElement('p', 'signal-detail-subtitle', `${familyLabel} · ${signalTypeLabel(event.type)}`);
        const badges = document.createElement('div');
        badges.className = 'signal-detail-badges';
        badges.append(textElement('span', '', 'Native event'));
        if (event.payload_truncated) badges.append(textElement('span', 'correlated', 'Payload truncated'));
        if (profileFamily) {
          badges.append(textElement(
            'span', profileFamily.confidence === 'observed' ? 'observed' : 'correlated',
            `${profileFamily.confidence === 'observed' ? 'Observed' : 'Correlated'} request profile`
          ));
        }

        const snapshot = document.createElement('section');
        snapshot.className = 'signal-detail-snapshot';
        snapshot.append(textElement('h3', '', 'What was observed'));
        const summaryFacts = document.createElement('dl');
        const tabId = signalTabKey(event);
        [
          ['Surface', familyLabel],
          ['Access', signalTypeLabel(event.type)],
          ['Browser tab', tabId === 'unattributed' ? 'Unattributed' : `Tab ID ${tabId}`],
          ['Arguments / return value', 'Not retained in event']
        ].forEach(([label, value]) => {
          summaryFacts.append(textElement('dt', '', label), textElement('dd', '', value));
        });
        snapshot.append(summaryFacts);

        const disclosure = document.createElement('details');
        disclosure.className = 'signal-evidence-disclosure';
        disclosure.append(textElement('summary', '', 'Evidence identifiers'));
        const facts = document.createElement('dl');
        facts.className = 'signal-facts';
        [
          ['event', signalEventKey(event)],
          ['tab', tabId],
          ['category', event.category],
          ['operation', event.type],
          ['time', RebEvidenceChips.formatEvidenceTime(integerText(event, 'monotonic_time_ns')).text],
          ['monotonic (ns)', integerText(event, 'monotonic_time_ns')],
          ['navigation', integerText(event, 'navigation_id')],
          ['frame', integerText(event, 'frame_id')],
          ['thread', String(event.thread_id)],
          ['artifact', integerText(event, 'artifact_id')],
          ['parent event', integerText(event, 'parent_event_id')]
        ].forEach(([label, value]) => {
          facts.append(textElement('dt', '', label), textElement('dd', '', value));
        });
        disclosure.append(facts);

        const content = [eyebrow, title, subtitle, badges, snapshot, disclosure];
        if (profileFamily && selectedRequest) {
          const context = document.createElement('section');
          context.className = 'signal-request-context';
          context.append(
            textElement('h3', '', 'Selected request profile'),
            textElement('p', '', `${selectedRequest.method} ${selectedRequest.path} · ${profileFamily.event_count} ${familyLabel} event${profileFamily.event_count === '1' ? '' : 's'} · ${profileFamily.relation === 'parent_chain' ? 'explicit parent chain' : 'same browser context'}`)
          );
          const openRequest = textElement('button', 'secondary-button', 'Open request Signals');
          openRequest.type = 'button';
          openRequest.addEventListener('click', () => {
            state.inspectorTab = 'signals';
            state.trafficDetailOpen = true;
            showScreen('traffic', openRequest);
            renderInspector();
            refreshRequestSignalProfile();
            requestAnimationFrame(() => document.querySelector('#inspector-tab-signals').focus({preventScroll: true}));
          });
          context.append(openRequest);
          content.push(context);
        }
        content.push(textElement(
          'p', 'signal-interpretation',
          'This records access to a fingerprint-relevant browser surface. It does not prove that a value was transmitted or identify a particular fingerprinting vendor.'
        ));
        elements.signalDetail.replaceChildren(...content);
      }

      function signalTabKey(event) {
        const id = event.protocol_version >= 3 ? integerText(event, 'tab_id') : '0';
        return id === '0' ? 'unattributed' : id;
      }

      function renderFingerprintTabScopes(allEvents) {
        const focusedTabId = elements.signalTabScopes.contains(document.activeElement)
          ? document.activeElement.dataset.signalTabId : null;
        const counts = new Map();
        allEvents.forEach(event => {
          const id = signalTabKey(event);
          counts.set(id, (counts.get(id) ?? 0) + 1);
        });
        if (state.signalTabId !== 'all' && !counts.has(state.signalTabId)) {
          state.signalTabId = 'all';
        }
        const ids = [...counts.keys()].sort((left, right) =>
          left === 'unattributed' ? 1 : right === 'unattributed' ? -1 : Number(left) - Number(right));
        const requestTabLabels = new Map(requestTabGroups().map((group, index) => [group.id, `Tab ${index + 1}`]));
        const scopes = [['all', 'All tabs', allEvents.length], ...ids.map(id =>
          [id, id === 'unattributed' ? 'Unattributed' : requestTabLabels.get(id) ?? `Tab ${id}`, counts.get(id)])];
        const buttons = scopes.map(([id, label, count]) => {
          const button = document.createElement('button');
          button.type = 'button';
          button.className = 'signal-tab-scope';
          button.dataset.signalTabId = id;
          button.setAttribute('role', 'tab');
          button.setAttribute('aria-selected', String(state.signalTabId === id));
          button.tabIndex = state.signalTabId === id ? 0 : -1;
          button.append(textElement('strong', '', label), textElement('span', '', count));
          button.title = id === 'all' ? 'Show every captured browser tab'
            : id === 'unattributed' ? 'Events without a browser tab identifier'
              : `Browser tab ID ${id}`;
          button.addEventListener('click', () => {
            state.signalSelectedKeysByTab.set(state.signalTabId, state.selectedSignalEventKey);
            state.signalTabId = id;
            state.selectedSignalEventKey = state.signalSelectedKeysByTab.get(id) ?? null;
            renderFingerprintActivity();
            elements.signalTabScopes.querySelector('[aria-selected="true"]')?.focus({preventScroll: true});
          });
          button.addEventListener('keydown', event => {
            if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            const tabs = [...elements.signalTabScopes.querySelectorAll('.signal-tab-scope')];
            const current = tabs.indexOf(button);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
              : (current + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
            tabs[next].click();
          });
          return button;
        });
        elements.signalTabScopes.replaceChildren(...buttons);
        if (focusedTabId) {
          const restored = buttons.find(button => button.dataset.signalTabId === focusedTabId) ??
            buttons.find(button => button.dataset.signalTabId === state.signalTabId);
          restored?.focus({preventScroll: true});
        }
      }

      function renderLiveBrowserTabCount() { elements.signalLiveTabs.textContent = 'Captured tabs'; elements.signalLiveTabs.dataset.live = 'false'; elements.signalLiveTabs.title = 'Tab identifiers come from retained native evidence, not a live browser inventory.'; }

      const fingerprintTabEvents = events => state.signalTabId === 'all' ? events
        : events.filter(event => signalTabKey(event) === state.signalTabId);

      // The records of one tab in the chosen category, newest first. The list shows the first of them.
      function fingerprintCategoryEvents(signalEvents) {
        return signalEvents.filter(event => state.signalCategoryFilter === 'all' || event.category === state.signalCategoryFilter)
          .sort((left, right) => {
            const delta = integerValue(right, 'monotonic_time_ns') - integerValue(left, 'monotonic_time_ns');
            if (delta !== 0n) return delta < 0n ? -1 : 1;
            const sequenceDelta = integerValue(right, 'sequence_number') - integerValue(left, 'sequence_number');
            return sequenceDelta < 0n ? -1 : sequenceDelta > 0n ? 1 : 0;
          });
      }

      // Whether the list holds this exact record. A link to any other record
      // must not come here: the list would select its newest one instead.
      function fingerprintLists(key) {
        return fingerprintCategoryEvents(fingerprintTabEvents(fingerprintEventsFromEvents(state.events)))
          .slice(0, signalEventDisplayLimit).some(event => signalEventKey(event) === key);
      }

      function renderFingerprintActivity() {
        const allSignalEvents = fingerprintEventsFromEvents(state.events);
        renderFingerprintTabScopes(allSignalEvents);
        renderLiveBrowserTabCount();
        const signalEvents = fingerprintTabEvents(allSignalEvents);
        const familyCounts = new Map();
        signalEvents.forEach(event => familyCounts.set(event.category, (familyCounts.get(event.category) ?? 0) + 1));
        const visibleEvents = fingerprintCategoryEvents(signalEvents);
        const orderedEvents = visibleEvents.slice(0, signalEventDisplayLimit);
        if (!orderedEvents.some(event => signalEventKey(event) === state.selectedSignalEventKey)) {
          state.selectedSignalEventKey = orderedEvents[0] ? signalEventKey(orderedEvents[0]) : null;
        }
        state.signalSelectedKeysByTab.set(state.signalTabId, state.selectedSignalEventKey);

        const newCount = orderedEvents.filter(event => state.signalNewKeys.has(signalEventKey(event))).length;
        elements.signalFeedStatus.textContent = newCount > 0
          ? `${newCount} new ${newCount === 1 ? 'operation' : 'operations'} at the top`
          : 'Newest first · all caught up';
        elements.signalFeedStatus.dataset.new = String(newCount > 0);
        elements.signalLatest.disabled = orderedEvents.length === 0;
        elements.signalLayout.dataset.detailOpen = String(state.signalDetailOpen);
        elements.signalDetailToggle.setAttribute('aria-expanded', String(state.signalDetailOpen));
        elements.signalDetailToggle.textContent = state.signalDetailOpen ? 'Hide details' : 'Details';
        elements.signalDetailToggle.disabled = orderedEvents.length === 0;
        elements.signalStopCapture.disabled = Boolean(state.captureAction) || !state.captureControlsAvailable ||
          state.captureStopped || state.broker !== 'connected' || state.sessionMode !== 'live';
        elements.signalClearEvents.disabled = Boolean(state.captureAction) || !state.captureControlsAvailable ||
          (state.broker === 'connected' && !state.captureStopped) || state.events.length === 0;

        elements.signalFamilyCount.textContent = String(familyCounts.size);
        elements.signalEventCount.textContent = String(signalEvents.length);
        elements.signalActivityCount.textContent = String(signalEvents.length);
        elements.signalLinkedCount.textContent = state.signalProfile
          ? String(state.signalProfile.signals.length)
          : state.signalProfileStatus === 'loading' ? '…' : '0';
        elements.signalCoverage.textContent = `${signalCoverageLabel()} coverage`;
        const displayLimited = visibleEvents.length > signalEventDisplayLimit;
        elements.signalVisibleCount.textContent = displayLimited
          ? `${orderedEvents.length} of ${visibleEvents.length} shown` : `${orderedEvents.length} shown`;
        // A failed poll leaves the last reported capture state unknown, so it
        // outranks Probes stopped. A broker that is merely offline (as after
        // Stop) still answers, and its stopped state stays visible.
        const failed = state.eventFailureKind !== null;
        const offline = state.broker === 'unavailable' || failed;
        const retainedLabel = signalEvents.length ? 'Evidence retained' : 'Disconnected';
        elements.signalSessionBadge.textContent = failed ? retainedLabel
          : state.sessionEnded ? 'Session ended'
          : state.captureStopped ? 'Probes stopped'
          : offline ? retainedLabel
          : state.sessionMode === 'demo' ? 'Demo evidence'
            : state.sessionMode === 'live' ? 'Live native capture' : 'No capture';
        elements.signalSessionBadge.dataset.kind = failed ? 'offline' : state.sessionEnded ? 'idle'
          : state.captureStopped ? 'stopped' : offline ? 'offline' : state.sessionMode;

        elements.signalViewTabs.forEach(button => {
          const selected = button.dataset.signalView === state.signalView;
          button.setAttribute('aria-selected', String(selected));
          button.tabIndex = selected ? 0 : -1;
        });
        elements.signalPanels.forEach(panel => {
          panel.hidden = panel.id !== `signal-panel-${state.signalView}`;
        });

        const gapCount = shownSequenceGaps();
        const reportedDrops = shownQueueDrops();
        const signalLimits = namedGapsIn(shownNamedGaps(), fingerprintSignalCategories);
        if (state.captureAction) {
          setSignalNotice('loading', state.captureAction === 'stop'
            ? 'Stopping native probes…' : 'Clearing this session’s events…');
        } else if (state.eventFailureKind === 'malformed') {
          setSignalNotice('error', signalEvents.length
            ? 'The broker returned malformed event data. The last understandable fingerprint evidence remains visible.'
            : 'The broker returned malformed event data. No fingerprint evidence is available.');
        } else if (failed) {
          const reason = state.connection === 'unresponsive' ? 'The broker did not answer within 10 seconds' : 'The broker is disconnected';
          setSignalNotice('disconnected', signalEvents.length
            ? `${reason}. The last understandable fingerprint evidence remains visible.`
            : `${reason} and no fingerprint evidence is available.`);
        } else if (state.captureActionError) {
          setSignalNotice('error', state.captureActionError);
        } else if (state.captureStopped) {
          setSignalNotice('stopped', signalEvents.length
            ? 'Native probes are stopped. Current-session evidence is retained until you clear it.'
            : 'Native probes are stopped. No fingerprint events remain in this session.');
        } else if (offline) {
          setSignalNotice('disconnected', signalEvents.length
            ? 'The broker is disconnected. The last understandable fingerprint evidence remains visible.'
            : 'The broker is disconnected and no fingerprint evidence is available.');
        } else if (state.signalProfileStatus === 'error') {
          setSignalNotice('error', `${state.signalProfileError || 'The selected request profile is unavailable.'} Raw fingerprint events remain visible.`);
        } else if (signalEvents.length === 0) {
          setSignalNotice('empty', state.sessionMode === 'demo'
            ? 'Deterministic fingerprint evidence is not available in this build.'
            : 'No fingerprint-relevant browser activity has been captured yet.');
        } else if (state.eventsLimited || state.eventCountScope === 'bounded_tail' || displayLimited || gapCount > 0n || reportedDrops > 0n || signalLimits.length) {
          setSignalNotice('partial', fingerprintCoverageNotice(
            state.eventsLimited, displayLimited, signalEventDisplayLimit, gapCount, reportedDrops, eventCountScopeLabel(), signalLimits
          ));
        } else if (state.sessionMode === 'demo') {
          setSignalNotice('demo', 'Demo mode: both Canvas images are reconstructed locally from the visible calls. They are not native-captured pixels.');
        } else if (state.sessionMode === 'idle') {
          setSignalNotice('idle', 'Showing stored native fingerprint evidence. No capture session is running.');
        } else {
          setSignalNotice('live', 'Native fingerprint surface activity is streaming from the local browser capture.');
        }

        elements.signalFilters.forEach(button => {
          const category = button.dataset.signalFilter;
          const count = category === 'all' ? signalEvents.length : familyCounts.get(category) ?? 0;
          const label = category === 'all' ? 'All' : fingerprintSignalLabels.get(category) ?? category;
          button.textContent = `${label} ${count}`;
          button.dataset.empty = String(count === 0);
          button.setAttribute('aria-pressed', String(category === state.signalCategoryFilter));
          button.setAttribute('aria-label', `${label}, ${count} ${count === 1 ? 'event' : 'events'}`);
        });

        renderFingerprintRendering(signalEvents);
        renderSignalRequestProfile();

        if (orderedEvents.length === 0) {
          elements.signalRows.replaceChildren(emptyListboxOption(
            'signal-empty', signalEvents.length
              ? 'No captured operations match this tab or surface filter.'
              : 'Capture a page that reads Canvas, WebGL, Web Audio, device, layout, WebGPU, Permissions, Storage, WebRTC, or runtime APIs.'
          ));
          renderFingerprintDetail(null);
          return;
        }

        const firstTime = signalEvents.reduce((minimum, event) => {
          const timestamp = integerValue(event, 'monotonic_time_ns');
          return minimum === null || timestamp < minimum ? timestamp : minimum;
        }, null);
        const priorScrollTop = elements.signalRows.scrollTop;
        const anchor = priorScrollTop > 8
          ? [...elements.signalRows.querySelectorAll('.signal-event-row')]
              .find(row => row.offsetTop + row.offsetHeight > priorScrollTop) : null;
        const anchorKey = anchor?.dataset.signalEventKey;
        const anchorOffset = anchor ? anchor.offsetTop - priorScrollTop : 0;
        const rows = orderedEvents.map(event => {
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'signal-event-row';
          row.dataset.category = event.category;
          row.dataset.signalEventKey = signalEventKey(event);
          row.dataset.new = String(state.signalNewKeys.has(row.dataset.signalEventKey));
          row.setAttribute('role', 'option');
          row.setAttribute('aria-selected', String(row.dataset.signalEventKey === state.selectedSignalEventKey));
          const primary = document.createElement('span');
          primary.className = 'signal-event-primary';
          primary.append(
            textElement('span', 'signal-category-badge', fingerprintSignalLabels.get(event.category) ?? event.category),
            textElement('span', 'signal-event-operation', decodePayload(event) || signalTypeLabel(event.type)),
            signalEventTime(event)
          );
          if (row.dataset.new === 'true') primary.append(textElement('span', 'signal-new-badge', 'New'));
          const meta = document.createElement('span');
          meta.className = 'signal-event-meta';
          meta.append(textElement('span', '', `${signalTypeLabel(event.type)} · ${signalTabKey(event) === 'unattributed' ? 'unattributed' : `tab ${signalTabKey(event)}`} · frame ${integerText(event, 'frame_id')} · event ${integerText(event, 'sequence_number')}`));
          const profileFamily = matchingSignalProfileFamily(event);
          if (profileFamily) {
            meta.append(textElement(
              'span', `signal-profile-relation${profileFamily.confidence === 'correlated' ? ' correlated' : ''}`,
              `${profileFamily.confidence === 'observed' ? 'Observed' : 'Correlated'} to selected request`
            ));
          }
          row.append(primary, meta);
          row.addEventListener('click', () => {
            state.selectedSignalEventKey = row.dataset.signalEventKey;
            state.signalDetailOpen = true;
            renderFingerprintActivity();
          });
          return row;
        });
        elements.signalRows.replaceChildren(...rows);
        if (anchorKey) {
          const restored = rows.find(row => row.dataset.signalEventKey === anchorKey);
          if (restored) elements.signalRows.scrollTop = restored.offsetTop - anchorOffset;
        }
        renderFingerprintDetail(orderedEvents.find(event => signalEventKey(event) === state.selectedSignalEventKey) ?? null);
      }
