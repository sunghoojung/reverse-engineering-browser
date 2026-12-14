/* The agent dock's loop glue, a part of the dock (agent_panel.js makes it
 * with createAgentPanelLoop): the LangGraph bundle, loaded per provider the
 * first time the agent turns on; the CLI runtime, which keeps the same
 * interface while a Claude or Grok CLI runs its own loop natively; what the
 * local transcript keeps; and the events the graph and native send. `ctx` is
 * the dock's shared state (see agent_panel.js). This file loads before
 * agent_panel.js. */
function createAgentPanelLoop(ctx) {
  'use strict';
  const {call, view, transcript, heights, bridgeFailure, appendNotice, scheduleTranscript, render} = ctx;
  // Made by a later part (agent_panel_session.js), so looked up when called.
  const refreshStatus = (...args) => ctx.refreshStatus(...args);

  // The running state belongs to the graph in this page, not to native status.
  function syncEngine(engine) {
    if (!engine) return;
    view.phase = engine.phase;
    if (engine.phase !== 'off' && engine.provider) view.provider = engine.provider;
    if (engine.phase !== 'off' && engine.provider && engine.auth) view.auth[engine.provider] = engine.auth;
  }

  // The LangGraph bundle loads the first time the agent is turned on in this
  // document, so a closed or never-used dock parses none of it.
  // One bundle per provider, so a session parses only its own SDK.
  const runtimeModules = {};
  function loadRuntime(provider) {
    const loaded = globalThis.RebAgentRuntimes?.[provider];
    if (loaded) return Promise.resolve(loaded);
    runtimeModules[provider] ??= new Promise((resolve, reject) => {
      const script = document.createElement('script');
      script.src = `agent_runtime_${provider}.js`;
      script.onload = () => globalThis.RebAgentRuntimes?.[provider] ? resolve(globalThis.RebAgentRuntimes[provider]) : reject(new Error('The agent runtime did not load.'));
      script.onerror = () => { delete runtimeModules[provider]; script.remove(); reject(new Error('This build does not include the agent runtime.')); };
      document.head.append(script);
    });
    return runtimeModules[provider];
  }

  // What the graph shows is also what the local transcript keeps.
  function persist(row) {
    call('transcriptAppend', {row}).catch(error => appendNotice(`This row is shown but was not saved to the local transcript: ${bridgeFailure(error)}`, 'error'));
  }
  function handleRuntimeEvent(event) {
    if (event.type === 'tool' && event.state !== 'running') {
      persist({role: 'tool', id: event.id, turnId: event.turnId, name: event.name, arguments: event.arguments, state: event.state,
        result: event.result, isError: event.isError, resultBytes: event.resultBytes});
    } else if (event.type === 'assistantDone') persist({role: 'assistant', rowId: event.rowId, turnId: event.turnId, delta: event.text});
    else if (event.type === 'notice') persist({role: 'notice', text: event.text});
    else if (event.type === 'error') persist({role: 'notice', text: event.message, kind: 'error'});
    else if (event.type === 'turnEnd') {
      view.running = false;
      call('turn', {running: false}).catch(() => {});
      render();
    }
    handleEvent(event);
  }

  // The CLI loops run natively; this keeps the panel's runtime interface.
  // Rows arrive through __rebAgentEvent marked `cli`.
  function createCliRuntime() {
    const waiting = new Set();
    let running = false;
    return {
      get running() { return running; },
      send({turnId, text, context, pins}) {
        running = true;
        return call('cliSend', {turnId, text, context, pins}).catch(error => {
          receiveCli({type: 'error', turnId, message: bridgeFailure(error), cli: true});
          receiveCli({type: 'turnEnd', turnId, stopped: false, cli: true});
        });
      },
      observe(event) {
        if (event.type === 'approval') waiting.add(event.callId);
        if (event.type === 'turnEnd') { waiting.clear(); running = false; }
      },
      decide(callId, allow) {
        if (!waiting.delete(callId)) return false;
        call('cliDecide', {callId, allow}).catch(() => {});
        return true;
      },
      cancel() { call('cliCancel').catch(() => {}); },
      dispose() { waiting.clear(); running = false; },
    };
  }

  function receiveCli(event) {
    ctx.runtime?.observe?.(event);
    handleRuntimeEvent(event);
  }

  function handleEvent(event) {
    if (event.type === 'fetchChunk' || event.type === 'fetchEnd' || event.type === 'fetchError') { ctx.fetchListener?.(event); return; }
    if (event.type === 'assistantDone') return;
    if (event.type === 'status') {
      if (view.status) view.status.engine = event;
      syncEngine(event);
      render();
      return;
    }
    // Settings changed data sharing: availability comes from status again.
    if (event.type === 'sharing') { refreshStatus(); return; }
    if (event.type === 'text') {
      if (!transcript.get(event.rowId)) transcript.add({id: event.rowId, role: 'assistant', text: ''});
      transcript.appendText(event.rowId, event.delta);
      heights.delete(event.rowId);
      scheduleTranscript();
      return;
    }
    if (event.type === 'tool') {
      const patch = {state: event.state, name: event.name, arguments: event.arguments,
        ...(event.result !== undefined ? {result: event.result, resultBytes: event.resultBytes, isError: event.isError} : {})};
      if (transcript.get(event.id)) transcript.update(event.id, patch);
      else transcript.add({id: event.id, role: 'tool', ...patch});
      scheduleTranscript(true);
      return;
    }
    if (event.type === 'approval') {
      transcript.add({id: `approval-${event.callId}`, role: 'approval', callId: event.callId, name: event.name, arguments: event.arguments, state: 'pending'});
      ctx.approvalFocus = `approval-${event.callId}`;
      view.follow = true;
      scheduleTranscript(true);
      return;
    }
    if (event.type === 'notice') { appendNotice(event.text); return; }
    if (event.type === 'error') { appendNotice(event.message, 'error'); return; }
    if (event.type === 'toolServer') { view.surfaceError = event.reason; appendNotice(event.reason, 'error'); return; }
    if (event.type === 'turnEnd') {
      if (event.inputTokens) view.usage = {input: event.inputTokens, output: event.outputTokens};
      scheduleTranscript();
    }
  }
  globalThis.__rebAgentEvent = event => (event?.cli ? receiveCli(event) : handleEvent(event));

  return {syncEngine, loadRuntime, persist, handleRuntimeEvent, createCliRuntime};
}
