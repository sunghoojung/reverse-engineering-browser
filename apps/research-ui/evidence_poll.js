// The evidence poll: the session time origin, refresh() and the reads that
// follow a valid poll, the connection state, and the stored-evidence window's
// standalone preview. Declarations only: loading it uses nothing that app.js or
// a later script defines.

      // Evidence times are relative to the store's first record, which the
      // session summary reads over the whole store (first_time_ns). Until it
      // answers, the earliest record read stands in. A cleared or replaced
      // store starts again; a failed read is retried after 30 seconds.
      let timeOriginRead = null;
      function noteEvidenceTimeOrigin(networkEvents) {
        const chips = globalThis.RebEvidenceChips;
        if (!chips) return;
        const records = [...state.events, ...(Array.isArray(networkEvents) ? networkEvents : [])];
        const end = /^[0-9]{1,20}$/.test(state.eventStoreEnd ?? '') ? BigInt(state.eventStoreEnd) : null;
        const key = `${state.sessionMode}:${records[0]?.session_id ?? ''}`;
        const replaced = !timeOriginRead || timeOriginRead.key !== key || (end !== null && timeOriginRead.end !== null && end < timeOriginRead.end);
        if (replaced) {
          timeOriginRead = {key, end, at: 0, pending: false, done: false};
          if (chips.timeOrigin()) { chips.setTimeOrigin(null); timeOriginChanged(); }
        }
        timeOriginRead.end = end;
        if (!records.length) return;
        let earliest = null;
        for (const event of records) {
          const time = event?.monotonic_time_ns;
          if (typeof time !== 'string' || !/^[0-9]{1,20}$/.test(time)) continue;
          const value = BigInt(time);
          if (earliest === null || value < earliest) earliest = value;
        }
        const origin = chips.timeOrigin();
        if (earliest !== null && origin?.basis !== 'store' && (!origin || earliest < origin.ns)) {
          chips.setTimeOrigin(earliest, 'records');
          if (origin) timeOriginChanged();
        }
        const read = timeOriginRead;
        if (read.done || read.pending || Date.now() - read.at < 30000 || typeof fetch !== 'function') return;
        read.pending = true;
        read.at = Date.now();
        fetch('/api/session/summary', {cache: 'no-store', signal: AbortSignal.timeout(30000)})
          .then(response => response.ok ? response.json() : null)
          .then(summary => {
            const first = summary?.events?.first_time_ns;
            if (timeOriginRead !== read || typeof first !== 'string' || !/^[0-9]{1,20}$/.test(first)) return;
            read.done = true;
            const before = chips.timeOrigin();
            if (before?.basis === 'store' && before.ns === BigInt(first)) return;
            chips.setTimeOrigin(first, 'store');
            timeOriginChanged();
          })
          .catch(() => {})
          .finally(() => { read.pending = false; });
      }

      // The status bar shows the completeness of a live-mode session that has
      // ended: one opened for review, or one whose capture stopped for good.
      function endedSessionShown() {
        return state.sessionMode === 'live' && state.sessionEnded;
      }

      // An ended session's completeness verdict, for the status bar's chip. An
      // ended session no longer changes, so it is read once when the review
      // shows and read again only after a failed read, 30 seconds later, or
      // while the backend says its event index has not caught up with the store
      // (the cause `index_behind`): that answer is not a verdict, so the chip keeps
      // saying it is checking and the read is made again after 2 seconds, until
      // the cause is gone. A session that is not ended forgets it, so the next
      // one is read afresh.
      function noteSessionCompleteness() {
        const read = state.completeness;
        if (!endedSessionShown()) {
          if (read.status !== 'idle' || read.pending) state.completeness = {status: 'idle', answer: null, reason: '', at: 0, pending: false, waitUntil: 0};
          return;
        }
        if (read.pending || read.status === 'ready' || typeof fetch !== 'function') return;
        if (read.status === 'failed' && Date.now() - read.at < 30000) return;
        if (read.waitUntil && Date.now() < read.waitUntil) return;
        read.pending = true;
        read.at = Date.now();
        if (read.status === 'idle') read.status = 'loading';
        fetch('/api/session/completeness', {cache: 'no-store', signal: AbortSignal.timeout(30000)})
          .then(response => response.ok ? response.json() : Promise.reject(new Error(`the backend answered ${response.status}`)))
          .then(answer => {
            // A read that was left behind writes into its own record, which no one shows.
            if (!isCompletenessAnswer(answer)) throw new Error('the answer was not a completeness record');
            if (answer.causes.some(cause => cause.code === 'index_behind')) {
              // Not a verdict yet: the backend reports only that its index is behind. Keep
              // checking, and read again shortly, until the answer is about the whole store.
              if (state.completeness !== read) return;
              read.status = 'loading';
              read.reason = '';
              read.waitUntil = Date.now() + 2000;
              setTimeout(() => { if (state.completeness === read) renderStatusCompleteness(); }, 2100);
              return;
            }
            read.answer = answer;
            read.status = 'ready';
            read.reason = '';
            read.waitUntil = 0;
          })
          .catch(error => {
            if (state.completeness !== read) return;
            read.status = 'failed';
            read.reason = error?.name === 'TimeoutError' ? 'it did not answer within 30 seconds' : String(error?.message ?? 'it was unreachable');
            setTimeout(() => { if (state.completeness === read) renderStatusCompleteness(); }, 30500);
          })
          .finally(() => {
            if (state.completeness !== read) return;
            read.pending = false;
            renderStatusCompleteness();
          });
      }

      // Redraws the views that show evidence times after the origin moved.
      function timeOriginChanged() {
        renderedVmFindings = null;
        renderVmLab();
        evidenceWorkspace.refreshTimes?.();
        if (!document.querySelector('#screen-signals').hidden) renderFingerprintActivity();
        if (!document.querySelector('#screen-backtrace').hidden) renderBacktrace();
      }

      // The event poll alone decides the connection state, and it is bounded:
      // a backend that does not answer within 10 seconds is shown as not
      // responding (renderNetworkNotice names the same limit). The reads that
      // follow a poll run afterwards, outside its guard.
      async function refresh() {
        if (state.refreshing) return;
        state.refreshing = true;
        // A capture action that starts or ends while this poll is in flight
        // makes its answer stale: it can describe evidence from before a stop
        // or a clear. Such a poll changes nothing and is read again.
        const captureGeneration = state.captureActionGeneration;
        const stale = () => Boolean(state.captureAction) || captureGeneration !== state.captureActionGeneration;
        const deadline = AbortSignal.timeout(10000);
        let next = null;
        try {
          const headers = state.eventEtag ? { 'If-None-Match': state.eventEtag } : {};
          const response = await fetch('/api/events?limit=5000', { cache: 'no-store', headers, signal: deadline });
          if (stale()) { next = 'repeat'; return; }
          // A failed poll drops the entity tag, so 304 always follows a valid answer.
          if (response.status === 304) {
            state.trafficIndex?.retry();
            next = 'unchanged';
            return;
          }
          if (!response.ok) throw new Error(`Broker returned ${response.status}`);
          const rawBody = await response.text();
          if (stale()) { next = 'repeat'; return; }
          let body;
          try { body = JSON.parse(rawBody); } catch { throw new TypeError('Malformed broker response'); }
          if (!isBrokerResponse(body)) throw new TypeError('Malformed broker response');
          state.eventPollAnswered = true;
          state.eventEtag = response.headers.get('ETag');
          const brokerConnected = body.broker_connected !== false;
          state.captureStopped = body.capture_stopped === true;
          state.sessionEnded = body.session_ended === true;
          state.captureControlsAvailable = body.capture_controls_available === true;
          const nextSessionMode = ['demo', 'idle'].includes(body.capture_mode)
            ? body.capture_mode : 'live';
          // Rows read for another kind of session are not this session's.
          if (nextSessionMode !== state.sessionMode) { state.trafficLoaded.clear(); state.signalStore = null; }
          state.sessionMode = nextSessionMode;
          state.vmStealthSession = body.stealth_session === true ||
            body.native_stealth === true || body.quiet_mode === true;
          state.canvasRenderCaptures = body.canvas_render_captures ?? [];
          state.events = body.events;
          const currentSignalKeys = new Set(fingerprintEventsFromEvents(state.events).map(signalEventKey));
          if (state.signalKnownKeys !== null) {
            currentSignalKeys.forEach(key => {
              if (!state.signalKnownKeys.has(key)) state.signalNewKeys.add(key);
            });
          }
          state.signalKnownKeys = currentSignalKeys;
          for (const key of state.signalNewKeys) {
            if (!currentSignalKeys.has(key)) state.signalNewKeys.delete(key);
          }
          acceptEventWindow(body);
          noteEvidenceTimeOrigin(body.network_events);
          const vmModel = vmFindingsFromEvents(state.events);
          state.eventVmFindings = vmModel.findings;
          state.vmFindings = vmVisibleFindings(state);
          state.malformedVmFindings = vmModel.malformedCount;
          const eventOrigin = state.sessionMode === 'demo' ? 'demo' : 'live';
          state.nativeRequests = requestsFromEvents(body.network_events ?? state.events, eventOrigin);
          globalThis.RebRequestTabs?.attachRequestTabs(state.nativeRequests, body.network_events ?? state.events);
          state.captureExclusions = globalThis.RebNetworkScope?.captureExclusionTotals(body.network_events ?? state.events) ?? null;
          // Header blocks and cookie lists not retained or joined, and requests without final headers.
          state.headerCoverage = typeof trafficHeaderCoverage === 'function' ? trafficHeaderCoverage(state.nativeRequests) : null;
          rebuildTrafficRequests();
          state.trafficIndex?.invalidate();
          let selectedRequest = state.requests.find(request => request.id === state.selectedRequestId);
          if (!selectedRequest && state.selectedRequestId !== null) resetRequestSelection();
          updateSelectionSummary(selectedRequest);
          setEventConnection(brokerConnected ? 'connected' : 'broker-offline');
          state.lastUpdatedLabel = brokerConnected
            ? state.sessionMode === 'live'
              ? `updated ${new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })}`
              : state.sessionMode === 'demo' ? 'deterministic developer evidence loaded' : 'start a live capture'
            : (state.events.length > 0 ? 'last valid evidence retained' : 'no live evidence');
          renderShellStatus();
          renderNetworkNotice();
          renderRequests();
          renderInspector();
          renderEvidence();
          if (!document.querySelector('#screen-signals').hidden) renderFingerprintActivity();
          next = 'changed';
        } catch (error) {
          if (stale()) { next = 'repeat'; return; }
          state.eventEtag = null;
          const malformed = error instanceof TypeError && error.message === 'Malformed broker response';
          setEventConnection(malformed ? 'malformed' : deadline.aborted ? 'unresponsive' : 'unreachable');
          const retainedEvidence = state.events.length > 0;
          state.lastUpdatedLabel = retainedEvidence ? 'last valid evidence retained' : 'no live evidence';
          renderShellStatus();
          renderNetworkNotice();
          renderRequests();
          renderInspector();
          renderEvidence();
          if (!document.querySelector('#screen-signals').hidden) renderFingerprintActivity();
          renderVmLab();
        } finally {
          state.refreshing = false;
          // An action that is still running reads again when it ends.
          if (next === 'repeat') { if (!state.captureAction) await refresh(); }
          else if (next) await refreshPollDependents(next === 'changed');
        }
      }

      // Signal profile and artifact reads follow a valid poll as one chain. A
      // later poll neither waits for a slow chain nor restarts it, so the poll
      // keeps the connection state current meanwhile. The VM analysis is read
      // beside it, and only while something shows it.
      async function refreshPollDependents(eventsChanged) {
        if (eventsChanged) state.evidenceRevision += 1;
        retryTrafficUnreadSelection();
        followVmAnalysis();
        // Guarded for the checks that run this section alone.
        if (typeof refreshSessionWasmSampling === 'function') refreshSessionWasmSampling();
        if (state.refreshingDependents) {
          if (eventsChanged) renderVmLab();
          return;
        }
        state.refreshingDependents = true;
        try {
          await refreshRequestSignalProfile();
          await refreshArtifacts();
          refreshSelectedRequestBody();
          if (eventsChanged) renderVmLab();
        } finally {
          state.refreshingDependents = false;
        }
      }

      // A row whose records could not be read is read again after each valid
      // poll, one read at a time, until it opens or another row is selected.
      function retryTrafficUnreadSelection() {
        const failed = state.trafficUnreadSelection;
        if (!failed || state.trafficLoadingId !== null) return;
        loadTrafficRequest(state.trafficIndex?.row(failed.id) ?? failed.indexed, true);
      }

      // The single transition for the event connection. 'connected' and
      // 'broker-offline' are valid answers (the second has no live broker,
      // for example after Stop). 'unreachable', 'unresponsive' (no answer in
      // time) and 'malformed' are failed polls: the backend's capture state is
      // unknown, so Stop and Clear stay disabled until a valid answer.
      function setEventConnection(connection) {
        state.connection = connection;
        state.broker = connection === 'connecting' || connection === 'connected' || connection === 'preview'
          ? connection : 'unavailable';
        state.eventFailureKind = connection === 'malformed' ? 'malformed'
          : connection === 'unreachable' || connection === 'unresponsive' ? 'disconnected' : null;
        if (state.eventFailureKind) state.captureControlsAvailable = false;
      }

      function useStandalonePreview() {
        state.trafficRenderedView = null;
        setEventConnection('preview');
        state.sessionMode = 'preview';
        state.events = [];
        state.canvasRenderCaptures = [];
        state.eventsLimited = false;
        state.eventNextBefore = null;
        state.eventStoreEnd = null;
        state.sequenceGaps = 0n;
        state.queueDrops = 0n;
        state.namedGaps = [];
        state.brokerRefusals = [];
        state.eventCountScope = 'rendered_window';
        state.networkEventsAvailable = false;
        state.networkEventsLimited = false;
        state.sequenceGapsSaturated = false;
        state.queueDropsSaturated = false;
        state.requests = [];
        state.artifacts = [];
        state.openArtifactIds = [];
        state.selectedArtifactId = null;
        state.artifactReceiverConfigured = false;
        state.artifactReceiverConnected = false;
        state.artifactReceiverError = null;
        state.sourceNotice = null;
        if (state.selectedRequestId !== null) state.requestRevision += 1;
        state.selectedRequestId = null;
        state.selectedField = null;
        state.lastUpdatedLabel = 'start a live capture';
        renderShellStatus();
        setNetworkNotice('empty', 'No evidence is bundled. Start a live capture to populate the workspace.');
        renderRequests();
        renderEvidence();

        renderSources();
        renderVmLab();
        state.apiCollectionStatus = 'empty';
        state.apiCollectionLoaded = true;
        state.apiCollectionMessage = 'Standalone preview. Open the local app to save an API Collection.';
        renderApiCollection();
        state.localAnalystStatus = 'empty';
        state.localAnalystLoaded = true;
        state.localAnalystMessage = 'Standalone preview. Open the local app to save and run analyst scripts.';
        state.localAnalystRunner = {protocol_version: 1, available: false, active_run_id: null,
          limits: emptyLocalAnalystWorkspace().limits};
        renderLocalAnalyst();
        state.decoderEngine = emptyDecoderEngine();
        state.decoderEngineStatus = 'unavailable';
        setToolsNotice('error', 'Standalone preview. Open the local app to run native decoder and JWT tools.');
        renderTools();
      }
