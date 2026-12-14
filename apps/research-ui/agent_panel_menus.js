/* The agent dock's menus and popovers, a part of the dock (agent_panel.js
 * makes it with createAgentPanelMenus): the More menu with its permission
 * changes, the Info and Clear sheets, and the provider and model picker.
 * Arrow keys move, Escape closes and Tab leaves, and a pointer listener
 * exists only while one is open. `ctx` is the dock's shared state (see
 * agent_panel.js). This file loads before agent_panel.js. */
function createAgentPanelMenus(ctx) {
  'use strict';
  const {dock, element, button, view, icon, iconButton, moreButton, menu, menuMeta, menuModel, menuClear, permissionSeparator, menuLower, menuRaise,
    menuSeparator, menuOff, sheet, picker, restoreFocus, focusKeyIn, render, focusDefault, PERMISSIONS, permissionRank, permissionInfo, providerInfo,
    authFor, loopFor, modelKey, modesOf, CLI_NAMES, subscriptionOf, standInApplies, credential, credentialBadge, modelName, modelsFor, activeChoice,
    count, statusDetail, runningPermission, disclosureText, badgeNode, setChoice, signOut, removeKey, restartConversation, switchTo} = ctx;

  /* ---- Menus and popovers. Arrow keys move, Escape closes, Tab leaves. ---- */

  const menuItems = container => [...container.querySelectorAll('[role^="menuitem"]')].filter(node => !node.hidden && !node.disabled);
  function menuKeys(container, close) {
    container.addEventListener('keydown', event => {
      const items = menuItems(container);
      const at = items.indexOf(document.activeElement);
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        const step = event.key === 'ArrowDown' ? 1 : -1;
        items[at < 0 ? (step > 0 ? 0 : items.length - 1) : (at + step + items.length) % items.length]?.focus();
      } else if (event.key === 'Home' || event.key === 'End') {
        event.preventDefault();
        items[event.key === 'Home' ? 0 : items.length - 1]?.focus();
      } else if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        close(true);
      } else if (event.key === 'Tab') close(true);
    });
  }

  let outsideWatched = false;
  function onOutside(event) {
    const target = event.target;
    if (!menu.hidden && !menu.contains(target) && !moreButton.contains(target)) closeMenu(false);
    if (!picker.hidden && !picker.contains(target) && !pickerAnchor?.contains(target)) closePicker(false);
    if (sheetKind && !sheet.contains(target) && !menu.contains(target) && !moreButton.contains(target)) closeSheet(false);
  }
  // A pointer listener exists only while something is open.
  function watchOutside() {
    const want = view.open && (!menu.hidden || !picker.hidden || Boolean(sheetKind));
    if (want === outsideWatched) return;
    outsideWatched = want;
    document[want ? 'addEventListener' : 'removeEventListener']('pointerdown', onOutside, true);
  }

  function openMenu() {
    closePicker(false);
    closeSheet(false);
    menu.hidden = false;
    moreButton.setAttribute('aria-expanded', 'true');
    renderMenu();
    menuItems(menu)[0]?.focus();
    watchOutside();
  }
  function closeMenu(focus = true) {
    if (menu.hidden) return;
    menu.hidden = true;
    moreButton.setAttribute('aria-expanded', 'false');
    if (focus) moreButton.focus();
    watchOutside();
  }
  const toggleMenu = () => (menu.hidden ? openMenu() : closeMenu());
  menuKeys(menu, closeMenu);

  function renderMenu() {
    if (menu.hidden) return;
    const on = view.phase !== 'off';
    menuMeta.textContent = statusDetail();
    menuModel.hidden = menuClear.hidden = menuOff.hidden = menuSeparator.hidden = !on;
    menuModel.disabled = menuClear.disabled = view.running || view.turning;
    const current = permissionRank(runningPermission());
    for (const node of menuLower) node.hidden = !on || permissionRank(node.dataset.level) >= current;
    menuRaise.hidden = !on || current === PERMISSIONS.length - 1;
    menuRaise.disabled = view.running || view.turning;
    permissionSeparator.hidden = !on;
    menuOff.disabled = view.turning;
  }

  let sheetKind = null, sheetKey = '';
  function openSheet(kind) {
    closeMenu(false);
    closePicker(false);
    sheetKind = kind;
    sheetKey = '';
    sheet.hidden = false;
    sheet.setAttribute('role', kind === 'clear' ? 'alertdialog' : 'dialog');
    renderSheet();
    (sheet.querySelector('[data-autofocus]') ?? sheet).focus();
    watchOutside();
  }
  function closeSheet(focus = true) {
    if (!sheetKind) return;
    sheetKind = null;
    sheetKey = '';
    sheet.hidden = true;
    sheet.replaceChildren();
    if (focus) moreButton.focus();
    watchOutside();
  }
  sheet.addEventListener('keydown', event => {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    closeSheet();
  });

  function renderSheet() {
    if (!sheetKind) return;
    const key = JSON.stringify([sheetKind, view.provider, view.auth, view.phase, view.permission, view.status?.providers, view.status?.engine, view.subs, view.usage, view.running, view.turning]);
    if (key === sheetKey) return;
    sheetKey = key;
    const focusKey = focusKeyIn(sheet);
    sheet.replaceChildren(...(sheetKind === 'clear' ? clearSheet() : infoSheet()));
    restoreFocus(sheet, focusKey);
  }

  function sheetHead(title) {
    const top = element('div', 'agent-sheet-head');
    const heading = element('h3', 'agent-sheet-title', title);
    heading.id = 'agent-sheet-title';
    const shut = iconButton('', 'close', 'Close', () => closeSheet());
    shut.dataset.focusKey = 'close';
    shut.dataset.autofocus = 'true';
    top.append(heading, shut);
    return top;
  }

  function infoSheet() {
    const row = (key, value) => {
      const line = element('div', 'agent-sheet-row');
      line.append(element('span', 'agent-sheet-key', key), element('span', 'agent-sheet-value', value));
      return line;
    };
    const provider = providerInfo();
    const auth = authFor();
    const rows = element('div', 'agent-sheet-rows');
    rows.append(row('Provider', standInApplies() ? `${provider?.label ?? ''}, local stand-in` : provider?.vendor ?? 'Unknown'));
    if (auth === 'key') rows.append(row('Key', provider?.hasKey ? 'Stored in Keychain' : 'Not set'));
    else if (view.provider === 'chatgpt') rows.append(row('Account', subscriptionOf('chatgpt').signedIn ? 'ChatGPT token in Keychain' : 'Not signed in'));
    else rows.append(row('Account', `Your ${CLI_NAMES[view.provider]} login, kept by the CLI`));
    rows.append(row('Loop', loopFor() === 'cli' ? `The ${CLI_NAMES[view.provider]}'s own loop` : 'LangGraph in this window'));
    const level = permissionInfo(runningPermission());
    rows.append(row('Permission', `${level.label}. ${level.text}`));
    if (view.phase !== 'off') rows.append(row('Listed', count(view.status?.engine?.tools?.length ?? 0, 'tool')));
    if (view.usage) rows.append(row('Last turn', `${count(view.usage.input, 'token')} in, ${count(view.usage.output, 'token')} out`));
    rows.append(row('Transcript', 'Local, user-only, not part of the evidence'));
    const nodes = [sheetHead('What leaves this Mac'), element('p', 'agent-sheet-text', disclosureText(level.id)), rows];
    const actions = element('div', 'agent-sheet-actions');
    if (auth === 'key' && provider?.hasKey && !standInApplies()) {
      const remove = button('agent-button', `Remove ${provider.label} key`, removeKey);
      remove.dataset.focusKey = 'remove-key';
      actions.append(remove);
    }
    if (auth === 'subscription' && view.provider === 'chatgpt' && subscriptionOf('chatgpt').signedIn && !subscriptionOf('chatgpt').standIn) {
      const out = button('agent-button', 'Sign out of ChatGPT', signOut);
      out.dataset.focusKey = 'sign-out';
      actions.append(out);
    }
    if (actions.childElementCount) nodes.push(actions);
    return nodes;
  }

  function clearSheet() {
    const actions = element('div', 'agent-sheet-actions');
    const cancel = button('agent-button', 'Cancel', () => closeSheet());
    cancel.dataset.focusKey = 'cancel';
    const confirm = button('agent-button agent-button-danger', 'Clear transcript', async () => {
      closeSheet(false);
      await restartConversation({clear: true});
      focusDefault();
    });
    confirm.id = 'agent-clear-confirm';
    confirm.disabled = view.running || view.turning;
    actions.append(cancel, confirm);
    const nodes = [sheetHead('Clear this transcript?'),
      element('p', 'agent-sheet-text', 'This deletes the local record of this session\'s conversation and starts a new one. The model starts fresh; the evidence is not changed.'), actions];
    nodes[0].querySelector('button').removeAttribute('data-autofocus');
    cancel.dataset.autofocus = 'true';
    return nodes;
  }

  /* ---- Provider and model picker ---- */

  let pickerAnchor = null, pickerKey = '', pickerModelsOnly = false;
  function openPicker(anchor, {modelsOnly = false} = {}) {
    if (!view.status?.providers?.length || !anchor) return;
    closeMenu(false);
    closeSheet(false);
    pickerAnchor = anchor;
    pickerModelsOnly = modelsOnly;
    pickerKey = '';
    picker.hidden = false;
    anchor.setAttribute('aria-expanded', 'true');
    renderPicker();
    (picker.querySelector('[data-model][aria-checked="true"]') ?? picker.querySelector('[aria-checked="true"]') ?? menuItems(picker)[0])?.focus();
    watchOutside();
  }
  function closePicker(focus = true) {
    if (picker.hidden) return;
    picker.hidden = true;
    pickerKey = '';
    const anchor = pickerAnchor;
    pickerAnchor = null;
    anchor?.setAttribute('aria-expanded', 'false');
    if (focus) { if (anchor?.isConnected) anchor.focus(); else focusDefault(); }
    watchOutside();
  }
  const togglePicker = (anchor, options) => (picker.hidden ? openPicker(anchor, options) : closePicker());
  menuKeys(picker, closePicker);

  // On: the current choice is checked, and any other one turns the agent
  // off and asks again, as switching it off by hand does.
  const isCurrent = (id, mode) => { const choice = activeChoice(); return choice.provider === id && choice.auth === mode; };

  function pickerItem(className, checked, onPick) {
    const node = element('button', `agent-picker-item ${className}`);
    node.type = 'button';
    node.tabIndex = -1;
    node.setAttribute('role', 'menuitemradio');
    node.setAttribute('aria-checked', String(checked));
    node.append(icon('check', 'agent-picker-check'));
    node.addEventListener('click', onPick);
    return node;
  }

  function renderPicker() {
    if (picker.hidden) return;
    const on = view.phase !== 'off';
    const key = JSON.stringify([pickerModelsOnly, on, activeChoice(), view.status?.providers, view.subs, view.checking, view.models, view.model, view.signingIn, view.running]);
    if (key !== pickerKey) {
      pickerKey = key;
      const focusKey = focusKeyIn(picker);
      picker.replaceChildren();
      if (on) {
        const note = element('p', 'agent-picker-note', 'Choosing another turns the agent off and asks again.');
        note.setAttribute('role', 'presentation');
        picker.append(note);
      }
      const choice = activeChoice();
      for (const provider of view.status?.providers ?? []) {
        if (pickerModelsOnly && provider.id !== choice.provider) continue;
        const group = element('div', 'agent-picker-group');
        group.setAttribute('role', 'group');
        group.setAttribute('aria-label', provider.label);
        const heading = element('div', 'agent-picker-heading', provider.label);
        heading.setAttribute('role', 'presentation');
        group.append(heading);
        for (const mode of modesOf(provider)) {
          if (pickerModelsOnly && mode !== choice.auth) continue;
          const current = isCurrent(provider.id, mode);
          if (!pickerModelsOnly) {
            const item = pickerItem('agent-picker-mode', current, () => pickMode(provider.id, mode));
            item.dataset.pick = `${provider.id}:${mode}`;
            item.dataset.focusKey = `pick:${provider.id}:${mode}`;
            item.disabled = on && view.running;
            item.append(element('span', 'agent-picker-label', mode === 'key' ? 'API key' : 'Subscription'), badgeNode(credentialBadge(provider.id, mode)));
            group.append(item);
          }
          if (!current || !credential(provider.id, mode).ready) continue;
          for (const model of modelsFor(provider.id, mode)) {
            const item = pickerItem('agent-picker-model', model === choice.model, () => pickModel(model));
            item.dataset.model = model;
            item.dataset.focusKey = `model:${model}`;
            item.disabled = on && view.running;
            const name = modelName(model, provider.id);
            item.append(element('span', 'agent-picker-label', name || 'Default model'), element('span', 'agent-picker-id', model));
            group.append(item);
          }
        }
        picker.append(group);
      }
      restoreFocus(picker, focusKey);
    }
    positionPicker();
  }

  // Inside the dock, on whichever side of its button has more room.
  function positionPicker() {
    if (picker.hidden || !pickerAnchor?.isConnected) return;
    const host = dock.getBoundingClientRect(), anchor = pickerAnchor.getBoundingClientRect();
    const margin = 8, width = Math.min(300, host.width - 2 * margin);
    picker.style.width = `${width}px`;
    picker.style.left = `${Math.max(margin, Math.min(anchor.left - host.left, host.width - width - margin))}px`;
    const above = anchor.top - host.top - margin - 6, below = host.bottom - anchor.bottom - margin - 6;
    if (above > below) {
      picker.style.top = '';
      picker.style.bottom = `${host.bottom - anchor.top + 6}px`;
      picker.style.maxHeight = `${Math.max(120, above)}px`;
    } else {
      picker.style.bottom = '';
      picker.style.top = `${anchor.bottom - host.top + 6}px`;
      picker.style.maxHeight = `${Math.max(120, below)}px`;
    }
  }

  function pickMode(id, mode) {
    if (view.phase !== 'off') { if (!isCurrent(id, mode)) switchTo(id, mode); return; }
    setChoice(id, mode);
  }

  function pickModel(model) {
    if (view.phase !== 'off') {
      const choice = activeChoice();
      if (model === choice.model) closePicker();
      else switchTo(choice.provider, choice.auth, model);
      return;
    }
    view.model[modelKey()] = model;
    closePicker();
    render();
  }

  return {closeMenu, toggleMenu, renderMenu, openSheet, closeSheet, renderSheet, openPicker, closePicker, togglePicker, renderPicker};
}
