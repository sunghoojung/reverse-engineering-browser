/* The agent dock's session with native, a part of the dock (agent_panel.js
 * makes it with createAgentPanelSession): status and data sharing, model
 * lists, CLI sign-in checks and provider accounts, the choice turning on
 * would use, consent, and turning on, starting over, switching, lowering and
 * raising the permission level and turning off. `ctx` is the dock's shared
 * state (see agent_panel.js). This file loads before agent_panel.js. */
function createAgentPanelSession(ctx) {
  'use strict';
  const {rowId, call, view, transcript, citeChecks, heights, applyPreferences, bridgeFailure, appendNotice, scheduleRender, scheduleTranscript,
    render, focusDefault, PERMISSIONS, permissionRank, permissionInfo, providerInfo, authFor, loopFor, modelKey, subscriptionOf, credential,
    activeChoice, runningPermission, ingestRows, noteUnreadable, syncEngine, loadRuntime, persist, handleRuntimeEvent, createCliRuntime} = ctx;
  // Made by a later part (agent_panel_menus.js), so looked up when called.
  const closeMenu = (...args) => ctx.closeMenu(...args);
  const closeSheet = (...args) => ctx.closeSheet(...args);
  const closePicker = (...args) => ctx.closePicker(...args);
  // How many times each provider's key was removed, so that a model list asked
  // for with a removed key is not kept when its answer arrives.
  const keyRemovals = {};

  async function sessionKey() {
    const response = await fetch('/api/session/context', {cache: 'no-store'});
    if (!response.ok) throw new Error('The session identity could not be read.');
    const instance = (await response.json()).instance_id;
    if (typeof instance !== 'string' || !instance) throw new Error('The session identity could not be read.');
    return instance;
  }

  async function refreshStatus() {
    try {
      view.status = await call('status');
      applyPreferences(view.status.preferences);
      syncEngine(view.status.engine);
      view.surfaceError = '';
      if (view.status.available) {
        if (authFor() === 'subscription' && loopFor() === 'cli' && subscriptionOf(view.provider).signedIn === undefined) checkSubscription();
        if (credential().ready) refreshModels();
      }
    } catch (error) {
      view.status = {available: false, reason: 'offline-workspace'};
      view.surfaceError = bridgeFailure(error);
    }
    scheduleRender();
  }

  async function refreshModels() {
    const provider = view.provider, auth = authFor(provider), key = modelKey(provider);
    if (view.models[key]) return;
    const removals = keyRemovals[provider];
    try {
      const result = await call('models', {provider, auth});
      // Without a key, or when the request is refused or fails, native answers
      // with the default model alone. The picker shows that with no list, so
      // nothing is kept and the next request asks the provider again.
      if (!result.fromProvider || auth === 'key' && removals !== keyRemovals[provider]) return;
      view.models[key] = result.models;
      // A key's list also replaces a chosen model it lacks: turning on again
      // after a removal can carry the last key's model back into the choice.
      if (!view.model[key] || auth === 'key' && !result.models.includes(view.model[key])) {
        view.model[key] = result.models.includes(result.defaultModel) ? result.defaultModel : result.models[0];
      }
      scheduleRender();
    } catch { /* The default model remains selectable. */ }
  }

  // A CLI is asked whether it is signed in only when its subscription is chosen.
  async function checkSubscription(id = view.provider) {
    if (view.checking[id]) return;
    view.checking[id] = true;
    scheduleRender();
    try {
      view.subs[id] = await call('subscriptionStatus', {provider: id});
    } catch (error) {
      view.subs[id] = {signedIn: false, reason: bridgeFailure(error)};
    } finally {
      view.checking[id] = false;
    }
    if (id === view.provider && credential(id).ready) refreshModels();
    scheduleRender();
  }

  // The provider and payment turning on would use. A CLI is asked whether it
  // is signed in only when its subscription is chosen.
  function setChoice(id, mode) {
    if (view.phase !== 'off') return;
    let remember = false;
    if (view.provider !== id) {
      view.provider = id;
      view.setupNotice = '';
      remember = true;
    }
    if (mode && providerInfo(id)?.supportsKey !== false && view.auth[id] !== mode) {
      view.auth[id] = mode;
      view.setupNotice = '';
      remember = true;
    }
    // Native saves the provider and payment for the next app run.
    if (remember && view.native) call('remember', {provider: id, auth: authFor(id)}).catch(() => {});
    if (authFor(id) === 'subscription' && loopFor(id) === 'cli' && subscriptionOf(id).signedIn === undefined) checkSubscription(id);
    if (credential(id).ready) refreshModels();
    render();
  }
  const chooseProvider = id => setChoice(id);
  const chooseAuth = mode => setChoice(view.provider, mode);

  const accountActions = {
    signIn: async () => {
      view.signingIn = true;
      render();
      try {
        view.subs.chatgpt = await call('subscriptionSignIn', {provider: 'chatgpt'});
        await refreshStatus();
        delete view.subs.chatgpt;
        refreshModels();
      } catch (error) {
        appendNotice(bridgeFailure(error), 'error');
      } finally {
        view.signingIn = false;
        render();
      }
    },
    cancelSignIn: () => { call('subscriptionCancel', {provider: 'chatgpt'}).catch(() => {}); },
    check: () => checkSubscription(),
    addKey,
  };

  async function signOut() {
    try {
      const result = await call('subscriptionSignOut', {provider: 'chatgpt'});
      if (result?.notice) appendNotice(result.notice);
      delete view.subs.chatgpt;
      await refreshStatus();
    } catch (error) { appendNotice(bridgeFailure(error), 'error'); }
  }

  async function addKey() {
    try {
      await call('setKey', {provider: view.provider});
      await refreshStatus();
      await refreshModels();
    } catch (error) { appendNotice(bridgeFailure(error), 'error'); }
    focusDefault();
  }

  async function removeKey() {
    const provider = view.provider;
    try {
      // The native app shows the confirmation; the web view has no dialog surface.
      const result = await call('clearKey', {provider});
      // Cancelled, the key is still there. Removed, its model list and the model
      // chosen from it go with it: the next key may not offer them.
      if (result.providers?.find(item => item.id === provider)?.hasKey === false) {
        keyRemovals[provider] = (keyRemovals[provider] ?? 0) + 1;
        delete view.models[`${provider}:key`];
        delete view.model[`${provider}:key`];
      }
      await refreshStatus();
    } catch (error) { appendNotice(bridgeFailure(error), 'error'); }
  }

  // Turning on always passes the disclosure for the selected provider and payment.
  function requestConsent(level) {
    if (view.phase !== 'off' || view.turning || !view.status?.available) return;
    if (typeof level === 'string' && permissionRank(level) >= 0) view.permission = level;
    const state = credential();
    if (!state.ready) { view.setupNotice = {text: state.text || 'This provider is not ready yet.', kind: 'error'}; render(); return; }
    view.setupNotice = '';
    view.consenting = true;
    render();
    document.getElementById('agent-consent-accept')?.focus();
  }

  // Enables native for one session and builds the loop that drives it.
  async function startAgent({provider, auth, model, permission, key}) {
    view.sessionKey = key;
    const result = await call('enable', {provider, auth, model, permission, sessionKey: key});
    if ((result.engine?.loop ?? loopFor(provider, auth)) === 'cli') {
      ctx.runtime = createCliRuntime();
    } else {
      let api;
      try { api = await loadRuntime(provider); }
      catch (error) { view.status = await call('disable'); syncEngine(view.status.engine); throw error; }
      ctx.runtime = api.createAgentRuntime({
        bridge: {call, onFetchEvent: listener => { ctx.fetchListener = listener; }},
        provider, model: result.engine?.model ?? model, tools: result.tools ?? [], emit: handleRuntimeEvent,
        permission: result.engine?.permission ?? 'read-only',
      });
    }
    view.status = result;
    syncEngine(result.engine);
  }

  async function confirmConsent() {
    view.consenting = false;
    view.turning = true;
    view.setupNotice = '';
    render();
    try {
      const key = await sessionKey();
      const level = view.permission;
      // Native saves the level, provider and payment once it is on; the
      // next consent, in this run or a later one, starts from them.
      await startAgent({provider: view.provider, auth: authFor(), model: view.model[modelKey()] ?? '', permission: level, key});
      const page = await call('transcript', {});
      view.olderBefore = page.before ?? null;
      view.olderAvailable = view.olderBefore !== null;
      const restored = page.rows ?? [];
      transcript.clear();
      if (restored.length) {
        ingestRows(restored);
        transcript.add({id: rowId('n'), role: 'notice', text: 'Earlier rows from this session. They are shown here and not resent to the model.'});
      }
      noteUnreadable(page);
      await call('panel', {visible: true});
    } catch (error) {
      appendNotice(bridgeFailure(error), 'error');
    } finally {
      view.turning = false;
      scheduleTranscript(true);
      render();
      focusDefault();
    }
  }

  // A new conversation is the same session, provider, model and permission
  // the researcher already agreed to, started again with an empty history.
  // Earlier rows stay in the local transcript unless it is cleared.
  async function restartConversation({clear = false} = {}) {
    if (view.phase === 'off' || view.running || view.turning) return;
    const engine = view.status?.engine ?? {};
    const choice = {provider: engine.provider ?? view.provider, auth: engine.auth ?? authFor(), model: engine.model ?? '',
      permission: engine.permission ?? 'read-only'};
    const had = transcript.rows().length > 0 || view.olderAvailable;
    view.turning = true;
    render();
    try {
      const key = await sessionKey();
      if (key !== view.sessionKey) {
        // Consent was for that session; a different one asks again.
        view.turning = false;
        await turnOff();
        appendNotice('The capture session changed. Turn the agent on again for this one.');
        return;
      }
      if (clear) await call('clearTranscript');
      ctx.runtime?.dispose();
      ctx.runtime = null;
      ctx.fetchListener = null;
      await startAgent({...choice, key});
      transcript.clear();
      heights.clear();
      citeChecks.clear();
      ctx.lastWindow = '';
      view.pins = [];
      view.usage = null;
      view.olderBefore = null;
      view.olderAvailable = !clear && had;
      await call('panel', {visible: true});
    } catch (error) {
      appendNotice(bridgeFailure(error), 'error');
    } finally {
      view.turning = false;
      scheduleTranscript(true);
      render();
    }
  }

  // Choosing another provider, payment or model while on is the same as
  // switching off by hand, choosing, and turning on again behind the disclosure.
  async function switchTo(id, mode, model) {
    if (view.running || view.turning) return;
    closePicker(false);
    await turnOff();
    setChoice(id, mode);
    if (model) view.model[modelKey(id)] = model;
    if (credential().ready) requestConsent();
    focusDefault();
  }

  // Lowering applies at once, in native first: the next tool call and the
  // next model call use the new level, and the conversation continues.
  async function lowerPermission(level) {
    if (view.phase === 'off' || permissionRank(level) < 0 || permissionRank(level) >= permissionRank(runningPermission())) return;
    try {
      const result = await call('lowerPermission', {permission: level});
      view.status = result;
      syncEngine(result.engine);
      ctx.runtime?.setPermission?.({permission: level, tools: result.tools ?? []});
      view.permission = level;
      const info = permissionInfo(level);
      appendNotice(`Permission lowered to ${info.label}. ${info.text}`);
      persist({role: 'notice', text: `Permission lowered to ${info.label}.`});
    } catch (error) { appendNotice(bridgeFailure(error), 'error'); }
    render();
  }

  // Raising is turning on again: off, then consent with the next level chosen.
  async function raisePermission() {
    if (view.phase === 'off' || view.running || view.turning) return;
    const next = PERMISSIONS[Math.min(PERMISSIONS.length - 1, permissionRank(runningPermission()) + 1)].id;
    const choice = activeChoice();
    await turnOff();
    setChoice(choice.provider, choice.auth);
    if (choice.model) view.model[modelKey(choice.provider)] = choice.model;
    if (credential().ready) requestConsent(next);
    focusDefault();
  }

  async function turnOff() {
    ctx.runtime?.dispose();
    ctx.runtime = null;
    ctx.fetchListener = null;
    view.running = false;
    try { const result = await call('disable'); view.status = result; syncEngine(result.engine); }
    catch (error) { appendNotice(bridgeFailure(error), 'error'); }
    view.consenting = false;
    view.pins = [];
    view.olderAvailable = false;
    transcript.clear();
    heights.clear();
    citeChecks.clear();
    ctx.lastWindow = '';
    closeMenu(false);
    closePicker(false);
    closeSheet(false);
    render();
    scheduleTranscript(true);
  }

  return {refreshStatus, setChoice, chooseProvider, chooseAuth, accountActions, signOut, removeKey, requestConsent, confirmConsent,
    restartConversation, switchTo, lowerPermission, raisePermission, turnOff};
}
