/* The agent dock's centered states, a part of the dock (agent_panel.js makes
 * it with createAgentPanelSurface): loading, the message when the agent
 * cannot turn on (outside the macOS app, data sharing off, no session API,
 * no tool server), setup with a card per provider, consent with the four
 * permission levels, and the empty conversation. `ctx` is the dock's shared
 * state (see agent_panel.js). This file loads before agent_panel.js. */
function createAgentPanelSurface(ctx) {
  'use strict';
  const {call, element, button, view, transcript, icon, surface, log, input, restoreFocus, focusKeyIn, render, focusDefault, PERMISSIONS,
    permissionInfo, AUTO_WARNING, STAYS_VISIBLE, FULL_LEAVES, FULL_SESSIONS, providerInfo, authFor, modelKey, modesOf, CLI_NAMES, standInApplies,
    credential, credentialBadge, modelName, selectedModel, choiceLabel, disclosureText, shortDisclosure, badgeNode, loadOlder, chooseProvider,
    chooseAuth, accountActions, requestConsent, confirmConsent, togglePicker} = ctx;

  /* ---- Centered states: setup, consent, empty and messages ---- */

  function surfaceState() {
    if (!view.native) return {kind: 'message', title: 'Available in the macOS app', text: 'The agent runs in the native app, which holds your key and the local tool server. Open this workspace in Origin Trace.'};
    if (!view.status) return {kind: 'loading'};
    if (view.status.available === false) {
      // Data sharing (Settings) is held per session: off means the in-app
      // agent sends nothing to a model provider, so it cannot be turned on.
      // Turning it on applies from the next session. reb-api mcp clients keep
      // their own flags.
      if (view.status.reason === 'sharing-off') {
        return view.status.sharing?.saved
          ? {kind: 'message', title: 'Data sharing starts next session', text: 'Data sharing was off when this session started, so the in-app agent sends nothing to a model provider here. It is on in Settings and applies from the next session.', action: 'settings'}
          : {kind: 'message', title: 'Data sharing is off', text: 'The in-app agent sends nothing from this session to a model provider, so it cannot be turned on. Data sharing in Settings turns it on from the next session. Coding agents connected through scripts/reb-api-mcp.sh follow their own --permission or --allow-content flags, not this switch. This session\'s transcript stays on this Mac.', action: 'settings'};
      }
      return view.status.reason === 'offline-workspace'
        ? {kind: 'message', title: 'Needs a live or opened session', text: 'The agent reads evidence through a session\'s local API. This offline workspace has none. Start a live capture to use it.'}
        : {kind: 'message', title: 'Tool server missing', text: 'The agent\'s tool server (OriginTraceAPI) is missing from this copy of Origin Trace. Install Origin Trace again to use the agent. Captured evidence can be read without it.'};
    }
    if (view.consenting) return {kind: 'consent'};
    if (view.phase === 'off') return {kind: 'setup'};
    if (transcript.rows().length) return null;
    if (view.phase === 'stopped') return {kind: 'message', tone: 'error', title: 'Disconnected', text: view.surfaceError || 'The local tool server stopped. Ask again to restart it.'};
    return {kind: 'empty'};
  }

  let surfaceKey = '';
  function renderSurface() {
    const state = surfaceState();
    surface.hidden = !state;
    log.hidden = Boolean(state);
    if (!state) { if (surfaceKey) { surfaceKey = ''; surface.replaceChildren(); } return; }
    // Everything a state is drawn from, so a selection change in the
    // workspace never rebuilds the controls under the pointer or the focus.
    const key = JSON.stringify([state, view.provider, view.auth, view.status?.standIn, view.status?.providers, view.subs, view.checking,
      view.signingIn, view.model, view.models[modelKey()], view.setupNotice, view.turning, view.olderAvailable]);
    if (key === surfaceKey) return;
    surfaceKey = key;
    const focusKey = focusKeyIn(surface);
    // Focus the panel placed itself moves on to the next decision; focus the
    // researcher placed stays on the same control.
    const placed = document.activeElement === surface || (ctx.autoFocused && document.activeElement === ctx.autoFocused);
    const builders = {setup: setupSurface, consent: consentSurface, empty: emptySurface, loading: loadingSurface, message: messageSurface};
    surface.replaceChildren(builders[state.kind](state));
    if (placed || (!restoreFocus(surface, focusKey) && focusKey !== undefined)) focusDefault();
  }

  function welcome(className, name, title, text) {
    const node = element('div', `agent-center ${className}`);
    node.append(icon(name, 'agent-center-icon'), element('h3', 'agent-center-title', title));
    if (text) node.append(centerText(text));
    return node;
  }

  // Command-line flags and script paths stay whole on one line: WebKit would
  // otherwise break "--permission" between its two hyphens. Still text nodes.
  function centerText(text) {
    const node = element('p', 'agent-center-text');
    text.split(/(--[a-z][a-z-]*|scripts\/[\w.-]+)/).forEach((part, index) => {
      if (part) node.append(index % 2 ? element('span', 'agent-nowrap', part) : document.createTextNode(part));
    });
    return node;
  }

  function loadingSurface() {
    const node = element('div', 'agent-center agent-loading');
    node.append(element('span', 'agent-spinner'), element('span', 'agent-center-text', 'Loading'));
    return node;
  }

  function messageSurface(state) {
    const node = welcome('agent-message', state.tone === 'error' ? 'error' : 'agent', state.title, state.text);
    if (state.tone) node.dataset.tone = state.tone;
    if (state.action === 'settings') {
      const open = button('agent-button agent-open-settings', 'Open Settings', () => { call('openSettings').catch(() => {}); });
      open.id = 'agent-open-settings';
      node.append(open);
    }
    return node;
  }

  // Off: each provider with what it needs, then one way to turn on.
  function setupSurface() {
    const node = welcome('agent-setup', 'agent', 'The agent is off', 'Turn it on for this session to ask about the evidence. Nothing is sent until you do.');
    const list = element('div', 'agent-providers');
    list.setAttribute('role', 'group');
    list.setAttribute('aria-label', 'Provider');
    for (const provider of view.status?.providers ?? []) list.append(providerCard(provider));
    node.append(list);
    if (view.setupNotice) {
      const note = element('p', `agent-setup-note${view.setupNotice.kind === 'error' ? ' agent-setup-error' : ''}`, view.setupNotice.text);
      note.setAttribute('role', view.setupNotice.kind === 'error' ? 'alert' : 'status');
      node.append(note);
    }
    const turnOn = button('agent-button agent-button-primary agent-turn-on', 'Turn on for this session', requestConsent);
    turnOn.id = 'agent-turn-on';
    turnOn.dataset.focusKey = 'turn-on';
    turnOn.disabled = !credential().ready || view.turning;
    turnOn.setAttribute('aria-describedby', 'agent-account-text');
    node.append(turnOn, element('p', 'agent-leaves', shortDisclosure()));
    return node;
  }

  function providerCard(provider) {
    const id = provider.id, selected = id === view.provider, auth = authFor(id), state = credential(id, auth);
    const card = element('div', `agent-provider${selected ? ' agent-provider-selected' : ''}`);
    const pick = button('agent-provider-pick', '', () => chooseProvider(id));
    pick.dataset.provider = id;
    pick.dataset.focusKey = `provider:${id}`;
    pick.setAttribute('aria-pressed', String(selected));
    const badge = credentialBadge(id, auth);
    pick.append(element('span', 'agent-provider-name', provider.label), badgeNode(badge.tone === 'ready' ? {tone: 'ready', text: 'Ready'} : badge));
    const status = element('p', 'agent-provider-status', state.text);
    card.append(pick, status);
    // The rest of the card selects it too; only its own controls do something else.
    card.addEventListener('click', event => { if (!event.target.closest('button')) chooseProvider(id); });
    if (!selected) return card;
    card.id = 'agent-account';
    status.id = 'agent-account-text';
    const controls = element('div', 'agent-provider-controls');
    if (modesOf(provider).length > 1) {
      const segment = element('div', 'agent-segment');
      segment.setAttribute('role', 'group');
      segment.setAttribute('aria-label', 'Pay with');
      for (const mode of modesOf(provider)) {
        const node = button('agent-segment-button', mode === 'key' ? 'API key' : 'Subscription', () => chooseAuth(mode));
        node.dataset.auth = mode;
        node.dataset.focusKey = `auth:${mode}`;
        node.setAttribute('aria-pressed', String(mode === auth));
        segment.append(node);
      }
      controls.append(segment);
    } else {
      // One way to pay is stated, not offered as a choice.
      controls.append(element('span', 'agent-mode-only', 'Subscription only'));
    }
    controls.append(element('span', 'agent-spacer'));
    const labels = {addKey: `Add ${provider.label} key`, signIn: 'Sign in', cancelSignIn: 'Cancel', check: 'Check again'};
    if (labels[state.action]) {
      const action = button('agent-button', labels[state.action], () => accountActions[state.action]());
      action.id = 'agent-account-action';
      action.dataset.action = state.action;
      action.dataset.focusKey = 'account-action';
      controls.append(action);
    } else if (state.ready) {
      const choose = button('agent-model-button', '', () => togglePicker(choose, {modelsOnly: true}));
      choose.id = 'agent-setup-model';
      choose.dataset.focusKey = 'setup-model';
      choose.setAttribute('aria-haspopup', 'menu');
      choose.setAttribute('aria-expanded', 'false');
      const name = modelName(selectedModel(), id) || 'Default';
      choose.setAttribute('aria-label', `Model: ${name}`);
      choose.title = selectedModel() || 'The default model';
      choose.append(element('span', 'agent-model-label', name), icon('chevron', 'agent-model-chevron'));
      controls.append(choose);
    }
    card.append(controls);
    return card;
  }

  // Where the provider traffic goes, in a few words, for the consent box.
  function destination() {
    const vendor = providerInfo()?.vendor ?? 'the provider';
    if (standInApplies()) return 'the local stand-in provider';
    if (authFor() === 'key') return vendor;
    if (view.provider === 'chatgpt') return `${vendor} under your ChatGPT plan`;
    return `${vendor} through the ${CLI_NAMES[view.provider]} signed in on this Mac`;
  }

  // The confirm step. Consent is the only confirmation, so the chosen level,
  // what leaves this Mac and, for Auto-approve and Full access, what changes
  // fit in the panel at the normal window size, above a button that names the
  // level. Native then checks the request and holds the level.
  function consentSurface() {
    const node = element('div', 'agent-center agent-consent');
    const top = element('div', 'agent-consent-head');
    top.append(icon('shield', 'agent-consent-icon'), element('h3', 'agent-center-title', 'Before you turn this on'));
    node.append(top, element('p', 'agent-consent-target', choiceLabel()));
    const group = element('fieldset', 'agent-levels');
    group.id = 'agent-permission-choice';
    group.append(element('legend', 'agent-levels-legend', 'Permission'));
    for (const level of PERMISSIONS) {
      const label = element('label', 'agent-level');
      label.dataset.level = level.id;
      const radio = element('input');
      radio.type = 'radio';
      radio.name = 'agent-permission';
      radio.value = level.id;
      radio.id = `agent-level-${level.id}`;
      radio.dataset.focusKey = `level:${level.id}`;
      radio.checked = view.permission === level.id;
      radio.setAttribute('aria-describedby', 'agent-consent-details');
      radio.addEventListener('change', () => {
        if (!radio.checked) return;
        view.permission = level.id;
        renderConsentDetails();
        // At a short window the box and the button come into view.
        accept.scrollIntoView?.({block: 'nearest'});
      });
      const words = element('span', 'agent-level-words');
      words.append(element('span', 'agent-level-name', level.label), element('span', 'agent-level-text', level.text));
      label.append(radio, words);
      group.append(label);
    }
    const details = element('div', 'agent-consent-details');
    details.id = 'agent-consent-details';
    const actions = element('div', 'agent-consent-actions');
    const cancel = button('agent-button', 'Cancel', () => { view.consenting = false; render(); focusDefault(); });
    cancel.dataset.focusKey = 'cancel';
    const accept = button('agent-button agent-button-primary', '', confirmConsent);
    accept.id = 'agent-consent-accept';
    accept.dataset.focusKey = 'accept';
    actions.append(cancel, accept);
    node.append(group, details, actions);
    // The box and the button follow the chosen level without rebuilding the
    // radios under the pointer.
    function renderConsentDetails() {
      const level = permissionInfo(view.permission);
      accept.textContent = `Turn on ${level.label}`;
      details.replaceChildren();
      details.dataset.level = level.id;
      if (level.id !== 'auto' && level.id !== 'full') {
        details.append(element('p', 'agent-consent-text', disclosureText(level.id)));
        return;
      }
      const warning = element('div', 'agent-warning');
      warning.id = 'agent-permission-warning';
      warning.setAttribute('role', 'note');
      if (level.id === 'auto') {
        warning.append(element('p', 'agent-warning-text', disclosureText('auto')),
          element('p', 'agent-warning-text agent-warning-strong', AUTO_WARNING));
      } else {
        warning.append(element('p', 'agent-warning-text',
          `Your question, pins and tool results go to ${destination()}, with captured content:`));
        const list = element('ul', 'agent-warning-list');
        for (const item of FULL_LEAVES) list.append(element('li', '', item));
        warning.append(list, element('p', 'agent-warning-text', FULL_SESSIONS));
      }
      const kept = view.provider === 'grok' && authFor() === 'subscription' ? ' Grok also keeps its own record in ~/.grok/sessions.' : '';
      warning.append(element('p', 'agent-warning-text agent-warning-quiet', `${STAYS_VISIBLE}${kept}`));
      details.append(warning);
    }
    renderConsentDetails();
    return node;
  }

  const SUGGESTIONS = ['Summarize this session', 'What scripts ran first?', 'Which hosts did it contact?', 'Explain the selected row'];
  // A suggestion fills the composer; the researcher still sends it.
  function useSuggestion(text) {
    input.value = text;
    input.dispatchEvent(new Event('input'));
    input.focus();
    input.setSelectionRange?.(text.length, text.length);
  }

  function emptySurface() {
    const node = welcome('agent-empty', 'agent', 'Ask about this session', 'Select a request, script or VM row to attach it. Pin what the model should read.');
    const list = element('div', 'agent-suggestions');
    for (const text of SUGGESTIONS) {
      const suggestion = button('agent-suggestion', text, () => useSuggestion(text));
      suggestion.dataset.focusKey = `suggest:${text}`;
      list.append(suggestion);
    }
    node.append(list);
    if (view.olderAvailable) {
      const older = button('agent-button agent-older-button', 'Show earlier rows', loadOlder);
      older.dataset.focusKey = 'older';
      node.append(older);
    }
    return node;
  }

  return {renderSurface};
}
