// The request inspector: the selected row's request and response content, read
// whole with progress and Cancel, the inspector tabs, the Initiator frame
// opener and the Evidence pane. Declarations only: loading it uses nothing that
// app.js or a later script defines.

      // Retained request content (protocol/native-network-v2.md) loads only for the
      // selected request, whole, in one read of any size with its progress and
      // Cancel and no deadline (trafficReadArtifact). The backend checks the
      // catalog's size and SHA-256, and this view rechecks the digest. Text is
      // only ever assigned to textContent.
      // Loaded bytes kept for recently selected requests, never the session's
      // content; the newest stays whatever its size.
      const REQUEST_CONTENT_CACHE_BYTES = 32 * 1024 * 1024;
      // A transient read failure (HTTP status, transport) stays shown and is
      // retried by the next refresh or selection at least this long after it,
      // so a failing backend sees one read per poll, not a loop. A size or
      // SHA-256 mismatch stays cached with its reason.
      const REQUEST_BODY_RETRY_MS = 2000;
      const requestBodyViews = new Map();
      function requestContentArtifact(record, kind) {
        const matches = (state.artifacts ?? []).filter(artifact => artifact.artifact_id === record.artifactId &&
          artifact.kind === kind && artifact.session_id === record.sessionId &&
          artifact.creator_event_id === record.sequenceNumber);
        return matches.length === 1 ? matches[0] : null;
      }
      const trafficArtifacts = createTrafficArtifactLookup({valid: isArtifactResponse, refusalText: decodePayload,
        onChange: () => {
          const selected = state.requests.find(request => request.id === state.selectedRequestId);
          if (['response', 'preview'].includes(state.inspectorTab)) renderInspector();
          else if (selected && requestContentViewKey(selected) !== state.requestBodyViewKey) renderInspector();
        }});
      // The index knows where a request's records start; a refusal is read forward from there.
      function trafficStoreOffset(request) {
        return state.trafficIndex?.row?.(request?.id)?.indexRow?.first_offset ?? '0';
      }
      function requestContentView(record, kind, after = '0') {
        if (location.protocol === 'file:') return {status: 'unavailable'};
        // The receiver's refusal joins the creator record exactly, as its parent.
        const refusal = state.events.find(event => event.type === 'artifact_capture_failed' &&
          event.artifact_id === record.artifactId && event.parent_event_id === record.sequenceNumber &&
          event.session_id === record.sessionId && event.process_id === record.processId);
        if (refusal) return {status: 'refused', reason: decodePayload(refusal)};
        let artifact = requestContentArtifact(record, kind);
        if (!artifact) {
          // Past the catalog's cap, or not in it yet: read it by ID.
          const found = trafficArtifacts.lookup(record, after);
          if (found.status === 'refused') return {status: 'refused', reason: found.reason};
          if (found.status === 'loading') return {status: 'loading'};
          const named = found.status === 'found' && found.artifact.artifact_id === record.artifactId && found.artifact.kind === kind &&
            found.artifact.session_id === record.sessionId && found.artifact.creator_event_id === record.sequenceNumber;
          if (!named) return {status: 'missing', unknown: found.status === 'unknown'};
          artifact = found.artifact;
        }
        const key = `${artifact.session_id}:${artifact.artifact_id}:${artifact.sha256}`;
        // A body kept whole is the bytes its record digested. A cut body's record digests more than was kept.
        if (record.state === 'captured' && record.sha256 && record.sha256 !== artifact.sha256) {
          return {status: 'error', error: "the request record's SHA-256 does not match the retained artifact", retryable: false, url: artifact.url, key};
        }
        const view = requestBodyViews.get(key);
        // A body cut at the capture limit may end inside a character.
        const cut = record.state === 'captured_truncated';
        if (view?.retryable && Date.now() - view.failedAt >= REQUEST_BODY_RETRY_MS) {
          // The failed view stays visible until the retry settles.
          startRequestContent(artifact, key, cut, view);
          return {...view, url: artifact.url, key};
        }
        if (view) return {...(view.status === 'loading' && view.previous ? view.previous : view), url: artifact.url, key};
        return {...startRequestContent(artifact, key, cut), url: artifact.url, key};
      }
      function requestBodyView(request) {
        const body = request?.body;
        if (!body || body.malformed || !['captured', 'captured_truncated'].includes(body.state)) return null;
        return requestContentView(body, 'request_body', trafficStoreOffset(request));
      }
      function requestTargetView(request) {
        const target = request?.fullTarget;
        return target?.retention === 'retained' ? requestContentView(target, 'request_target', trafficStoreOffset(request)) : null;
      }
      // The composed URL once its retained full target is loaded.
      function requestFullUrl(request) {
        const view = requestTargetView(request);
        return view?.status === 'ready' && view.complete ? `${view.url}${view.text}` : null;
      }
      function startRequestContent(artifact, key, cut, previous = null) {
        const entry = {status: 'loading', artifact, cut, received: 0, total: artifact.byte_size, verifying: false,
          controller: new AbortController(), previous};
        requestBodyViews.set(key, entry);
        void loadRequestContent(entry, key);
        return entry;
      }
      function refreshRequestContent() {
        const selected = state.requests.find(request => request.id === state.selectedRequestId);
        if (selected && requestContentViewKey(selected) !== state.requestBodyViewKey) renderInspector();
      }
      async function loadRequestContent(entry, key) {
        const {artifact, controller, cut} = entry;
        let painted = 0;
        const repaint = () => {if (requestBodyViews.get(key) === entry) refreshRequestContent();};
        let view;
        try {
          const {bytes, verified} = await trafficReadArtifact(artifact, {signal: controller.signal,
            onBytes: received => {
              entry.received = received;
              if (Date.now() - painted < 100) return;
              painted = Date.now();
              repaint();
            },
            onVerify: () => {entry.verifying = true; repaint();}});
          // A cut body may end inside a character; streaming leaves that tail out instead of failing it.
          const open = {stream: cut};
          let lossy = false;
          try {new TextDecoder('utf-8', {fatal: true}).decode(bytes, open);} catch {lossy = true;}
          view = {status: 'ready', artifact, bytes, text: new TextDecoder('utf-8', {fatal: false, ignoreBOM: true}).decode(bytes, open),
            lossy, verified, complete: true, cut, loaded: bytes.length, total: artifact.byte_size};
        } catch (error) {
          // Bytes that fail integrity are not shown, and that failure is not retried.
          view = controller.signal.aborted ? {status: 'cancelled', artifact, cut}
            : {status: 'error', error: String(error?.message ?? error).replace(/\.$/, ''), retryable: error?.integrity !== true, failedAt: Date.now()};
        }
        // A cancelled or evicted read has been replaced already.
        if (requestBodyViews.get(key) !== entry) return;
        // Bounded: a few recently selected requests, never the session's content.
        requestBodyViews.delete(key);
        requestBodyViews.set(key, view);
        let retained = [...requestBodyViews.values()].reduce((sum, item) => sum + (item.bytes?.length ?? 0), 0);
        for (const [oldest, item] of requestBodyViews) {
          if (requestBodyViews.size <= 8 && retained <= REQUEST_CONTENT_CACHE_BYTES) break;
          if (oldest === key) continue;
          retained -= item.bytes?.length ?? 0;
          item.controller?.abort();
          requestBodyViews.delete(oldest);
        }
        refreshRequestContent();
      }
      function cancelRequestContent(key) {
        const entry = requestBodyViews.get(key);
        if (entry?.status !== 'loading') return;
        entry.controller.abort();
        requestBodyViews.set(key, {status: 'cancelled', artifact: entry.artifact, cut: entry.cut});
        renderInspector();
      }
      function readRequestContent(key) {
        const entry = requestBodyViews.get(key);
        if (entry?.status !== 'cancelled') return;
        startRequestContent(entry.artifact, key, entry.cut);
        renderInspector();
      }
      function requestBodyViewKey(view) {
        return view ? `${view.status}|${view.unknown ?? ''}|${view.reason ?? view.error ?? ''}|${view.url ?? ''}|${view.received ?? ''}|${view.verifying ?? ''}` : '';
      }
      // General and Headers read the full target; Payload reads the body and its query from the full target.
      function requestContentViewKey(request) {
        return state.inspectorTab === 'payload' ? `${requestBodyViewKey(requestBodyView(request))}#${requestBodyViewKey(requestTargetView(request))}`
          : requestBodyViewKey(requestTargetView(request));
      }
      // Content whose acknowledgment arrives after selection becomes readable on
      // the next catalog refresh without reselecting the request. Unchanged
      // views do not re-render the inspector on every poll.
      function refreshSelectedRequestBody() {
        const selected = state.requests.find(request => request.id === state.selectedRequestId);
        if (selected && ['messages', 'general'].includes(state.inspectorTab)) trafficMessages.refresh(selected);
        if (selected && ['response', 'preview'].includes(state.inspectorTab)) {
          trafficResponse.render(document.querySelector('#response-inspector'), selected, state.inspectorTab);
          return;
        }
        const target = selected?.fullTarget?.retention === 'retained';
        if (!selected || (state.inspectorTab === 'payload' ? !target && !['captured', 'captured_truncated'].includes(selected.body?.state)
          : !['general', 'headers'].includes(state.inspectorTab) || !target)) return;
        if (requestContentViewKey(selected) !== state.requestBodyViewKey) renderInspector();
      }

      function renderInspectorMessage(message) {
        const empty = document.createElement('div');
        empty.className = 'field-empty';
        empty.textContent = message;
        elements.fieldTree.replaceChildren(empty);
      }

      function renderInspectorDetails(rows) {
        elements.fieldTree.replaceChildren(...inspectorDetailRows(rows));
      }

      function inspectorDetailRows(rows) {
        return rows.map(detail => {
          const row = document.createElement('div');
          row.className = 'field-row'; row.dataset.type = detail.type;
          const key = document.createElement('span'); key.className = 'field-key'; key.textContent = detail.key;
          const value = document.createElement('span'); value.className = 'field-value'; value.textContent = String(detail.value);
          if (detail.title) value.title = detail.title;
          const type = document.createElement('span'); type.className = 'field-type'; type.textContent = detail.type;
          row.append(key, value, type);
          return row;
        });
      }
      // The lifecycle records of a request, in words.
      const REQUEST_STEP_NAMES = Object.freeze({request_initiated: 'Requested', memory_cache_reuse: 'Reused from the memory cache',
        request_started: 'Request started', request_redirected: 'Redirected', response_started: 'Response started',
        response_completed: 'Completed', request_completed: 'Completed', request_failed: 'Failed'});
      // Each recorded step and when it came after the first one, in ms. The
      // tooltip keeps the record's own name and its time on the capture clock.
      function requestTimingDetails(request) {
        const at = (time, name, type, label = REQUEST_STEP_NAMES[name] ?? name) => ({key: label, value: formatMilliseconds(time - first),
          type, title: `${name} · ${time} ns on the capture clock`});
        const first = request.firstTimestamp, timed = typeof first === 'bigint', ended = request.time !== 'pending';
        const events = (timed ? request.events ?? [] : []).map((event, index) => ({event, index, time: integerValue(event, 'monotonic_time_ns')}))
          .sort((left, right) => left.time < right.time ? -1 : left.time > right.time ? 1 : left.index - right.index);
        // A row known only from the request index has no records here, but their times.
        const steps = events.length ? events.map(({event, time}) => at(time, event.type, browserContextToken(event) ? 'browser' : 'renderer',
          event.type === 'request_failed' && request.interrupted && !request.failed ? 'Observation ended' : undefined))
          : !timed ? [] : [at(first, 'request_started', 'time'),
            ...(typeof request.responseTimestamp === 'bigint' ? [at(request.responseTimestamp, 'response_started', 'time')] : []),
            ...(ended ? [at(request.lastTimestamp, request.operation, 'time')] : [])];
        return [...steps,
          {key: 'Duration', value: ended ? request.time : 'Not known: no end was recorded', type: ended ? 'total' : 'unavailable',
            title: ended && timed ? `${request.lastTimestamp - first} ns` : undefined},
          {key: 'Phases', value: 'DNS, connection, TLS, waiting and download times were not captured.', type: 'unavailable'}];
      }
      // get_request_stack positions are one-based; Sources reveals zero-based ones.
      function openResolvedFrame(resolution) {
        const line = Number.isSafeInteger(resolution.artifact_line) && resolution.artifact_line > 0 ? resolution.artifact_line - 1 : null;
        const column = Number.isSafeInteger(resolution.artifact_column) && resolution.artifact_column > 0 ? resolution.artifact_column - 1 : 0;
        if (selectArtifact(resolution.artifact_id, line, {column}) !== false) showScreen('sources');
      }

      // A WebSocket has messages in place of a body and a response. The tab a
      // reader left for them comes back with the next request that has it.
      function followInspectorTabs(request) {
        const socket = request?.type === 'socket', bodies = ['payload', 'preview', 'response'];
        if (request && socket && bodies.includes(state.inspectorTab)) {
          state.inspectorBodyTab = state.inspectorTab;
          state.inspectorTab = 'messages';
        } else if (request && !socket && state.inspectorTab === 'messages') {
          state.inspectorTab = state.inspectorBodyTab ?? 'general';
        }
        document.querySelectorAll('.inspector-tab').forEach(tab => {
          tab.hidden = tab.dataset.inspectorTab === 'messages' ? !socket : socket && bodies.includes(tab.dataset.inspectorTab);
        });
      }

      function renderInspector() {
        evidencePackagePanel.sync();
        const request = state.requests.find(candidate => candidate.id === state.selectedRequestId);
        // History and notebook entries can name inspector tabs that no longer exist.
        if (![...document.querySelectorAll('.inspector-tab')].some(tab => tab.dataset.inspectorTab === state.inspectorTab)) state.inspectorTab = 'general';
        followInspectorTabs(request);
        document.querySelector('#request-package-entry').hidden = state.inspectorTab !== 'evidence';
        document.querySelectorAll('.inspector-tab').forEach(tab => {
          const selected = tab.dataset.inspectorTab === state.inspectorTab;
          tab.setAttribute('aria-selected', String(selected));
          tab.tabIndex = selected ? 0 : -1;
        });
        const exchangeInspector = document.querySelector('#exchange-inspector');
        const showingGeneral = state.inspectorTab === 'general' || state.selectedRequestId === null;
        updateSelectionSummary(request);

        const trafficGrid = document.querySelector('.traffic-grid');
        // The stacked footer's budget sentence never outlives the request it
        // was opened beside, so a request opened later starts with it closed.
        if (trafficGrid.dataset.detailOpen !== String(state.trafficDetailOpen) && typeof toggleTrafficNotKept === 'function') {
          toggleTrafficNotKept(false);
        }
        trafficGrid.dataset.detailOpen = String(state.trafficDetailOpen);
        document.querySelector('.detail-pane').hidden = !state.trafficDetailOpen;
        exchangeInspector.hidden = !showingGeneral;
        exchangeInspector.setAttribute('aria-labelledby', `inspector-tab-${state.inspectorTab}`);
        const evidenceToggle = document.querySelector('#request-evidence-toggle');
        evidenceToggle.setAttribute('aria-pressed', String(state.inspectorTab === 'evidence'));
        evidenceToggle.disabled = !request;
        elements.requestCollectionPivot.disabled = !request;
        elements.requestInspector.hidden = showingGeneral;
        document.querySelector('.detail-pane').classList.toggle('showing-exchange', showingGeneral);
        const responseInspector = document.querySelector('#response-inspector');
        responseInspector.hidden = showingGeneral || !['response', 'preview'].includes(state.inspectorTab);
        const headersInspector = document.querySelector('#headers-inspector');
        headersInspector.hidden = showingGeneral || state.inspectorTab !== 'headers';
        const cookiesInspector = document.querySelector('#cookies-inspector');
        cookiesInspector.hidden = showingGeneral || state.inspectorTab !== 'cookies';
        const payloadInspector = document.querySelector('#payload-inspector');
        payloadInspector.hidden = showingGeneral || state.inspectorTab !== 'payload';
        const messagesInspector = document.querySelector('#messages-inspector');
        messagesInspector.hidden = showingGeneral || state.inspectorTab !== 'messages';
        if (!messagesInspector.hidden) {
          elements.requestInspector.hidden = true;
          document.querySelector('.detail-pane').classList.add('showing-exchange');
          trafficMessages.render(messagesInspector, request);
          return;
        }
        if (!responseInspector.hidden) {
          responseInspector.setAttribute('aria-labelledby', `inspector-tab-${state.inspectorTab}`);
          elements.requestInspector.hidden = true;
          document.querySelector('.detail-pane').classList.add('showing-exchange');
          trafficResponse.render(responseInspector, request, state.inspectorTab);
          return;
        }
        if (!headersInspector.hidden || !cookiesInspector.hidden) {
          elements.requestInspector.hidden = true;
          document.querySelector('.detail-pane').classList.add('showing-exchange');
          if (!headersInspector.hidden) {
            state.requestBodyViewKey = requestContentViewKey(request);
            renderTrafficHeaders(headersInspector, request, renderInspector, requestTargetView(request));
          }
          else renderTrafficCookies(cookiesInspector, request, renderInspector, {requests: state.requests, events: state.events, openRequest: openTrafficRow,
            openFrame: openResolvedFrame, storeRevision: state.eventEtag});
          return;
        }
        if (!payloadInspector.hidden) {
          elements.requestInspector.hidden = true;
          document.querySelector('.detail-pane').classList.add('showing-exchange');
          state.requestBodyViewKey = requestContentViewKey(request);
          renderTrafficPayload(payloadInspector, request, requestBodyView(request), requestTargetView(request));
          return;
        }
        if (showingGeneral) {
          state.requestBodyViewKey = requestContentViewKey(request);
          renderTrafficDetails(exchangeInspector, request, state.trafficSelectionNotice, requestTargetView(request),
            typeof trafficIndexUnchecked === 'function' && trafficIndexUnchecked(request));
          trafficMessages.renderFacts(exchangeInspector, request);
          return;
        }
        elements.requestInspector.setAttribute('aria-labelledby', `inspector-tab-${state.inspectorTab}`);
        if (state.inspectorTab !== 'evidence') {
          elements.fieldTree.removeAttribute('role');
          elements.fieldTree.removeAttribute('aria-labelledby');
          elements.fieldTree.tabIndex = -1;
        }
        if (state.inspectorTab === 'evidence') {
          const traceable = Boolean(request?.traceable);
          const requestTraceable = Boolean(requestTraceRoot(request));
          elements.prompt.textContent = traceable
            ? 'Choose a request value and trace where it came from'
            : requestTraceable
              ? 'Trace this request backward through observed event relationships'
              : 'No structured request payload was captured';
          elements.fieldTabs.hidden = !traceable;
          elements.traceDock.hidden = !traceable && !requestTraceable;
          renderFields();
          return;
        }
        if (state.inspectorTab === 'signals') {
          elements.prompt.textContent = 'Fingerprint activity before this request';
          elements.fieldTabs.hidden = true;
          elements.traceDock.hidden = !requestTraceRoot(request);
          renderFields(); // Keep the shared dock's target and actions true for this request.
          if (state.signalProfileStatus === 'loading') {
            renderInspectorMessage('Building a bounded profile from retained browser-signal evidence.');
            return;
          }
          if (state.signalProfileStatus === 'error') {
            renderInspectorMessage(state.signalProfileError || 'The signal profile is unavailable.');
            return;
          }
          if (!state.signalProfile) {
            renderInspectorMessage('No request signal profile was retained for this request.');
            return;
          }
          if (state.signalProfile.signals.length === 0) {
            renderInspectorMessage('No fingerprint-relevant browser signals were retained for this request.');
            return;
          }
          const details = state.signalProfile.signals.map(signal => ({
            key: fingerprintSignalLabels.get(signal.category) ?? signal.category,
            value: `${signal.event_count} event${signal.event_count === '1' ? '' : 's'} · process ${signal.last_event.process_id} · event ${signal.last_event.sequence_number}`,
            type: signal.confidence === 'observed' ? 'Observed' : 'Correlated'
          }));
          const coverage = state.signalProfile.coverage;
          details.push({
            key: 'Coverage',
            value: `${coverage.parent_depth}/${coverage.parent_depth_limit} parent steps${coverage.copied_from_initiator ? ' · renderer initiator bridged' : ''}`,
            type: coverage.retention_truncated || coverage.parent_depth_limited || coverage.count_saturated ? 'Partial' : 'Bounded'
          });
          renderInspectorDetails(details);
          return;
        }
        if (state.inspectorTab === 'initiator') {
          elements.prompt.textContent = 'Initiator';
          elements.fieldTabs.hidden = true;
          elements.traceDock.hidden = true;
          const lifecycleEvents = request?.events ?? [];
          // A memory-cache reuse's initiator fields name the request whose
          // response Blink reused, never an initiator (protocol/native-network-v3.md).
          const correlated = lifecycleEvents.find(event => event.protocol_version >= 2 && event.initiator_process_id > 0 &&
            event.type !== 'memory_cache_reuse');
          const reuse = lifecycleEvents.find(event => event.type === 'memory_cache_reuse');
          const initiated = lifecycleEvents.find(event => event.type === 'request_initiated') ?? reuse;
          const contextEvent = lifecycleEvents.find(event => browserContextToken(event));
          if (correlated || initiated || contextEvent) {
            const source = correlated ?? initiated ?? contextEvent;
            const details = [{ key: 'Correlation', value: request.id, type: 'id' }];
            if (contextEvent) {
              details.push({ key: 'Browser context', value: browserContextToken(contextEvent), type: 'token' });
            }
            if (correlated || initiated) {
              details.push(
                { key: 'Renderer process', value: correlated?.initiator_process_id ?? initiated.process_id, type: 'pid' },
                { key: 'Renderer request', value: correlated?.initiator_request_id ?? integerText(initiated, 'request_id'), type: 'id' }
              );
            } else {
              details.push(
                { key: 'Browser process', value: contextEvent.process_id, type: 'pid' },
                { key: 'Browser request', value: integerText(contextEvent, 'request_id'), type: 'id' }
              );
            }
            details.push({ key: 'Frame', value: integerText(source, 'frame_id'), type: 'id' });
            if (reuse && !correlated) {
              details.push({ key: 'Reused response of', value: request.memoryCacheSource
                ? `${request.memoryCacheSource}: Blink reused this request's response; it did not start this load`
                : 'No request named: no request was made', type: request.memoryCacheSource ? 'id' : 'unavailable' });
            }
            requestStackPanel.render(elements.fieldTree, request, inspectorDetailRows(details));
          } else {
            const empty = document.createElement('div');
            empty.className = 'field-empty';
            empty.textContent = request?.origin === 'sample'
              ? 'Sample initiator evidence is available in the request field backtrace.'
              : request?.origin === 'demo'
                ? 'Demo initiator evidence is available in the retained event payload.'
                : 'No renderer initiator was captured for this browser request.';
            requestStackPanel.render(elements.fieldTree, request, [empty]);
          }
          return;
        }
        if (state.inspectorTab === 'timing') {
          elements.prompt.textContent = 'Timing';
          elements.fieldTabs.hidden = true;
          elements.traceDock.hidden = true;
          if (request?.origin === 'live') {
            renderInspectorDetails(requestTimingDetails(request));
          } else if (request) {
            renderInspectorDetails([
              { key: 'Duration', value: trafficTimeLabel(request.time), type: 'time' },
              { key: 'Source', value: request.origin === 'demo' ? 'demo evidence' : 'sample workspace data', type: 'source' }
            ]);
          } else {
            renderInspectorMessage('No request timing is available.');
          }
          return;
        }

      }

      function renderEvidence() {
        evidencePackagePanel.sync();
        evidenceWorkspace.sync();
        const currentTrace = state.originTraceKey === originTraceSelection()?.key ? state.originTrace : null;
        elements.evidenceLinkCount.textContent = String(currentTrace?.steps?.length ?? 0);
        if (!document.querySelector('#screen-backtrace').hidden) renderBacktrace();
      }
