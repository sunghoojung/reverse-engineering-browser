/* Mounts the Sources debugger sidebar (debugger_sidebar.js): registers the
 * built-in sections, reserving their ids, then makes the controller with the
 * Sources workspace's hooks. It loads last of the sidebar's files, so all it
 * calls has loaded; scripts after it add their own sections. */

for (const section of [debuggerThreadsSection(), debuggerWatchSection(), debuggerObservationsSection(), debuggerPausingSection()]) {
  globalThis.RebDebuggerSidebar.addSection(section);
  debuggerSidebarReserved.add(section.id);
}

// Wiring to the Sources workspace. Every app function is looked up when it
// is needed, so this file also loads where the workspace is absent.
(() => {
  const root = document.querySelector('#debugger-sidebar'), toggle = document.querySelector('#source-debugger-toggle');
  const screen = document.querySelector('#screen-sources'), details = document.querySelector('#source-sidebar');
  if (!root || !toggle || !screen || !details) return;
  const appState = () => typeof state === 'object' && state ? state : null;
  let origins = {artifacts: null, map: new Map()};
  const hooks = {
    // A live window polls its backend; the stored-evidence window (reb://)
    // answers from its fixed store; any other window has no backend.
    mode: () => location.protocol === 'http:' || location.protocol === 'https:' ? 'live' : location.protocol === 'reb:' ? 'stored' : 'none',
    // A stored, ended or stopped session answers the same reads, and nothing
    // new is coming.
    capturing() {
      const app = appState();
      return !app || (app.sessionMode === 'live' && !app.sessionEnded && !app.captureStopped);
    },
    fetch: (input, init) => fetch(input, init),
    overlays: () => getComputedStyle(root).position === 'absolute',
    closeDetails() {
      const app = appState();
      if (app?.sourceSidebarOpen && typeof renderSourceSidebar === 'function') { app.sourceSidebarOpen = false; renderSourceSidebar(); }
    },
    syncLayout(open) { screen.dataset.sidebarOpen = String(open || !details.hidden); },
    refreshTree() { if (typeof renderSourceTree === 'function') renderSourceTree(); },
    // A frame's origin from its retained document artifact, matched by exact session and frame.
    frameOrigin(session, frame) {
      const artifacts = appState()?.artifacts;
      if (!Array.isArray(artifacts) || typeof sourceTreeDocumentArtifact !== 'function' || typeof sourceTreeUrl !== 'function') return null;
      if (origins.artifacts !== artifacts) {
        origins = {artifacts, map: new Map()};
        for (const artifact of artifacts) {
          const key = `${artifact.session_id}:${artifact.frame_id}`;
          if (origins.map.has(key) || !sourceTreeDocumentArtifact(artifact)) continue;
          const url = sourceTreeUrl(artifact.url);
          if (url.identity[0] === 'url') origins.map.set(key, url.origin);
        }
      }
      return origins.map.get(`${session}:${frame}`) ?? null;
    },
    // The Initiator tab's own path, so both open a resolved frame alike.
    openSource(resolution) {
      if (typeof openResolvedFrame !== 'function' || !resolution?.artifact_id) return;
      if (hooks.overlays()) debuggerSidebarController?.setOpen(false);
      openResolvedFrame(resolution);
    },
    // The renderer request's Traffic row, named by the request index's own row
    // identity, selected the way a click on that row selects it. A row outside
    // the block Traffic holds is located in the request index first. Nothing
    // switches screens once `signal` is aborted, the sidebar is closed or
    // Sources is no longer showing.
    async openRequest(record, signal) {
      const app = appState(), id = `S${record.session_id}:R${record.process_id}:${record.request_id}`;
      const name = `Request ${record.request_id} of renderer ${record.process_id}`;
      // Leaving Sources and coming back counts as moving on, as closing does.
      const stopped = debuggerSidebarController?.stops() ?? 0;
      const moved = () => signal?.aborted || !debuggerSidebarController?.isOpen() || screen.hidden || debuggerSidebarController.stops() !== stopped;
      if (!app || typeof selectTrafficRow !== 'function' || typeof showScreen !== 'function') return `${name} cannot be opened: Traffic is not available here.`;
      let located = null;
      if (!app.trafficIndex?.row?.(id) && !(app.requests ?? []).some(request => request.id === id)) {
        if (!app.trafficIndex || typeof loadTrafficRequest !== 'function' || typeof trafficIndexRequest !== 'function') {
          return `${name} is not among the Traffic rows loaded now, and no request index can locate it. Its stack is shown here.`;
        }
        const ask = async parameters => {
          const deadline = AbortSignal.timeout(DEBUGGER_SIDEBAR.deadline);
          let response;
          try {
            response = await hooks.fetch(`/api/requests?${new URLSearchParams({sort: 'capture', order: 'asc', limit: '1', ...parameters})}`,
              {cache: 'no-store', signal: signal && typeof AbortSignal.any === 'function' ? AbortSignal.any([signal, deadline]) : deadline});
          } catch (error) {
            if (deadline.aborted && !signal?.aborted) throw new Error('the request index did not answer within 10 seconds');
            throw error;
          }
          const page = await response.json().catch(() => null);
          if (!response.ok || page?.format !== 'reb-request-index-v2' || !Array.isArray(page.requests)) throw new Error(`the request index answered HTTP ${response.status}`);
          return page;
        };
        try {
          const position = (await ask({offset: '0', locate: id})).located?.[id];
          if (moved()) return null;
          if (!Number.isSafeInteger(position)) return `${name} is not in the request index. Its stack is shown here.`;
          const row = (await ask({offset: String(position)})).requests[0];
          if (moved()) return null;
          if (row?.id !== id) return `${name} moved in the request index while it was located. Nothing was selected.`;
          located = trafficIndexRequest(row, app.sessionMode === 'demo' ? 'demo' : 'live');
        } catch (error) {
          if (moved()) return null;
          return `${name} was not located: ${error?.message ?? error}.`;
        }
      }
      if (moved()) return null;
      if (hooks.overlays()) debuggerSidebarController?.setOpen(false);
      showScreen('traffic');
      if (typeof setConsoleTrafficView === 'function') setConsoleTrafficView(false);
      app.inspectorTab = 'initiator';
      // Traffic's own selection; it reads the row's records when the newest window lacks them.
      if (located && !app.trafficIndex.row(id)) loadTrafficRequest(located, true);
      else selectTrafficRow(id);
      if (typeof renderInspector === 'function') renderInspector();
      return null;
    },
    consoleLive: () => globalThis.RebNativeConsole?.liveDocument?.() ?? null,
    // Watch rules arm only through the Console's connection; this opens it there.
    canOpenConsole: () => typeof globalThis.RebNativeConsole?.open === 'function',
    openConsole() {
      if (hooks.overlays()) debuggerSidebarController?.setOpen(false);
      globalThis.RebNativeConsole?.open?.();
    },
    watch: (rules, keep) => globalThis.RebNativeConsole?.watch?.(rules, keep) ?? Promise.resolve(null),
    sequenceGaps: () => typeof shownSequenceGaps === 'function' ? shownSequenceGaps() : null
  };
  debuggerSidebarController = createDebuggerSidebar({root, toggle, screen, hooks});
})();
