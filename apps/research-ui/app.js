// Browser instrumentation is native-only. This viewer never attaches a debugger.
// The application's shared helpers, then startup. This is the one application
// script that runs anything while it loads, so startup runs in one script and
// no other task can run in the middle of it. The feature scripts index.html
// loads before it only declare functions, constants, state and the startup
// steps of screen_controls.js and app_start.js, which startup here runs once
// each, in order. Here are notices, small DOM and text helpers, resetting the
// request selection and its count, the shell status and status bar, screen
// routing and tab keyboard navigation.

      function setNetworkNotice(kind, message) {
        const notice = elements.networkNotice;
        if (notice.dataset.kind !== kind) notice.dataset.kind = kind;
        if (notice.firstElementChild || notice.textContent !== message) notice.textContent = message;
        notice.hidden = false;
      }

      // A capture notice the researcher dismissed stays hidden for this
      // session until a class of gap it did not hold appears; the status
      // bar's gap chip keeps every count meanwhile.
      const dismissedCaptureNotices = new Map();
      const captureNoticeSession = () => `${state.sessionMode}:${state.events[0]?.session_id ?? ''}`;
      function captureNoticeDismissed(id, keys) {
        const dismissed = dismissedCaptureNotices.get(id);
        if (!dismissed) return false;
        if (dismissed.session !== captureNoticeSession() || !keys.length || keys.some(key => !dismissed.keys.has(key))) {
          dismissedCaptureNotices.delete(id);
          return false;
        }
        return true;
      }
      function dismissCaptureNotice(id, keys, element, focusTarget) {
        dismissedCaptureNotices.set(id, {session: captureNoticeSession(), keys: new Set(keys)});
        const focused = element.contains(document.activeElement);
        element.hidden = true;
        if (focused) focusTarget?.focus({preventScroll: true});
      }

      // One chip per gap class, each opening its scope, meaning and reasons.
      // A gap line's dot and wash take the tone of its worst class, as the status bar's gap chip does.
      function captureNoticeTone(classes) {
        return classes.some(gapClass => gapClass.tone === 'loss') ? 'loss' : 'limit';
      }

      function captureNoticeSpec(classes, limits = [], extra = []) {
        const loss = classes.some(gapClass => gapClass.tone === 'loss');
        return {lead: loss ? 'Incomplete capture' : classes.length || limits.length ? 'Capture limits' : '',
          chips: [...classes.map(gapClass => captureGapClassChip(gapClass)), ...limits, ...extra],
          actions: classes.length ? [{key: 'evidence', label: 'Show in Evidence', run: showCaptureGapsInEvidence}] : []};
      }

      // Both refresh paths project the same status so neither can erase the other's gaps.
      // Summaries describe the scanned store/tail, independently of either rendered window.
      // A healthy capture leaves this line hidden. Loading, disconnected and
      // malformed states keep a sentence of their own kind; gaps, limits and
      // failed requests are one line of chips.
      function renderNetworkNotice() {
        const notice = elements.networkNotice;
        if (state.eventFailureKind === 'malformed') return setNetworkNotice('malformed', 'The broker returned malformed event data.');
        if (state.broker === 'unavailable') {
          return setNetworkNotice('disconnected', state.connection === 'unresponsive'
            ? 'The local evidence broker did not answer within 10 seconds.' : 'The local evidence broker is disconnected.');
        }
        const chips = globalThis.RebEvidenceChips;
        if (!chips) { notice.hidden = true; return; }
        const classes = captureGapClasses({sequenceGaps: shownSequenceGaps(), queueDrops: shownQueueDrops(),
          malformedLines: state.eventMalformedLines ?? 0, namedGaps: namedGapsIn(shownNamedGaps(), networkGapCategories),
          brokerRefusals: namedGapsIn(shownBrokerRefusals(), networkGapCategories)});
        // The request index lists the whole session, so window caps do not limit Traffic rows.
        const indexed = state.trafficIndex?.answer?.() ?? null;
        const scope = eventCountScopeTitle();
        const limits = [];
        if ((state.eventsLimited || state.networkEventsLimited) && !indexed) {
          const window = chips.formatCount(5000);
          limits.push({key: 'window', tone: 'limit', text: `newest ${window} events`, name: `Rows come from the newest ${window} events`,
            breakdown: {title: 'Event window', scope, detail: `Until the request index answers, rows come from the newest ${window} evidence events${state.networkEventsLimited ? ', so older lifecycle records can be missing' : ''}. Evidence reads older ones with Earlier and Oldest.`}});
        }
        if (state.eventCountScope === 'bounded_tail') {
          // The event index counts the whole store once it catches up (scope store).
          limits.push({key: 'scan', tone: 'limit', text: 'newest 64 MiB', name: 'Counts cover the newest 64 MiB of stored evidence',
            breakdown: {title: 'Scanned evidence', scope, detail: indexed
              ? 'Until the event index catches up, gap and drop counts cover only the newest 64 MiB; the request list covers the whole session.'
              : 'Until the event index catches up, only the newest 64 MiB is scanned; counts and both windows leave out the older records.'}});
        }
        const failed = indexed ? indexed.document.failed : trafficFailedRequestCount(state.requests);
        const extra = failed > 0 ? [{key: 'failed', tone: 'neutral', count: failed, noun: ['failed', 'failed'],
          name: `${chips.formatCount(failed)} failed ${failed === 1 ? 'request' : 'requests'}: show only failed requests`,
          pressed: Boolean(state.trafficFlags?.failed), run: toggleFailedRequests}] : [];
        const keys = [...classes, ...limits].map(item => item.key);
        if ((!keys.length && !extra.length) || captureNoticeDismissed('traffic', keys)) {
          notice.hidden = true;
          if (notice.firstChild) notice.replaceChildren();
          return;
        }
        notice.dataset.kind = keys.length ? 'gap' : 'empty';
        notice.dataset.tone = captureNoticeTone(classes);
        chips.renderNotice(notice, {...captureNoticeSpec(classes, limits, extra),
          dismiss: keys.length ? {name: 'Dismiss this notice; the status bar keeps the gap count',
            run: () => dismissCaptureNotice('traffic', keys, notice, elements.requestFilter)} : null});
        notice.hidden = false;
      }

      // The failed chip is the Failed filter, pressed or not.
      function toggleFailedRequests() {
        document.querySelector('.request-flag[data-flag="failed"]')?.click();
        renderNetworkNotice();
      }

      function textElement(tag, className, value) {
        const element = document.createElement(tag);
        if (className) element.className = className;
        element.textContent = String(value);
        return element;
      }
      function counted(count, singular, plural = `${singular}s`) { return `${count} ${count === 1 ? singular : plural}`; }

      function emptyListboxOption(className, value) {
        const element = textElement('div', className, value);
        element.setAttribute('role', 'option');
        element.setAttribute('aria-disabled', 'true');
        element.setAttribute('aria-selected', 'false');
        return element;
      }

      function setVmNotice(kind, message) {
        elements.vmNotice.dataset.kind = kind;
        elements.vmNotice.textContent = message;
        elements.vmNotice.hidden = false;
      }

      // The VM notice's gap line: its sentence, if any, then one chip per class.
      function setVmChipNotice(kind, text, classes, dismissible = false) {
        const notice = elements.vmNotice;
        notice.dataset.kind = kind;
        notice.dataset.tone = captureNoticeTone(classes);
        const keys = classes.map(gapClass => gapClass.key);
        globalThis.RebEvidenceChips?.renderNotice(notice, {...captureNoticeSpec(classes), text,
          dismiss: dismissible && keys.length ? {name: 'Dismiss this notice; the status bar keeps the gap count',
            run: () => { dismissCaptureNotice('vm', keys, notice, elements.vmList); renderVmLab(); }} : null});
        notice.hidden = false;
      }

      function requestOriginLabel(origin) {
        return origin === 'live' ? 'Live' : origin === 'demo' ? 'Demo' : 'Sample';
      }

      function renderShellStatus() {
        const live = state.sessionMode === 'live';
        const preview = state.sessionMode === 'preview';
        const idle = state.sessionMode === 'idle';
        // A session opened from disk has evidence and no live capture.
        const stored = idle && state.events.length > 0;
        const brokerOffline = live && state.broker === 'unavailable';
        const artifactOffline = live && state.artifactReceiverConfigured &&
          (!state.artifactReceiverConnected || state.artifactReceiverError);
        const offline = brokerOffline;
        const connecting = live && state.broker === 'connecting';
        const ended = live && state.sessionEnded;
        const modeLabel = ended ? 'Ended session' : live ? (offline ? 'Live offline'
          : artifactOffline ? 'Live degraded' : 'Live session')
          : stored ? 'Stored session' : idle ? 'Ready' : preview ? 'Preview' : 'Demo evidence';
        const captureLabel = ended ? 'Ended' : connecting ? 'Connecting' : offline ? 'Offline' : artifactOffline ? 'Artifacts offline'
          : live && state.captureStopped ? 'Stopped' : live ? 'Capturing' : stored ? 'Stored' : idle ? 'No session' : preview ? 'Preview' : 'Demo';
        elements.sessionMode.textContent = modeLabel;
        elements.sessionMode.dataset.kind = ended ? 'ended' : state.sessionMode;
        elements.sessionMode.title = ended
          ? 'An ended live session opened for review. Its evidence stays in its session folder; it captures nothing more.'
          : live
            ? 'Only native broker evidence is shown; sample rows are hidden.'
            : stored
              ? 'A stored session opened for review. Nothing is being captured.'
              : idle || preview
                ? 'No evidence is bundled. Start a live capture to populate the workspace.'
                : 'Deterministic developer evidence is loaded.';
        // Sensitive capture is labeled for the whole session, not only in the
        // rows it fills, because the packaged app turns it on without a dialog.
        const retained = [state.requestContentCaptureEnabled && 'request paths, queries and bodies, every response body whole with media and fonts, request and response headers, cookies',
          state.canvasImageCaptureEnabled && 'Canvas images'].filter(Boolean);
        elements.sessionContent.hidden = !live || !retained.length;
        // The launch turned these on; a browser built before them ignores the
        // switch, so each row and body still says what was actually captured.
        elements.sessionContent.title = `Content capture is on for this session: ${retained.join(' and ')}, kept locally. Each Traffic row and body shows what was actually captured. A Metadata only session keeps request hosts and body digests instead.`;
        elements.sessionContent.setAttribute('aria-label', `Content capture: ${retained.join(' and ')}`);
        elements.capture.classList.toggle('offline', offline || artifactOffline);
        elements.capture.classList.toggle('demo', state.sessionMode === 'demo');
        elements.capture.classList.toggle('preview', preview);
        // No session and an ended one are neutral; the ok color belongs to a
        // live broker.
        elements.capture.classList.toggle('idle', (idle || ended) && !offline && !artifactOffline);
        elements.capture.querySelector('span:last-child').textContent = captureLabel;
        elements.capture.setAttribute('aria-label', `${modeLabel}: ${captureLabel}`);
        renderStatusBar({live, idle, preview, connecting, ended, brokerOffline, artifactOffline});
        document.title = live ? 'Origin Trace - Live Session'
          : idle ? 'Origin Trace' : preview ? 'Origin Trace - Preview' : 'Origin Trace - Demo Evidence';
      }

      // The status bar, left to right: the connection, the request count, one
      // gap chip (only when a count is not zero) and the local-only mark.
      // Each long form, such as "broker connected" or the update time, is in
      // the connection chip's panel rather than on the bar.
      function renderStatusBar({live, idle, preview, connecting, ended, brokerOffline, artifactOffline}) {
        const chips = globalThis.RebEvidenceChips;
        if (!chips) return;
        const failed = ['malformed', 'unresponsive', 'unreachable'].includes(state.connection);
        const [label, tone] = failed
          ? [state.connection === 'malformed' ? 'Malformed' : state.connection === 'unresponsive' ? 'Not responding' : 'Offline', 'loss']
          : connecting ? ['Connecting…', 'neutral']
            : ended ? ['Ended', 'neutral']
              : live ? brokerOffline ? ['Offline', 'loss'] : artifactOffline ? ['Degraded', 'limit']
                : state.captureStopped ? ['Stopped', 'neutral'] : ['Live', 'ok']
                : idle ? [state.events.length ? 'Stored' : 'Idle', 'neutral']
                  : [preview ? 'Preview' : 'Demo', 'neutral'];
        const backend = state.connection === 'malformed' ? 'returned malformed event data'
          : state.connection === 'unresponsive' ? 'did not answer within 10 seconds'
            : state.connection === 'unreachable' ? 'unreachable' : connecting ? 'connecting' : 'answering';
        const session = ended ? 'Ended live session, opened for review'
          : live ? state.captureStopped ? 'Live session, capture stopped' : 'Live session'
            : idle ? state.events.length ? 'Stored capture, no live session' : 'No session'
              : preview ? 'Standalone preview, no backend' : 'Deterministic developer evidence';
        const rows = [['Session', session], ['Backend', backend]];
        if (live && !failed && !connecting) rows.push(['Broker', brokerOffline ? state.connection === 'unresponsive' ? 'not responding' : 'unavailable' : 'connected']);
        if (live && state.artifactReceiverConfigured) rows.push(['Artifacts', artifactOffline ? 'receiver offline; new scripts and Wasm are not stored' : 'receiver connected']);
        if (failed || brokerOffline) rows.push(['Evidence', state.requests.length || state.events.length ? 'last valid evidence retained' : 'none read']);
        if (state.lastUpdatedLabel?.startsWith('updated ')) rows.push(['Updated', state.lastUpdatedLabel.slice('updated '.length)]);
        chips.renderChips(elements.broker, [{key: 'connection', text: label, tone, dot: true, variant: 'ghost', prefer: 'above',
          name: `Connection: ${label}`, facts: {title: 'Connection', rows}}]);
        elements.broker.dataset.state = tone;
        renderStatusGaps();
        renderStatusCompleteness();
      }

      // An ended session's completeness verdict beside the gap chip, in plain
      // words, with what is missing in its panel. A session still capturing
      // has no verdict to show yet, so the slot stays empty.
      function renderStatusCompleteness() {
        const chips = globalThis.RebEvidenceChips;
        if (!chips || !elements.completeness || typeof completenessStatusChip !== 'function' || typeof noteSessionCompleteness !== 'function' || typeof endedSessionShown !== 'function') return;
        noteSessionCompleteness();
        const show = endedSessionShown();
        chips.renderChips(elements.completeness, show ? [completenessStatusChip(state.completeness)] : []);
        elements.completeness.hidden = !show;
      }

      // The gap chip covers the summaries' scope (the whole stored capture
      // once the event index has caught up). Zero gaps draws nothing; any
      // non-zero count shows, and a saturated one reads ≥.
      function renderStatusGaps() {
        const chips = globalThis.RebEvidenceChips;
        if (!chips || typeof captureGapClasses !== 'function') return;
        const classes = state.sessionMode === 'preview' ? [] : captureGapClasses({sequenceGaps: shownSequenceGaps(), queueDrops: shownQueueDrops(),
          malformedLines: state.eventMalformedLines ?? 0, namedGaps: shownNamedGaps(), brokerRefusals: shownBrokerRefusals()});
        chips.renderChips(elements.gaps, [captureGapStatusChip(classes, [{key: 'evidence', label: 'Show in Evidence', run: showCaptureGapsInEvidence}])]);
        elements.gaps.hidden = classes.length === 0;
      }

      // Evidence's Coverage & gaps panel, over every record in view.
      function showCaptureGapsInEvidence() {
        showScreen('evidence');
        evidenceWorkspace.showCoverage?.();
      }

      function resetRequestSelection() {
        state.trafficRenderedView = null;
        state.originTraceController?.abort();
        state.trafficSelectionNotice = state.selectedRequestId === null ? '' : 'The selected request left the retained capture window. Choose another request.';
        if (state.selectedRequestId !== null) state.requestRevision += 1;
        state.selectedRequestId = null;
        state.selectedField = null;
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
        evidencePackagePanel.sync();
      }

      function renderRequestCount(visibleCount, loadedCount, scope = 'loaded') {
        if (visibleCount === null) {
          elements.requestCount.textContent = 'No';
          elements.requestCountLabel.textContent = 'requests read yet';
          return;
        }
        const count = value => globalThis.RebEvidenceChips?.formatCount(value) ?? String(value);
        elements.requestCount.textContent = count(visibleCount);
        if (scope === 'session') {
          elements.requestCountLabel.textContent = visibleCount === loadedCount ? loadedCount === 1 ? 'request' : 'requests'
            : `of ${count(loadedCount)} ${loadedCount === 1 ? 'request' : 'requests'}`;
          return;
        }
        const loadedLabel = loadedCount === 1 ? 'request loaded' : 'requests loaded';
        const suffix = state.eventsLimited ? ' · event window capped' : '';
        elements.requestCountLabel.textContent = visibleCount === loadedCount
          ? `${loadedLabel}${suffix}`
          : `of ${count(loadedCount)} ${loadedCount === 1 ? 'request' : 'requests'} loaded${suffix}`;
      }

      function showScreen(name, trigger = null) {
        if (typeof sourceGraphPanel !== 'undefined') sourceGraphPanel.setScreenVisible(name === 'sources');
        if (typeof sourceReadablePanel !== 'undefined' && sourceReadablePanel) sourceReadablePanel.setScreenVisible(name === 'sources');
        if (typeof wasmDiffPanel !== 'undefined' && wasmDiffPanel) wasmDiffPanel.setScreenVisible(name === 'sources');
        const screenName = name === 'backtraces' ? 'backtrace' : name;
        if (!document.getElementById(`screen-${screenName}`)) return;
        investigationBeforeScreen(screenName);
        if (screenName !== 'signals') retireCanvasPreviews();
        if (screenName !== 'backtrace' && state.originTraceStatus === 'loading') {
          state.originTraceController?.abort();
          state.originTraceGeneration += 1;
          state.originTraceStatus = state.originTrace ? 'ready' : 'idle';
        }

        evidenceWorkspace.setVisible(screenName === 'evidence');
        if (typeof backendMapPanel !== 'undefined' && backendMapPanel) backendMapPanel.setVisible(screenName === 'backend');
        if (screenName !== 'backtrace' && typeof flowWorkspace !== 'undefined') flowWorkspace.sync({visible: false});
        if (screenName !== 'sources') { sourceFactsPanel.cancel(); if (typeof closeQuickOpen === 'function') closeQuickOpen(); }
        if (typeof entropyMap !== 'undefined') entropyMap.setVisible(screenName === 'sources');
        if (screenName !== 'tools') float32Panel.cancel();

        document.querySelectorAll('.screen').forEach(screen => { screen.hidden = screen.id !== `screen-${screenName}`; });
        if (typeof vmExecutionWorkspace !== 'undefined') vmExecutionWorkspace?.setVisible(screenName === 'vm');
        document.querySelectorAll('.nav-button').forEach(button => {
          const active = button.dataset.screen === screenName || (button.dataset.screen === 'backtrace' && screenName === 'evidence') || (button.dataset.screen === 'traffic' && screenName === 'field-provenance');
          if (active) button.setAttribute('aria-current', 'page');
          else button.removeAttribute('aria-current');
        });
        if (screenName === 'signals') renderFingerprintActivity();
        if (screenName === 'traffic') {
          // Hidden evidence refreshes update the model without painting Traffic.
          // A quiet backend may return 304 indefinitely after we return here.
          renderRequests();
          updateSelectionSummary(state.requests.find(request => request.id === state.selectedRequestId) ?? null);
          renderInspector();

        }
        if (screenName === 'backtrace') renderBacktrace();

        if (screenName === 'api-collection') {
          renderApiCollection();
          refreshApiCollection();
        }
        if (screenName === 'analyst') {
          renderLocalAnalyst();
          refreshLocalAnalyst();
          followVmAnalysis(true);
        }
        if (screenName === 'tools') {
          renderTools();
          refreshDecoderEngine();
        }
        if (screenName === 'sources') {

          renderSources();
          const source = selectedSource();

          if (source?.source_type === 'artifact') loadArtifactContent(state.artifacts.find(candidate => candidate.artifact_id === source.artifact_id));
        }

        if (screenName === 'vm') {
          if (trigger === elements.requestVmCandidates && typeof vmExecutionWorkspace !== 'undefined') vmExecutionWorkspace?.showWorkspace('findings');
          if (trigger?.id === 'nav-vm-workspace' && state.vmAnalysisRequestId !== null) refreshVmAnalysis(null);
          else followVmAnalysis(true);
          renderVmLab();
        }
        if (!trigger?.classList.contains('nav-button')) focusScreen(screenName);
      }

      // Puts the keyboard in a screen that a link or a shortcut opened: on
      // Traffic's selected row or its filter, elsewhere on the way back. Sources
      // has no way back of its own: the code takes the keyboard there when the
      // control that had it went away with its screen.
      function focusScreen(screenName, otherwise = () => null) {
        const revision = investigationRevision;
        requestAnimationFrame(() => {
          if (revision !== investigationRevision || investigationScreen() !== screenName) return;
          if (screenName === 'traffic') {
            // A citation already put the keyboard on the list.
            if (elements.requestRows.contains(document.activeElement)) return;
            const id = state.selectedRequestId;
            if (id !== null && state.trafficRenderedView?.positionOf(id) !== null) holdRequestRowFocus(id);
            else elements.requestFilter.focus({ preventScroll: true, focusVisible: true });
            return;
          }
          const held = document.activeElement, code = () => screenName === 'sources' && (!held || held === document.body || held.closest('.screen[hidden]')) ? elements.sourceCodeWrap : null;
          (document.querySelector(`#screen-${screenName} .back-button`) ?? otherwise() ?? code())?.focus({ preventScroll: true, focusVisible: true });
        });
      }

      // A workspace chosen by its shortcut or in the command palette: what a
      // click on its sidebar entry does, with the keyboard in the screen. A
      // screen without a way back starts at its first control, and the screen
      // that is already open keeps the focus it has.
      function openWorkspaceByKeyboard(entry) {
        const name = entry.dataset.screen, screen = document.querySelector(`#screen-${name}`), before = document.activeElement;
        entry.click();
        if (screen.contains(before) && before === document.activeElement) return;
        focusScreen(name, () => [...screen.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex]')]
          .find(node => node.tabIndex >= 0 && !node.disabled && node.getClientRects().length));
      }

      function enableTabKeyboardNavigation(selector) {
        document.querySelectorAll(selector).forEach(tab => tab.addEventListener('keydown', event => {
          if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
          const tabs = [...tab.closest('[role="tablist"]').querySelectorAll(selector)];
          const current = tabs.indexOf(tab);
          if (current < 0) return;
          event.preventDefault();
          const next = event.key === 'Home'
            ? 0
            : event.key === 'End'
              ? tabs.length - 1
              : (current + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
          tabs[next].click();
          tabs[next].focus();
        }));
      }

// Startup: the Sources panels and their toolbar fitting, the source tree, the
// Evidence package panel and workspace with the page lifecycle handlers,
// Traffic's Response view and stack panel, the Float32 panel and the VM
// analysis toggle, the sidebar navigation, each screen's controls, the
// Console's Traffic handoff, the theme, the sidebar shell, the command palette,
// researcher names, the first render, the poll, investigation navigation, the
// notebook, pane layout and the VM menus.
// Graph and Readable open on the same function of a module.
const wasmFunctionChoice = createWasmFunctionChoice(source => sourceSelectedByte(source),
  line => elements.sourceCode.querySelector(`[data-local-line="${line}"]`)?.scrollIntoView({block: 'center'}));
const sourceGraphPanel = createSourceGraphPanel({
  choice: wasmFunctionChoice,
  host: document.querySelector('#source-graph-host'),
  editor: document.querySelector('#source-graph-host').closest('.sources-editor'),
  button: document.querySelector('#source-graph'),
  // Graph, Readable and Map are alternative views of one artifact; opening one closes the others.
  closeOn: [document.querySelector('#source-map'), document.querySelector('#source-readable')],
  revealOffset: offset => revealGraphByteOffset(offset),
  // Find carries into Graph, and a Find typed before a function is drawn runs once it is.
  findQuery: () => elements.sourceSearch.value,
  onFind: message => { if (elements.sourceSearch.value && message) elements.sourcePosition.textContent = message; },
  onClosed: () => applySourceSearch(false, 0, {reveal: false}),
  // The module's bytes may still be loading; Sources shows the function once it holds them.
  onOpened: (source, offset) => { state.sourceReveal = {identity: sourceIdentity(source), byte: offset, beside: true}; renderSources(); }
});
// Run offline (wasm_runner.js): one function, only on an explicit confirmed run.
const wasmRunDialog = typeof createWasmRunDialog === 'function'
  ? createWasmRunDialog({button: document.querySelector('#source-run-offline'), getSource: () => selectedSource()})
  : null;
const sourceReadablePanel = typeof createWasmReadablePanel === 'function' && document.querySelector('#source-readable-host')
  ? createWasmReadablePanel({
    host: document.querySelector('#source-readable-host'),
    editor: document.querySelector('#source-readable-host').closest('.sources-editor'),
    button: document.querySelector('#source-readable'),
    closeOn: [document.querySelector('#source-graph'), document.querySelector('#source-map')],
    revealOffset: offset => revealGraphByteOffset(offset), choice: wasmFunctionChoice
  })
  : null;
const sourceFactsPanel = createSourceFactsPanel({
  getSource: selectedSource, onNavigate: revealSourceFactRange, isOpen: source => state.openArtifactIds.includes(source?.artifact_id),
  openSidebar() { state.sourceSidebarOpen = true; renderSourceSidebar(); }
});
const capturedExportPanel = installCapturedExportDialog({
  getTrafficExport: id => trafficExportSnapshot(id),
  notice: message => investigationNotice(message)
});
const invocationSitesPanel = createInvocationSitesPanel({
  root: document.querySelector('#invocation-sites-panel'),
  chip: document.querySelector('#invocation-tracking'),
  trackButton: document.querySelector('#source-track-calls'),
  getSource: selectedSource, positionProblem: invocationSitePositionProblem, getPosition: invocationSitePosition,
  onReveal: candidate => revealOriginalLine(selectedSource(), candidate.line - 1, candidate.column - 1),
  onShow: showInvocationSites
});
invocationSitesPanel.refresh();
const sourceFormatClient = createSourceFormatClient({
  onChange: source => { if (state.sourceFormatted && sourceIdentity(selectedSource()) === sourceIdentity(source)) renderSources(); }
});
// Inspect reads a Wasm module's rows one page at a time and finds text in all
// of them on the backend (wasm_inspection.js). A Find waiting for its count or
// its page of matches resumes when they arrive.
const wasmInspection = createWasmInspectionClient({
  onChange: source => { if (state.sourceWasm && sourceIdentity(selectedSource()) === sourceIdentity(source)) renderSources(); },
  onSearch: (source, query) => {
    const pending = state.sourceWasmFind;
    if (!state.sourceWasm || pending?.query !== query || pending.identity !== sourceIdentity(source) || sourceIdentity(selectedSource()) !== pending.identity ||
        elements.sourceSearch.value !== query) return;
    applySourceSearch(false, 0, {reveal: pending.reveal});
  }
});
const entropyMap = createEntropyMap({
  button: document.querySelector('#source-map'), root: document.querySelector('#source-map-view'),
  codeWrap: elements.sourceCodeWrap, viewKind: elements.sourceViewKind,
  toolbar: document.querySelector('.source-editor-toolbar'),
  getSource: selectedSource, identityOf: sourceIdentity, reveal: revealSourceByteOffset,
  onToggle: () => { const source = selectedSource(); syncSourceDigest(source, state.sourceEditorView?.identity === sourceIdentity(source) ? state.sourceEditorView.view : null); }
});
// Library identification for the Wasm module open in Inspect
// (wasm_identification.js); its chips reveal evidence bytes as the map does.
const wasmIdentification = typeof createWasmIdentificationPanel === 'function' ? createWasmIdentificationPanel({
  root: document.querySelector('#wasm-identification'), getSource: selectedSource,
  inspecting: source => Boolean(state.sourceWasm && source.kind === 'wasm' && source.source_type === 'artifact'),
  reveal: (source, offset) => {
    const problem = revealSourceByteOffset(source, offset, () => { if (typeof entropyMap !== 'undefined') entropyMap.close(); });
    if (problem) elements.sourcePosition.textContent = problem;
  }
}) : null;
// Backend: the session's guessed backend (backend_map.js); its citations open Traffic rows.
const backendMapPanel = typeof createBackendMapPanel === 'function' ? createBackendMapPanel({
  root: document.querySelector('#screen-backend'),
  openRow: id => { if (typeof openTrafficRow === 'function') openTrafficRow(id); },
  openArtifact: id => {
    showScreen('sources');
    if (typeof selectArtifact === 'function' && selectArtifact(id) === false) {
      state.sourceNoticeKind = 'warning';
      state.sourceNotice = `Script artifact ${id} is not in the retained catalog, so it was not opened.`;
      if (typeof renderSourceHealth === 'function') renderSourceHealth();
    }
  }
}) : null;
// Compare with: the function match table between two captured Wasm modules.
const wasmDiffPanel = typeof createWasmDiffPanel === 'function' && document.querySelector('#source-diff-view') ? createWasmDiffPanel({
  button: document.querySelector('#source-wasm-diff'), root: document.querySelector('#source-diff-view'),
  split: document.querySelector('#source-view-split'),
  exclusive: [document.querySelector('#source-graph'), document.querySelector('#source-readable'), document.querySelector('#source-map')],
  closeOn: [document.querySelector('#source-graph'), document.querySelector('#source-readable'), document.querySelector('#source-map'), document.querySelector('#source-wasm')],
  getSource: selectedSource, nameOf: sourceDisplayName,
  researcherOf: module => globalThis.RebEvidenceNames?.controller?.()?.nameFor('artifact', module) ?? null,
  listModules: () => state.artifacts.filter(artifact => artifact.kind === 'wasm' && isSourceArtifact(artifact))
    .map(artifact => ({...artifact, name: sourceDisplayName(artifact)})),
  openFunction: (artifactId, functionIndex) => openWasmFunction(artifactId, functionIndex)
}) : null;
// The Flow workspace: Graph, CFG, Lineage and Timeline share one selection
// and trail. Its Graph pane draws every recorded stack of the session.
const flowWorkspace = createFlowWorkspace({
  root: document.querySelector('#screen-backtrace'),
  openFrame: node => {
    if (node.artifact_id) openResolvedFrame({artifact_id: node.artifact_id, artifact_line: node.artifact_line ?? null, artifact_column: node.artifact_column ?? 0});
  },
  // The stored-evidence window has no flow graph route.
  graphAvailable: () => location.protocol === 'http:' || location.protocol === 'https:',
  storage: (() => { try { return localStorage; } catch { return null; } })(),
  getRequest: () => flowWorkspaceRequest(),
  selectRequest: id => flowWorkspaceSelectRequest(id),
  findRendererRequest: (process, request) => flowWorkspaceRendererRequest(process, request),
  selectTraceRow,
  focusTraceRow: () => {
    const rows = [...elements.backtraceSteps.querySelectorAll('.trace-row')];
    const target = rows.find(row => row.dataset.traceKey === state.selectedTraceRow) ?? rows[0] ?? (elements.traceLoad.disabled ? null : elements.traceLoad);
    if (!target || !target.getClientRects?.().length) return false;
    target.focus({preventScroll: false, focusVisible: true}); return true;
  },
  openSource: target => flowWorkspaceOpenSource(target)
});
// The Sources status bar never cuts the cursor position, which has the full
// text as its tooltip. When the items do not fit, it drops in turn the hash,
// the pretty-print label (leaving "{ }"), the language, the size, a
// selection's raw offsets, the view kind, the selection length and a
// selection's raw range; each keeps its tooltip, and the position's tooltip
// keeps its dropped parts. Only a position wider than the whole bar is
// shortened. The observers refit after any text, visibility or width change.
const SOURCE_STATUS_DROPS = ['hash', 'pretty', 'language', 'size', 'offsets', 'kind', 'selection', 'raw', 'position'];
function fitSourceStatus() {
  const position = elements.sourcePosition, bar = position?.parentElement;
  if (!bar) return;
  if (position.title !== position.textContent) position.title = position.textContent;
  if (!bar.clientWidth) return;
  const fits = () => bar.scrollWidth <= bar.clientWidth + 1;
  const set = level => {
    const value = SOURCE_STATUS_DROPS.slice(0, level).join(' ');
    if ((bar.dataset.compact ?? '') !== value) bar.dataset.compact = value;
  };
  // From the current level: restore items while they fit, then drop until the rest fits.
  let level = bar.dataset.compact ? bar.dataset.compact.split(' ').length : 0;
  while (level > 0) {
    set(level - 1);
    if (!fits()) { set(level); break; }
    level -= 1;
  }
  while (!fits() && level < SOURCE_STATUS_DROPS.length) set(++level);
}
if (typeof MutationObserver === 'function' && elements.sourcePosition?.parentElement) {
  const bar = elements.sourcePosition.parentElement;
  new MutationObserver(fitSourceStatus).observe(bar, {subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['hidden']});
  if (typeof ResizeObserver === 'function') new ResizeObserver(fitSourceStatus).observe(bar);
}
// The Sources commands stay on one row at every width. The URL and then Find
// shrink (screen_polish.css); when the row still overflows, Debugger, then Map, then
// Graph, then Inspect move to the top of More, and return in reverse order
// once they fit.
// A wrapped second row is not an option: WebKit does not re-measure the
// toolbar's auto grid row when a width change alters its line count, so the
// code view would cover that row. The menu is left alone while it is open.
const SOURCE_TOOLBAR_OVERFLOW = ['source-wasm', 'source-graph', 'source-readable', 'source-map', 'source-debugger-toggle'];
let sourceToolbarObserver = null;
function fitSourceToolbar() {
  const row = document.querySelector('#source-editor-controls'), more = elements.sourceMore, first = elements.sourceGoto;
  if (!row || !more || !first || more.open || !row.clientWidth) return;
  const tools = SOURCE_TOOLBAR_OVERFLOW.map(id => document.getElementById(id));
  const fits = () => row.scrollWidth <= row.clientWidth + 1;
  // Level n keeps the first tools.length - n tools in the row, in their order.
  const set = level => tools.forEach((tool, index) => {
    const inRow = index < tools.length - level;
    if ((tool.parentElement === row) === inRow) return;
    const focused = tool === document.activeElement;
    if (inRow) more.before(tool);
    else (tools.slice(index + 1).find(next => next.parentElement !== row) ?? first).before(tool);
    if (focused) more.querySelector('summary').focus({preventScroll: true});
  });
  let level = tools.filter(tool => tool.parentElement !== row).length;
  while (level > 0) {
    set(level - 1);
    if (!fits()) { set(level); break; }
    level -= 1;
  }
  while (!fits() && level < tools.length) set(++level);
  // The trial moves above are this function's own; they must not call it again.
  sourceToolbarObserver?.takeRecords();
}
if (typeof MutationObserver === 'function' && document.querySelector('#source-editor-controls')) {
  const row = document.querySelector('#source-editor-controls');
  sourceToolbarObserver = new MutationObserver(fitSourceToolbar);
  sourceToolbarObserver.observe(row, {subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['hidden']});
  if (typeof ResizeObserver === 'function') new ResizeObserver(fitSourceToolbar).observe(row);
  elements.sourceMore?.addEventListener('toggle', fitSourceToolbar);
}
const sourceTreeView = createSourceTree({
  tree: elements.sourceTree, filter: document.querySelector('#source-tree-filter'),
  expand: document.querySelector('#source-tree-expand'), collapse: document.querySelector('#source-tree-collapse'),
  helpers: {isSource: isSourceArtifact, identity: sourceIdentity, reference: sourceReference, name: sourceDisplayName, isCurrent: sourceIsCurrent},
  catalog: () => state.artifacts, collection: () => state.sourceCollection, selectedId: () => state.selectedArtifactId,
  catalogLimit: () => state.artifactCatalogLimit, consoleDocuments: () => state.consoleDocuments, frameTabs: sourceFrameTabs,
  // An observed frame selected in the debugger sidebar's Threads (debugger_sidebar.js).
  scope: () => globalThis.RebDebuggerSidebar?.sourceScope() ?? null,
  hideInternal: () => state.hideBrowserInternal, internalToggle: internal => sourceInternalToggle(internal),
  kindLabel: source => sourceKindLabel(source.kind),
  researcherName(source) {
    const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
    return names?.has('captured-artifact') ? names.nameFor('artifact', source) : null;
  },
  open: artifactId => selectArtifact(artifactId),
  stale() {
    state.sourceNoticeKind = 'warning';
    state.sourceNotice = 'This exact source changed or is no longer available. Refresh the catalog before opening it.';
    renderSourceHealth();
  }
});
// The Console's document listing names frames and marks the top-level ones.
document.addEventListener('reb:console-documents', event => { state.consoleDocuments = event.detail; renderSourceTree(); });
      const evidencePackagePanel = createEvidencePackagePanel({getContext: () => ({
        requestId: evidenceRequestKey(state.requests.find(request => request.id === state.selectedRequestId)),
        requestEvents: state.requests.find(request => request.id === state.selectedRequestId)?.events ?? [],
        events: state.events, artifacts: state.artifacts, eventsLimited: state.eventsLimited
      })});

      const evidenceWorkspace = createEvidenceWorkspace({
        getContext: () => ({request: state.requests.find(request => request.id === state.selectedRequestId),
          events: state.events, artifacts: state.artifacts, eventsLimited: state.eventsLimited,
          nextBefore: state.eventNextBefore, storeEnd: state.eventStoreEnd,
          error: state.eventFailureKind, mode: state.sessionMode}),
        packagePanel: evidencePackagePanel,
        onTrace: () => typeof openInvestigation === 'function'
          ? openRequestLineage(state.requests.find(request => request.id === state.selectedRequestId))
          : showScreen('backtrace'),
        onRequest: () => typeof openInvestigation === 'function'
          ? openInvestigation({kind: 'request', identity: investigationRequestIdentity(state.requests.find(request => request.id === state.selectedRequestId))})
          : showScreen('traffic'),
        onSource: identity => typeof openInvestigation === 'function'
          ? openInvestigation({kind: 'artifact', identity, relation: 'Exact artifact referenced by the selected native record. Producer and value flow are not established.'})
          : false,
        canOpenSource: () => typeof openInvestigation === 'function'
      });

      // Ordinary refresh/navigation keeps file drafts in the owned component.
      // A departing document disposes it; BFCache suspension only retires work.
      window.addEventListener('pagehide', event => {
        evidenceWorkspace.setVisible(false);
        if (!event.persisted) evidenceWorkspace.disposeComparison();
      });
      window.addEventListener('pageshow', () => {
        evidenceWorkspace.setVisible(!document.querySelector('#screen-evidence').hidden);
      });

      // Response and Preview tabs, protocol/native-network-v3.md.
      const trafficResponse = createTrafficResponse({getArtifacts: () => state.artifacts, getEvents: () => state.events,
        contentSession: () => state.requestContentCaptureEnabled, readable: () => location.protocol !== 'file:',
        lookup: (record, request) => trafficArtifacts.lookup(record, trafficStoreOffset(request)), onChange: () => renderInspector(),
        getRequests: () => state.requests,
        // Rows open while the answered request was, of which the response view
        // keeps the service worker's own requests for the same URL.
        related: request => {
          if (!state.trafficIndex?.search || !request.host) return {status: 'ready', rows: []};
          return state.trafficIndex.search({from_ns: String(request.firstTimestamp ?? 0n), to_ns: String(request.lastTimestamp ?? 0n),
            sort: 'start', limit: '500'}, AbortSignal.timeout(10000));
        },
        open: async id => { await selectTrafficRow(id); revealTrafficRow(id); }});
      const requestStackPanel = createRequestStackPanel({
        refresh: () => { if (state.inspectorTab === 'initiator') renderInspector(); },
        open: frame => openResolvedFrame(frame.resolution)
      });

      const float32Panel = mountFloat32Inspector(document.querySelector('#tools-panel-float32'), {getArtifacts: () => state.artifacts});

      document.querySelector('#vm-analysis-toggle').addEventListener('click', event => {
        setVmAnalysisExpanded(event.currentTarget.getAttribute('aria-expanded') !== 'true');
      });
      document.querySelectorAll('[data-screen]').forEach(button => button.addEventListener('click', async () => {
        if (button.classList.contains('back-button') && investigationNavigation?.back()) return;
        showScreen(button.dataset.screen, button);
        if (button.dataset.screen === 'backtrace' && originTraceSelection()) await refreshOriginTrace();
        if (button.dataset.screen === 'signals') await refreshRequestSignalProfile();
      }));

      bindFingerprintingControls();
      bindWorkspaceShortcuts();
      bindTrafficControls();
      // The stacked layout's one-line not-kept button opens the whole sentence
      // over the ledger's rows. Escape closes it and keeps focus on the button;
      // focus leaving it or a press anywhere else closes it too, so it never
      // stays over rows that the researcher is reaching for.
      const trafficNotKept = document.querySelector('#request-not-kept');
      bindTrafficNotKept();
      bindRequestPivots();
      bindSourcesControls();
      const sourceSearchPanel = createSourceSearchPanel({
        input: document.querySelector('#source-search-all-input'), matchCase: document.querySelector('#source-search-all-case'),
        regex: document.querySelector('#source-search-all-regex'), status: document.querySelector('#source-search-all-status'),
        cancel: document.querySelector('#source-search-all-cancel'), notes: document.querySelector('#source-search-all-notes'),
        results: document.querySelector('#source-search-all-results'),
        kinds: sourceSearchKinds, binary: sourceSearchBinaryFiles, describe: sourceSearchDescribe, open: openSourceSearchMatch
      });
      bindSourcesSearchAndSidebar();

      bindApiCollectionControls();

      bindAnalystControls();
      bindToolsControls();
      bindConsoleTrafficHandoff();

      startTheme();

      // Sidebar mode. On wide windows the toggle (or Cmd/Ctrl+B) switches between
      // the full sidebar and the icon rail, and the choice is remembered. Narrow
      // windows always use the rail; there the toggle slides the full sidebar over
      // the evidence until a choice, Escape or an outside click closes it.
      const sidebarShell = (() => {
        const app = document.querySelector('.app');
        const sidebar = document.querySelector('#sidebar');
        const toggle = document.querySelector('#sidebar-toggle');
        const narrow = window.matchMedia('(max-width: 1099px)');
        let collapsed = false, peek = false;
        try { collapsed = localStorage.getItem('reb-sidebar') === 'collapsed'; } catch { /* Keep the full sidebar. */ }
        const sync = () => {
          if (!narrow.matches) peek = false;
          const mode = narrow.matches ? (peek ? 'peek' : 'rail') : collapsed ? 'rail' : 'expanded';
          app.dataset.sidebar = mode;
          const label = mode === 'rail' ? 'Expand sidebar' : 'Collapse sidebar';
          toggle.setAttribute('aria-expanded', String(mode !== 'rail'));
          toggle.setAttribute('aria-label', label);
          toggle.title = `${label} (⌘ / Ctrl + B)`;
        };
        const closePeek = (focusToggle = false) => {
          if (!peek) return;
          peek = false;
          sync();
          if (focusToggle) toggle.focus({ preventScroll: true });
        };
        const flip = () => {
          if (narrow.matches) peek = !peek;
          else {
            collapsed = !collapsed;
            try { localStorage.setItem('reb-sidebar', collapsed ? 'collapsed' : 'expanded'); } catch { /* Native private mode may not persist preferences. */ }
          }
          sync();
        };
        toggle.addEventListener('click', flip);
        document.addEventListener('keydown', event => {
          if (event.key === 'Escape' && peek) { event.preventDefault(); closePeek(true); return; }
          if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey || event.repeat || event.code !== 'KeyB') return;
          // Text fields keep the key: Ctrl+B moves the caret in macOS editors.
          if (event.target?.closest?.('input, textarea, select, [contenteditable="true"]') || document.querySelector('dialog:modal')) return;
          event.preventDefault();
          flip();
        });
        document.addEventListener('pointerdown', event => { if (peek && !sidebar.contains(event.target)) closePeek(); });
        sidebar.addEventListener('click', event => { if (peek && event.target?.closest?.('.nav-button, .sidebar-action, .sidebar-search')) closePeek(); });
        narrow.addEventListener('change', sync);
        sync();
        return { sync, flip };
      })();

      // Command palette (Cmd/Ctrl + K). Every result opens through the function
      // its workspace already uses: sidebar entries and actions click their own
      // controls, and evidence goes through the exact-identity link, so
      // Back/Forward, refusals and focus match any other link. Items keep only
      // identifiers, never captured payloads.
      const commandPalette = (() => {
        const control = selector => () => document.querySelector(selector)?.click();
        const workspaces = {id: 'workspaces', group: 'Workspaces', empty: true, search: () =>
          [...document.querySelectorAll('.primary-nav .nav-button[data-screen]')].map((button, index) => ({
            title: button.getAttribute('aria-label'), detail: `Workspace · ⌘ / Ctrl + ${index + 1}`,
            run() { openWorkspaceByKeyboard(button); }
          }))};
        const actions = {id: 'actions', group: 'Actions', empty: true, search: () => {
          const consoleOpen = document.querySelector('#native-console-toggle').getAttribute('aria-pressed') === 'true';
          const theme = document.documentElement.dataset.theme === 'light' ? 'dark' : 'light';
          return [
            {title: consoleOpen ? 'Close Console' : 'Open Console', detail: 'Action · ⌘ / Ctrl + J', run: control('#native-console-toggle')},
            {title: 'Open investigation notebook', detail: 'Action · Notebook', run: control('#open-investigation-notebook')},
            {title: `Switch to ${theme} theme`, detail: 'Action · Appearance', run: control('#theme-toggle')},
            {title: document.querySelector('#sidebar-toggle').getAttribute('aria-label'), detail: 'Action · ⌘ / Ctrl + B', run: control('#sidebar-toggle')}
          ];
        }};
        // Request rows without an exact native identity (demo and legacy rows)
        // open the way a row click does, after the same uniqueness check, and
        // leave the same Back stop and row focus as the exact link.
        function openPaletteRequest(id, identity) {
          if (identity) return openInvestigation({kind: 'request', identity});
          if (state.requests.filter(request => request.id === id).length !== 1) {
            investigationNotice('This request is no longer retained, or its row identifier is ambiguous. Nothing was selected.', 'stale'); return false;
          }
          if (investigationScreen() === 'traffic') investigationNavigation?.record();
          showScreen('traffic');
          if (!document.querySelector('#console-experiment-traffic').hidden) document.querySelector('#console-traffic-back').click();
          selectRequest(id);
          revealTrafficRow(id);
          const revision = investigationRevision;
          requestAnimationFrame(() => {
            if (revision !== investigationRevision || investigationScreen() !== 'traffic' || state.selectedRequestId !== id) return;
            ([...elements.requestRows.querySelectorAll('.request-row')].find(row => row.dataset.requestId === id) ?? elements.requestFilter).focus({preventScroll: true});
          });
          return true;
        }
        // A request the newest records do not hold whole is read from the store, as its Traffic row is.
        function openPaletteStoredRequest(row) {
          const retained = state.requests.find(request => request.id === row.id);
          if (retained && trafficRecordCount(retained) >= row.indexRow.records) return openPaletteRequest(row.id, investigationRequestIdentity(retained));
          if (investigationScreen() === 'traffic') investigationNavigation?.record();
          showScreen('traffic');
          if (!document.querySelector('#console-experiment-traffic').hidden) document.querySelector('#console-traffic-back').click();
          loadTrafficRequest(row, true);
          return true;
        }
        const requestItem = (request, identity, run) => ({
          // The host and full captured path, without the scheme.
          title: `${request.method} ${String(request.path ?? '').trim().replace(/^[a-z][a-z0-9+.-]*:\/\//i, '')}${request.urlTruncated ? '…' : ''}`,
          detail: [request.status, trafficTypeLabel(request.type), request.hostOnly ? 'host only' : '',
            identity ? `request ${identity.request} · process ${identity.process} · sequence ${identity.sequence} · session ${identity.session}` : 'no exact retained identity'].filter(Boolean).join(' · '),
          run});
        let requestItems = {requests: null, items: []};
        // The requests of the newest records, matched here by text and identifiers.
        function newestRequestItems() {
          if (requestItems.requests !== state.requests) requestItems = {requests: state.requests, items: state.requests.map(request => {
            const id = request.id, identity = investigationRequestIdentity(request);
            return requestItem(request, identity, () => openPaletteRequest(id, identity));
          })};
          return requestItems.items;
        }
        const requestIndex = typeof createTrafficIndexSearch === 'function' ? createTrafficIndexSearch({getIndex: () => state.trafficIndex, limit: 50}) : null;
        const requests = {id: 'requests', group: 'Requests', stop: () => requestIndex?.stop(), search: (query, {changed} = {}) => {
          const newest = newestRequestItems();
          // While the newest records are the whole session, nothing else is there to search.
          if (!state.eventNextBefore) return newest;
          // Titles leave the scheme out, so a leading method is searched as one.
          const text = query.replace(/^(get|head|post|put|patch|delete|options)\s+(?=\S)/i, 'method:$1 ');
          const answer = requestIndex?.want(text, changed) ?? {status: 'unavailable', rows: [], error: 'this window has no request index'};
          if (answer.status === 'searching') return {items: newest, searching: true, notes: ['Searching every stored request…']};
          if (answer.status !== 'ready') return {items: newest, notes: [`Only the newest ${countText(state.requests.length, 'request')} ${countWord(state.requests.length, 'was', 'were')} searched: ${answer.error}.`]};
          // The index matches the method, URL and status. The newest requests also match by identifier.
          const filter = trafficParseFilter(text);
          const others = newest.filter((item, index) => !(trafficHaystack(state.requests[index]).includes(filter.text) && trafficFilterAdmits(filter, state.requests[index])));
          return {items: [...answer.rows.map(row => {
            const root = row.indexRow.root;
            return {...requestItem(row, {request: root.request_id, session: root.session_id, process: root.process_id, sequence: root.sequence_number},
              () => openPaletteStoredRequest(row)), matched: true};
          }), ...others], more: answer.matching - answer.rows.length,
            notes: /^\d+$/.test(query) ? ['Request and process numbers are searched in the newest records only.'] : []};
        }};
        const files = {id: 'files', group: 'Files', search: () => capturedSources().map(source => {
          const id = source.artifact_id, identity = investigationArtifactIdentity(source);
          return {title: sourceDisplayName(source),
            detail: [source.url || '(anonymous)', sourceKindLabel(source.kind)?.[1] ?? source.kind, formatByteSize(source.byte_size), `artifact ${id}`].join(' · '),
            run() { if (identity) openInvestigation({kind: 'artifact', identity}); else { showScreen('sources'); selectArtifact(id); } }};
        })};
        function openPaletteFinding(id) {
          showScreen('vm');
          document.querySelector('#vm-show-findings')?.click();
          if (!state.vmFindings.some(finding => finding.findingId === id)) { investigationNotice('This VM finding is no longer listed. Nothing was selected.', 'stale'); return false; }
          selectVmFinding(id);
          // Linked navigation focuses the workspace's Back control on the next
          // frame; keep focus on the chosen finding instead.
          const revision = investigationRevision;
          requestAnimationFrame(() => { if (revision === investigationRevision && investigationScreen() === 'vm') vmFindingRow(id)?.focus({preventScroll: true}); });
          return true;
        }
        // The first text typed after the palette opened reads the analysis, and
        // the results, handler names included, are drawn again once it is there.
        let findingsAsked = false, findingsChanged = null;
        const findings = {id: 'vm-findings', group: 'VM findings', stop() { findingsAsked = false; findingsChanged = null; }, search: (query, {changed}) => {
          findingsChanged = changed;
          if (!findingsAsked) {
            findingsAsked = true;
            followVmAnalysis(true)?.then(() => findingsChanged?.());
          }
          const nameOf = vmFindingNames(state.vmFindings);
          return {searching: state.vmAnalysisReading !== null, items: state.vmFindings.map(finding => {
            const id = finding.findingId, text = finding.analysis ? vmFindingRowText(finding, 1, nameOf(finding)) : null;
            return {title: text?.name ?? finding.label,
              detail: `${text ? `${text.kind} · ${text.meta}` : finding.kind} · finding ${id} · investigation ${finding.investigationId} · ${finding.hostRuntime} · ${finding.confidence}`,
              run: () => openPaletteFinding(id)};
          })};
        }};
        // One entry that runs Search all files only when chosen; typing in
        // the palette never reads artifact bytes.
        const sourceText = {id: 'source-text', group: 'Search in sources', search: query => {
          const count = capturedSources().filter(source => !sourceHexArtifact(source)).length;
          return count ? [{title: `Search all sources for “${query}”`, detail: `Literal text in ${count} retained text ${count === 1 ? 'file' : 'files'} · Sources`,
            run: () => openSourceSearch(query)}] : [];
        }};
        return RebCommandPalette.mount({trigger: document.querySelector('#command-palette-open'),
          providers: [workspaces, actions, requests, files, findings, sourceText]});
      })();
      const evidenceNames = RebEvidenceNames.mount({
        validateLibrary: isLocalAnalystWorkspace,
        kinds: {
          request: {records: () => state.requests, unique: request => request.id,
            identity: request => RebEvidenceNames.requestIdentity(request, requestRootEvent(request))},
          artifact: {records: () => state.artifacts, unique: artifact => artifact.artifact_id,
            identity: artifact => artifact.kind === 'canvas_data_url' ? null : RebEvidenceNames.artifactIdentity(artifact)},
          handler: {records: workspace => vmOpcodeRows(workspace), version: () => [state.artifacts],
            identity: (row, workspace) => RebEvidenceNames.handlerIdentity({workspace, artifact: vmNameArtifact(workspace), row})}
        },
        onChange: renderEvidenceNames,
        onReachable: ({lost, back}) => {
          const of = modules => modules.length === 1 ? `Wasm module ${modules[0].slice(0, 12)}…` : `${modules.length} Wasm modules`;
          if (lost.length) investigationNotice(`The saved names of ${of(lost)} cannot be read: a names file is malformed, from another version or could not be opened. `
            + 'Names already on screen stay, and new ones are refused until it can be read.', 'unavailable');
          else investigationNotice(`The saved names of ${of(back)} can be read again.`);
        },
        catalog: evidenceNameCatalog
      });
      bindRenameControls();

      renderFirstView();
      startPolling();

      initializeInvestigationNavigation();
      const investigationNotebook = RebInvestigationNotebook.mount({
        button: document.querySelector('#open-investigation-notebook'),
        validateLibrary: isLocalAnalystWorkspace,
        // The notebook and Analyst hold separate copies of one library. After
        // a notebook write commits, Analyst reloads its copy, so its next save
        // does not meet a generation conflict that this app caused itself.
        // The notebook reloads on every open, and it is modal, so the reverse
        // direction needs nothing here.
        fetcher: async (path, options) => {
          const response = await fetch(path, options);
          if (path === '/api/local-analyst/actions' && response.ok) queueMicrotask(() => refreshLocalAnalyst());
          return response;
        },
        getContext: () => ({events: state.events, artifacts: state.artifacts,
          readRecord: async (reference, signal) => (await readEvidenceRecord({session_id: reference.session, process_id: Number(reference.process),
            sequence_number: reference.sequence}, {whole: true, fetcher: (input, init) => fetch(input, init), signal})).found.map(item => item.event)}),
        getSelection: () => {
          if (investigationScreen() === 'sources') {
            const artifact = selectedSource();
            if (artifact?.source_type !== 'artifact') return null;
            const identity = investigationArtifactIdentity(artifact);
            const range = investigationSame(investigationRange?.identity, identity) ? investigationRange : null;
            return {kind: 'artifact', artifact, range};
          }
          let event = investigationScreen() === 'evidence' ? evidenceWorkspace.selectedEvent() : null;
          if (investigationScreen() === 'traffic') event = requestTraceRoot(state.requests.find(item => item.id === state.selectedRequestId));
          // The notebook checks it against the newest window or the stored record itself.
          return event ? {kind: 'event', event} : null;
        },
        openReference: async (reference, token, still) => {
          if (reference.type === 'captured-artifact') return openInvestigation({kind: 'artifact', identity: reference,
            range: reference.range, relation: 'Opened a saved exact artifact reference. The note is researcher interpretation.'});
          const same = event => {try {return RebInvestigationNotebook.eventCanonical(event) === token;} catch {return false;}};
          const opened = await evidenceWorkspace.openRecord({session_id: reference.session, process_id: Number(reference.process), sequence_number: reference.sequence},
            {accept: same, still, reveal: () => showScreen('evidence'), saved: true});
          return opened.status === 'opened';
        }
      });
      initializePaneLayout();

      // Native disclosures keep the application menus keyboard-accessible without
      // claiming an ARIA menubar's separate arrow-key interaction model.
      const vmMenus = [...document.querySelectorAll('.vm-menu')];
      bindVmMenus();
