/* In-app agent dock. The native side owns provider calls, the Keychain, the
 * `reb-api mcp` child and the Claude and Grok CLIs; this file and its parts
 * own only the visible conversation. With a key or a ChatGPT subscription the
 * LangGraph graph runs here; with a Claude or Grok subscription the CLI's own
 * loop runs natively and sends the same rows.
 * Captured values and model output are inserted as text, never as markup. Nothing
 * here runs while the dock is closed: no timers, no polling, no listeners on
 * the workspace.
 * The parts, agent_panel_*.js, load before this file, which makes them from
 * its shared state (see Parts below). This file keeps the bridge to native,
 * the shared state and elements, the head, the composer, and opening and
 * closing the dock. */
(function () {
  'use strict';

  // The pure models (agent_panel_model.js) are made first, before the dock is
  // looked up, so they publish RebAgentModel for tools/check-agent-panel.mjs
  // even in a page without the dock.
  const model = createAgentPanelModel();
  const {PIN_BYTES, PIN_TOTAL_BYTES, utf8Bytes, formatBytes, clipUnits, clipPin, createTranscriptModel, PERMISSIONS, permissionRank, permissionInfo} = model;

  /* ---- View ---- */

  const dock = document.getElementById('agent-dock');
  const toggle = document.getElementById('agent-toggle');
  const workspace = document.getElementById('workspace');
  if (!dock || !toggle || !workspace) return;

  // Read at use so the native capability is never cached across a reload.
  // randomUUID needs a secure context; the offline reb:// page is not one.
  const rowId = prefix => `${prefix}-${crypto.randomUUID?.() ?? Math.random().toString(36).slice(2)}`;
  const nativeBridge = () => globalThis.webkit?.messageHandlers?.rebAgent ?? null;
  const call = (op, fields = {}) => {
    if (!listening) listen();
    return nativeBridge().postMessage({op, ...fields});
  };
  // Native's events come only as the answers to one request the page keeps
  // waiting (macos/NativePageOutbox.swift), in order with the replies: a
  // script native ran in the page would take the activation of a click it
  // landed in. The wait starts with the first request, as the events follow
  // the page's requests, and ends with the document or a refusal.
  // Names this document to native, which refuses a request from one it saw leave.
  const page = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
  let listening = false;
  async function listen() {
    listening = true;
    try {
      for (;;) {
        const answer = await nativeBridge().postMessage({op: 'events', page});
        if (!Array.isArray(answer?.events)) return;
        for (const event of answer.events) {
          try { globalThis.__rebAgentEvent(event); } catch (error) { reportError(error); }
        }
      }
    } catch {
      // Refused: the document is leaving or is not the application's.
    } finally {
      listening = false;
    }
  }
  const element = (tag, className, text) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const button = (className, text, onClick, label) => {
    const node = element('button', className, text);
    node.type = 'button';
    if (label) node.setAttribute('aria-label', label);
    node.addEventListener('click', onClick);
    return node;
  };

  const PROVIDERS = [['claude', 'Claude'], ['chatgpt', 'ChatGPT'], ['grok', 'Grok']];
  const view = {
    open: false, native: false, status: null, surfaceError: '', provider: 'claude', models: {}, model: {},
    auth: {claude: 'key', chatgpt: 'key', grok: 'subscription'}, subs: {}, checking: {}, signingIn: false,
    phase: 'off', running: false, sessionKey: null, consenting: false, permission: 'read-only', turning: false, follow: true,
    usage: null, olderBefore: null, olderAvailable: false, pins: [], selectionKey: '', copied: null, setupNotice: '',
  };
  const transcript = createTranscriptModel();
  const citeChecks = new Map();
  const heights = new Map();
  let framePending = false, frameTranscript = false, lastWindow = '', approvalFocus = null;
  // The mounted rows by id, with what each was drawn from (rowSignature).
  const mountedRows = new Map();
  // The running loop, which agent_panel_session.js makes when the agent turns
  // on (the provider bundle's LangGraph runtime, or agent_panel_loop.js's CLI
  // runtime with the same interface), and the graph's listener for the fetch
  // events native sends it.
  let runtime = null, fetchListener = null;
  // The choices native saved in an earlier app run (AgentPreferences), taken
  // once, from the first status, so they never undo a choice made since.
  let preferencesApplied = false;
  function applyPreferences(saved) {
    if (preferencesApplied || !saved) return;
    preferencesApplied = true;
    if (PROVIDERS.some(([id]) => id === saved.provider)) view.provider = saved.provider;
    for (const [id] of PROVIDERS) if (saved.auth?.[id] === 'key' || saved.auth?.[id] === 'subscription') view.auth[id] = saved.auth[id];
    if (permissionRank(saved.permission) >= 0) view.permission = saved.permission;
  }

  // Icons are fixed markup from this file. Captured and model text never
  // reaches innerHTML; it is always a text node.
  const ICONS = {
    agent: '<path d="M4 4h12v9H9l-4 3v-3H4zM7 8h6"/>',
    compose: '<path d="M9 4.5H5.5a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1V11"/><path d="m13.6 3.9 2.5 2.5-6 6H7.6V9.9z"/>',
    more: '<path d="M5 10h.01M10 10h.01M15 10h.01" stroke-width="2.6"/>',
    close: '<path d="m5.5 5.5 9 9M14.5 5.5l-9 9"/>',
    chevron: '<path d="m6.5 8 3.5 3.5L13.5 8"/>',
    caret: '<path d="m8 6 4 4-4 4"/>',
    send: '<path d="M10 15.5v-11M5.5 9 10 4.5 14.5 9"/>',
    stop: '<rect x="6" y="6" width="8" height="8" rx="1.5" fill="currentColor" stroke="none"/>',
    check: '<path d="m5 10.5 3.2 3.2L15 7"/>',
    error: '<circle cx="10" cy="10" r="6.5"/><path d="M10 6.8v3.8M10 13.3h.01"/>',
    denied: '<circle cx="10" cy="10" r="6.5"/><path d="m5.6 14.4 8.8-8.8"/>',
    shield: '<path d="M10 3.2 4.8 5.1v4.3c0 3.3 2.2 5.9 5.2 7.2 3-1.3 5.2-3.9 5.2-7.2V5.1z"/>',
  };
  function icon(name, extra = '') {
    const node = element('span', `agent-icon${extra ? ` ${extra}` : ''}`);
    node.setAttribute('aria-hidden', 'true');
    node.innerHTML = `<svg viewBox="0 0 20 20">${ICONS[name]}</svg>`;
    return node;
  }
  function iconButton(id, name, label, onClick) {
    const node = button('agent-icon-button', '', onClick, label);
    if (id) node.id = id;
    node.title = label;
    node.append(icon(name));
    return node;
  }

  dock.replaceChildren();
  // One quiet row: the title, what is running, and three icon buttons.
  const head = element('header', 'agent-head');
  const headTitle = element('h2', 'agent-title', 'Agent');
  const chip = element('span', 'agent-status');
  chip.id = 'agent-status';
  chip.setAttribute('role', 'status');
  const chipText = element('span', 'agent-status-text');
  chip.append(element('span', 'agent-status-dot'), chipText);
  // The running level, always in view while the agent is on.
  const badge = element('span', 'agent-permission');
  badge.id = 'agent-permission';
  badge.hidden = true;
  const newButton = iconButton('agent-new', 'compose', 'New conversation', () => restartConversation());
  const moreButton = iconButton('agent-more', 'more', 'More', () => toggleMenu());
  moreButton.setAttribute('aria-haspopup', 'menu');
  moreButton.setAttribute('aria-expanded', 'false');
  moreButton.setAttribute('aria-controls', 'agent-menu');
  const close = iconButton('agent-close', 'close', 'Close agent panel', () => setOpen(false));
  close.title = 'Close (⌘ / Ctrl + Shift + A)';
  head.append(headTitle, chip, badge, element('span', 'agent-spacer'), newButton, moreButton, close);

  const menu = element('div', 'agent-menu');
  menu.id = 'agent-menu';
  menu.hidden = true;
  menu.setAttribute('role', 'menu');
  menu.setAttribute('aria-label', 'Agent');
  const menuMeta = element('div', 'agent-menu-meta');
  menuMeta.setAttribute('role', 'presentation');
  const menuItem = (id, text, onClick) => {
    const node = button('agent-menu-item', text, onClick);
    node.id = id;
    node.tabIndex = -1;
    node.setAttribute('role', 'menuitem');
    return node;
  };
  const menuInfo = menuItem('agent-menu-info', 'What leaves this Mac', () => openSheet('info'));
  const menuModel = menuItem('agent-menu-model', 'Change provider or model', () => { closeMenu(false); openPicker(modelButton); });
  const menuClear = menuItem('agent-menu-clear', 'Clear transcript…', () => openSheet('clear'));
  // Lowering takes effect at once and keeps the conversation; raising goes
  // back through consent, as turning on does.
  const permissionSeparator = element('div', 'agent-menu-separator');
  permissionSeparator.setAttribute('role', 'separator');
  const menuLower = PERMISSIONS.slice(0, -1).map(level => {
    const node = menuItem(`agent-lower-${level.id}`, `Lower to ${level.label}`, () => { closeMenu(false); lowerPermission(level.id).then(() => focusDefault()); });
    node.dataset.level = level.id;
    return node;
  });
  const menuRaise = menuItem('agent-raise', 'Raise permission…', () => { closeMenu(false); raisePermission(); });
  const menuSeparator = element('div', 'agent-menu-separator');
  menuSeparator.setAttribute('role', 'separator');
  const menuOff = menuItem('agent-turn-off', 'Turn off', () => { closeMenu(false); turnOff().then(() => focusDefault()); });
  menuOff.classList.add('agent-menu-danger');
  menu.append(menuMeta, menuInfo, menuModel, menuClear, permissionSeparator, ...menuLower, menuRaise, menuSeparator, menuOff);

  // Info and the clear confirmation open here, over the top of the body.
  const sheet = element('div', 'agent-sheet');
  sheet.id = 'agent-sheet';
  sheet.hidden = true;
  sheet.tabIndex = -1;
  sheet.setAttribute('aria-labelledby', 'agent-sheet-title');

  const body = element('div', 'agent-body');
  const surface = element('div', 'agent-surface');
  surface.id = 'agent-surface';
  // Holds focus while the status loads, then hands it to the first real control.
  surface.tabIndex = -1;
  const log = element('div', 'agent-log');
  log.id = 'agent-log';
  log.tabIndex = 0;
  log.setAttribute('role', 'log');
  log.setAttribute('aria-label', 'Agent conversation');
  const spacerTop = element('div'), rowsHost = element('div', 'agent-rows'), spacerBottom = element('div');
  log.append(spacerTop, rowsHost, spacerBottom);
  body.append(surface, log);

  // One card: attached context, the question, and a bar with the model and Send.
  const composer = element('div', 'agent-composer');
  composer.id = 'agent-composer';
  const composerCard = element('div', 'agent-composer-card');
  const chips = element('div', 'agent-chips');
  chips.id = 'agent-chips';
  const input = element('textarea', 'agent-input');
  input.id = 'agent-input';
  input.rows = 1;
  input.placeholder = 'Ask about this session';
  input.setAttribute('aria-label', 'Message the agent');
  input.setAttribute('aria-describedby', 'agent-input-hint');
  const inputHint = element('span', '', 'Return sends. Shift+Return adds a line.');
  inputHint.id = 'agent-input-hint';
  inputHint.hidden = true;
  const bar = element('div', 'agent-composer-bar');
  const modelButton = button('agent-model-button', '', () => togglePicker(modelButton));
  modelButton.id = 'agent-model';
  modelButton.setAttribute('aria-haspopup', 'menu');
  modelButton.setAttribute('aria-expanded', 'false');
  modelButton.setAttribute('aria-controls', 'agent-picker');
  const modelLabel = element('span', 'agent-model-label');
  modelButton.append(modelLabel, icon('chevron', 'agent-model-chevron'));
  const send = button('agent-send-button', '', onSend, 'Send');
  send.id = 'agent-send';
  bar.append(modelButton, element('span', 'agent-spacer'), send);
  composerCard.append(chips, input, bar);
  composer.append(composerCard, inputHint);

  const picker = element('div', 'agent-picker');
  picker.id = 'agent-picker';
  picker.hidden = true;
  picker.setAttribute('role', 'menu');
  picker.setAttribute('aria-label', 'Provider and model');
  dock.append(head, menu, sheet, body, composer, picker);

  function bridgeFailure(error) {
    return String(error?.message ?? error ?? 'The agent could not complete that.').replace(/^Error:\s*/, '');
  }

  const focusedIn = node => { const active = document.activeElement; return Boolean(active && active !== document.body && node.contains(active)); };
  // Rebuilt regions find the control that had focus again by its key.
  function restoreFocus(container, key) {
    if (key === undefined || key === null) return false;
    const target = [...container.querySelectorAll('[data-focus-key]')].find(node => node.dataset.focusKey === key);
    target?.focus();
    return Boolean(target);
  }
  const focusKeyIn = node => (focusedIn(node) ? document.activeElement.dataset?.focusKey ?? '' : undefined);

  function dockState() {
    if (!view.native || view.status?.available === false) return 'unavailable';
    if (!view.status) return 'loading';
    if (view.consenting) return 'consent';
    if (view.turning) return 'starting';
    if (view.phase === 'off') return 'off';
    if (view.phase === 'stopped') return 'stopped';
    return view.running ? 'running' : 'ready';
  }

  function renderHead() {
    const state = dockState();
    dock.dataset.state = state;
    const usable = state !== 'unavailable' && state !== 'loading';
    chip.hidden = !usable;
    const tone = {starting: 'busy', running: 'busy', ready: 'ready', stopped: 'error'}[state] ?? 'off';
    chip.dataset.tone = tone;
    chipText.textContent = state === 'starting' ? 'Starting…' : state === 'stopped' ? 'Disconnected' : tone === 'off' ? 'Off' : choiceLabel();
    // The pulsing dot shows a running turn; the tooltip says it in words.
    chip.title = usable ? `${state === 'running' ? 'Working. ' : ''}${statusDetail()}` : '';
    const on = usable && view.phase !== 'off' && state !== 'starting';
    const level = permissionInfo(runningPermission());
    badge.hidden = !on;
    badge.dataset.level = level.id;
    badge.textContent = level.short;
    badge.title = `Permission: ${level.label}. ${level.text}${level.id === 'read-only' ? '' : ' Lower it from More.'}`;
    badge.setAttribute('aria-label', `Permission: ${level.label}`);
    // The titlebar toggle carries the running level as well, so it shows
    // while the dock is closed.
    const named = on ? `Agent, on at ${level.label}` : 'Agent';
    if (on) toggle.dataset.level = level.id; else delete toggle.dataset.level;
    toggle.setAttribute('aria-label', named);
    toggle.title = `${named} (⌘ / Ctrl + Shift + A)`;
    newButton.hidden = moreButton.hidden = !usable;
    newButton.disabled = view.phase === 'off' || view.running || view.turning || !transcript.rows().length;
  }

  function renderComposer() {
    const on = view.phase !== 'off';
    composer.hidden = !view.native || !view.status || view.status.available === false || view.consenting || !on;
    const label = choiceLabel();
    modelLabel.textContent = label;
    modelButton.setAttribute('aria-label', `Provider and model: ${label}`);
    modelButton.title = statusDetail();
    modelButton.disabled = view.turning;
    const mode = view.running ? 'stop' : 'send';
    if (send.dataset.mode !== mode) {
      send.dataset.mode = mode;
      send.replaceChildren(icon(mode));
      send.setAttribute('aria-label', view.running ? 'Stop' : 'Send');
      send.title = view.running ? 'Stop' : 'Send (Return)';
    }
    send.classList.toggle('agent-send-stop', view.running);
    send.disabled = !on || (!view.running && !input.value.trim());
    // A stopped tool server restarts on the next question.
    input.disabled = !on;
    renderChips();
  }

  function currentSelection() {
    try {
      const screen = investigationScreen();
      if (screen === 'sources') {
        const source = selectedSource();
        const identity = investigationArtifactIdentity(source);
        if (identity) return {key: `a:${identity.session}:${identity.artifact}`, label: sourceDisplayName(source), kind: 'script',
          identifiers: `session=${identity.session} artifact=${identity.artifact} byte_size=${identity.bytes} sha256=${identity.sha256}`};
      }
      if (screen === 'traffic' || screen === 'backtrace') {
        const request = state.requests.find(item => item.id === state.selectedRequestId);
        const identity = investigationRequestIdentity(request);
        if (identity) return {key: `r:${identity.session}:${identity.process}:${identity.sequence}`,
          label: `${request.method ?? 'Request'} ${request.path ?? ''}`.trim(), kind: 'request',
          identifiers: `session=${identity.session} process=${identity.process} sequence=${identity.sequence} request_id=${identity.request}`};
      }
    } catch { /* A screen without a selection has no chip. */ }
    return null;
  }

  let chipsKey = '';
  function renderChips() {
    const selection = currentSelection();
    view.selection = selection;
    const canPin = view.phase !== 'off' && view.phase !== 'stopped';
    const pinnable = Boolean(selection || pinnableText());
    // Workspace activity re-renders on every selection change; the chips are
    // rebuilt only when what they show changes, so focus stays on them.
    const key = JSON.stringify([selection, canPin, pinnable, view.pins.map(entry => [entry.label, entry.bytes, entry.truncated])]);
    if (key === chipsKey) return;
    chipsKey = key;
    const focusKey = focusKeyIn(chips);
    chips.replaceChildren();
    if (selection) {
      const chip = element('span', 'agent-chip');
      chip.title = selection.identifiers;
      chip.append(element('span', 'agent-chip-kind', selection.kind), element('span', 'agent-chip-label', selection.label || selection.key));
      chips.append(chip);
    }
    if (pinnable) {
      const pin = button('agent-pin', 'Pin', onPin, 'Pin the selection or excerpt into this turn');
      pin.id = 'agent-pin';
      pin.dataset.focusKey = 'pin';
      pin.disabled = !canPin;
      chips.append(pin);
    }
    view.pins.forEach((entry, index) => {
      const chip = element('span', 'agent-chip agent-chip-pinned');
      chip.append(element('span', 'agent-chip-kind', 'pinned'), element('span', 'agent-chip-label',
        `${entry.label} · ${formatBytes(entry.bytes)}${entry.truncated ? ' (cut)' : ''}`));
      chip.title = entry.truncated ? `First ${formatBytes(entry.bytes)} of ${formatBytes(entry.totalBytes)}; the rest is not sent.` : entry.label;
      const remove = button('agent-chip-remove', '', () => { view.pins.splice(view.pins.indexOf(entry), 1); renderComposer(); input.focus(); }, `Remove pin ${entry.label}`);
      remove.dataset.focusKey = `remove:${index}`;
      remove.append(icon('close'));
      chip.append(remove);
      chips.append(chip);
    });
    chips.hidden = !chips.childElementCount;
    restoreFocus(chips, focusKey);
  }

  function pinnableText() {
    const selected = getSelection?.();
    const text = selected?.toString().trim() ?? '';
    if (!text) return '';
    const anchor = selected.anchorNode?.nodeType === 1 ? selected.anchorNode : selected.anchorNode?.parentElement;
    return anchor?.closest?.('.main') ? text : '';
  }

  async function onPin() {
    const total = () => view.pins.reduce((sum, item) => sum + item.bytes, 0);
    let text = pinnableText(), label = view.selection?.label || 'Selection';
    if (text) label = `Selection in ${label}`;
    else {
      const source = view.selection?.kind === 'script' ? selectedSource() : null;
      if (!source?.artifact_id) { appendNotice('Select text in the workspace to pin it.'); return; }
      const response = await fetch(`/api/artifacts/${encodeURIComponent(source.artifact_id)}/content?limit=${PIN_BYTES}`, {cache: 'no-store'}).catch(() => null);
      if (!response?.ok) { appendNotice('That artifact could not be read for pinning.'); return; }
      text = new TextDecoder('utf-8', {fatal: false}).decode(await response.arrayBuffer());
      label = `First bytes of ${label}`;
    }
    const clipped = clipPin(text);
    const bytes = utf8Bytes(clipped.text);
    if (total() + bytes > PIN_TOTAL_BYTES) { appendNotice(`This turn already has ${formatBytes(total())} pinned. Remove a pin first.`); return; }
    view.pins.push({label: clipUnits(label, 120), text: clipped.text, bytes, totalBytes: clipped.totalBytes, truncated: clipped.truncated});
    renderComposer();
    input.focus();
  }

  // While the agent is off there is no conversation to add a row to: the
  // setup state shows the line instead, beside the provider it is about.
  function appendNotice(text, kind = 'info') {
    if (view.phase === 'off' && !runtime) {
      view.setupNotice = {text, kind};
      render();
      return;
    }
    transcript.add({id: rowId('n'), role: 'notice', text, kind});
    if (view.follow) log.scrollTop = 0;
    render();
    scheduleTranscript();
  }

  function scheduleRender() { if (!view.open || framePending) return; framePending = true; requestAnimationFrame(() => { framePending = false; render(); }); }
  function scheduleTranscript(force = false) {
    if (!view.open) return;
    frameTranscript = true;
    if (force) lastWindow = '';
    scheduleRender();
  }

  function render() {
    renderHead();
    renderMenu();
    renderSheet();
    renderSurface();
    renderComposer();
    renderPicker();
    if (frameTranscript) { frameTranscript = false; renderTranscript(); }
  }

  input.addEventListener('input', () => {
    input.style.height = 'auto';
    input.style.height = `${Math.min(input.scrollHeight, 168)}px`;
    send.disabled = view.phase === 'off' || (!view.running && !input.value.trim());
  });
  input.addEventListener('keydown', event => {
    // Return sends; while a turn runs it does nothing, so a stray Return never stops it.
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) { event.preventDefault(); if (!view.running) onSend(); }
  });

  function selectionContext() {
    return view.selection ? `kind=${view.selection.kind} ${view.selection.identifiers}` : '';
  }

  // Where focus goes when a state appears: the composer when on, otherwise the
  // next decision in the centered state.
  let autoFocused = null;
  function focusDefault() {
    if (!view.open) return;
    const turnOn = document.getElementById('agent-turn-on');
    const target = !composer.hidden && !input.disabled ? input
      : document.getElementById('agent-consent-accept')
      ?? (turnOn && !turnOn.disabled ? turnOn : null)
      ?? document.getElementById('agent-account-action')
      ?? surface.querySelector('[data-provider][aria-pressed="true"]')
      ?? surface.querySelector('button')
      ?? close;
    target.focus();
    autoFocused = target;
  }

  async function onSend() {
    if (view.running) { runtime?.cancel(); return; }
    const text = input.value.trim();
    if (!text || view.phase === 'off' || !runtime) return;
    const turnId = rowId('turn');
    const pins = view.pins.map(item => ({label: item.label, text: item.text, truncated: item.truncated, totalBytes: item.totalBytes}));
    const context = selectionContext();
    // A turn has no size cap of its own: what the model's context window
    // cannot take, the provider refuses, and its error ends the turn visibly.
    try {
      const pinRows = view.pins.map(item => ({label: item.label, bytes: item.bytes, truncated: item.truncated}));
      view.running = true;
      call('turn', {running: true}).catch(() => {});
      runtime.send({turnId, text, context, pins});
      persist({role: 'user', turnId, text, context, pins: pinRows});
      transcript.add({id: `u-${turnId}`, role: 'user', text, pins: pinRows});
      input.value = '';
      input.style.height = 'auto';
      view.pins = [];
      view.follow = true;
      view.usage = null;
      scheduleTranscript(true);
      render();
    } catch (error) {
      view.running = false;
      appendNotice(bridgeFailure(error), 'error');
    }
  }

  // WebKit keeps a nested grid's auto rows from the old width when only an
  // ancestor track changes, so a Sources toolbar that wraps after the dock (or
  // its divider) narrows it would overlap the code. Measured in the packaged app.
  const sourcesEditor = document.querySelector('.sources-editor');
  let sourcesEditorWidth = 0;
  const recomputeEditorRows = () => {
    if (!sourcesEditor) return;
    sourcesEditor.style.gridTemplateRows = '35px auto minmax(0, 1fr) 28px';
    void sourcesEditor.offsetHeight;
    sourcesEditor.style.removeProperty('grid-template-rows');
  };
  const editorWidthWatch = new ResizeObserver(entries => {
    const width = Math.round(entries.at(-1)?.contentRect.width ?? 0);
    if (!width || width === sourcesEditorWidth) return;
    sourcesEditorWidth = width;
    recomputeEditorRows();
  });

  // Listeners live only while the dock is open.
  const workspaceActivity = () => { if (!framePending) scheduleRender(); };
  // One right-side dock at a time: opening this one closes Cross-references
  // through its own toggle, and Cross-references opening closes this one.
  const xrefsToggle = document.getElementById('xrefs-toggle');
  const otherDock = new MutationObserver(() => { if (workspace.dataset.xrefsOpen === 'true') setOpen(false, {focus: false}); });
  function setOpen(open, {focus = true} = {}) {
    if (view.open === open) return;
    if (open && workspace.dataset.xrefsOpen === 'true') xrefsToggle?.click();
    view.open = open;
    dock.hidden = !open;
    if (open) workspace.dataset.agentDock = 'open'; else delete workspace.dataset.agentDock;
    toggle.setAttribute('aria-expanded', String(open));
    toggle.setAttribute('aria-pressed', String(open));
    if (open) {
      if (sourcesEditor) { sourcesEditorWidth = 0; editorWidthWatch.observe(sourcesEditor); }
      otherDock.observe(workspace, {attributes: true, attributeFilter: ['data-xrefs-open']});
      workspace.addEventListener('pointerup', workspaceActivity);
      workspace.addEventListener('keyup', workspaceActivity);
      document.addEventListener('selectionchange', workspaceActivity);
      view.native = Boolean(nativeBridge());
      if (view.native) { call('panel', {visible: true}).catch(() => {}); refreshStatus(); }
      frameTranscript = true;
      render();
      if (!composer.hidden && !input.disabled) input.focus(); else if (view.status) focusDefault(); else surface.focus();
    } else {
      closeMenu(false);
      closePicker(false);
      closeSheet(false);
      editorWidthWatch.disconnect();
      otherDock.disconnect();
      requestAnimationFrame(recomputeEditorRows);
      workspace.removeEventListener('pointerup', workspaceActivity);
      workspace.removeEventListener('keyup', workspaceActivity);
      document.removeEventListener('selectionchange', workspaceActivity);
      if (view.native) call('panel', {visible: false}).catch(() => {});
      if (focus) toggle.focus();
    }
    window.dispatchEvent(new Event('resize'));
  }

  /* ---- Parts ---- */

  // Parts of the dock, each a function of `ctx`, are made here in this order:
  // createAgentPanelChoices (agent_panel_choices.js),
  // createAgentPanelTranscript (agent_panel_transcript.js),
  // createAgentPanelTools (agent_panel_tools.js), createAgentPanelLoop
  // (agent_panel_loop.js), createAgentPanelSession (agent_panel_session.js),
  // createAgentPanelMenus (agent_panel_menus.js), and createAgentPanelSurface
  // (agent_panel_surface.js). `ctx` reads, and where a part assigns one
  // writes, this closure's variables, and holds the models, elements and
  // functions the parts call. Each part adds what later parts and this file
  // call; a part calls a later part's function through `ctx`, when it is
  // called. All of them are made before the first render.
  const ctx = {
    get lastWindow() { return lastWindow; }, set lastWindow(value) { lastWindow = value; },
    get approvalFocus() { return approvalFocus; }, set approvalFocus(value) { approvalFocus = value; },
    get runtime() { return runtime; }, set runtime(value) { runtime = value; },
    get fetchListener() { return fetchListener; }, set fetchListener(value) { fetchListener = value; },
    get autoFocused() { return autoFocused; },
    ...model, dock, rowId, call, element, button, view, transcript, citeChecks, heights, mountedRows, applyPreferences, icon, iconButton, moreButton,
    menu, menuMeta, menuModel, menuClear, permissionSeparator, menuLower, menuRaise, menuSeparator, menuOff, sheet, surface, log, spacerTop,
    rowsHost, spacerBottom, input, picker, bridgeFailure, restoreFocus, focusKeyIn, appendNotice, scheduleRender, scheduleTranscript, render,
    focusDefault
  };
  const {choiceLabel, statusDetail, runningPermission} = Object.assign(ctx, createAgentPanelChoices(ctx));
  const {renderTranscript} = Object.assign(ctx, createAgentPanelTranscript(ctx));
  Object.assign(ctx, createAgentPanelTools(ctx));
  const {persist} = Object.assign(ctx, createAgentPanelLoop(ctx));
  const {refreshStatus, restartConversation, lowerPermission, raisePermission, turnOff} = Object.assign(ctx, createAgentPanelSession(ctx));
  const {closeMenu, toggleMenu, renderMenu, openSheet, closeSheet, renderSheet, openPicker, closePicker, togglePicker,
    renderPicker} = Object.assign(ctx, createAgentPanelMenus(ctx));
  const {renderSurface} = Object.assign(ctx, createAgentPanelSurface(ctx));

  toggle.addEventListener('click', () => setOpen(!view.open));
  document.addEventListener('keydown', event => {
    if (!(event.metaKey || event.ctrlKey) || !event.shiftKey || event.altKey || event.repeat) return;
    if (event.code === 'KeyA') { event.preventDefault(); setOpen(!view.open); }
  });
  render();
})();
