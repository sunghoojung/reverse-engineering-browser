/* Researcher comments on Wasm functions and instructions: what Inspect, the
 * Graph and Readable show, and the editor that writes them. A comment is keyed
 * by the module's SHA-256, the function index and, for one instruction, its
 * byte offset in the module. It is interpretation, never evidence, and is
 * inserted only as text. Comments are read for the modules a view has asked
 * about, again whenever the annotation store says one of them changed (the
 * names poll, evidence_names.js). Contract: protocol/wasm-annotations-v1.md. */
(function () {
  'use strict';
  const ROUTE = '/api/wasm/annotations';
  const PAGE = 1000, COMMENT_BYTES = 4096, TIMEOUT_MS = 12000;
  // Comments are kept for the modules shown most recently; another is read again.
  const WATCHED_MODULES = 4;
  const encoder = new TextEncoder();
  const hash = value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
  const count = value => Number.isSafeInteger(value) && value >= 0;
  const names = () => globalThis.RebEvidenceNames?.controller?.() ?? null;
  const researcher = () => globalThis.RebWasmFunctionNames;
  const byteLength = text => encoder.encode(text).length;
  const hex = offset => `0x${offset.toString(16)}`;

  let fetcher = (...args) => fetch(...args);
  const listeners = new Set(), watched = [], modules = new Map();
  let writes = 0, syncing = null, queued = false, clock = 0;
  /** A number that grows, taken before a read starts: of two reads that name
   * one function, the one that started later is the newer. */
  const stamp = () => ++clock;

  async function request(url, options = {}) {
    const controller = new AbortController(), timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
    try {
      const response = await fetcher(url, {cache: 'no-store', signal: controller.signal, ...options});
      let value = null;
      try {value = await response.json();} catch {/* reported below */}
      if (!response.ok) throw Object.assign(new Error(typeof value?.error === 'string' ? value.error : `Local storage returned HTTP ${response.status}.`), {refused: saveRefusal(response, value) !== null});
      if (!value || typeof value !== 'object') throw new Error('The local service answered with an unreadable response.');
      return value;
    } catch (error) {
      if (error?.name === 'AbortError') throw new Error('The local service did not answer in time.');
      if (error instanceof TypeError) throw new Error('The local service is unreachable.');
      throw error;
    } finally {clearTimeout(timer);}
  }

  const empty = () => ({comment: '', instructions: new Map()});
  // One function's comments, from a store row or a read's `analyst_comments`.
  function commentsOf(value) {
    const result = empty();
    if (typeof value?.analyst_comment === 'string') result.comment = value.analyst_comment;
    for (const entry of Array.isArray(value?.instructions) ? value.instructions : []) {
      if (count(entry?.offset) && typeof entry.analyst_comment === 'string') result.instructions.set(entry.offset, entry.analyst_comment);
    }
    return result;
  }
  async function readPage(sha256, after, limit) {
    const page = await request(`${ROUTE}?sha256=${sha256}&filter=commented&limit=${limit}${after === null ? '' : `&after=${after}`}`);
    if (page.schema !== 'wasm-annotations-v1' || page.sha256 !== sha256 || !Array.isArray(page.rows) ||
        page.rows.some(row => !count(row?.function))) throw new Error('The Wasm comments response is malformed.');
    // A file that cannot be read says nothing about its comments.
    if (page.status === 'malformed') throw new Error('This module’s annotation file cannot be read. Nothing can be saved into it.');
    return page;
  }
  async function readModule(sha256) {
    const functions = new Map();
    for (let after = null; ;) {
      const page = await readPage(sha256, after, PAGE);
      for (const row of page.rows) functions.set(row.function, commentsOf(row));
      if (page.next_after === null) return functions;
      if (!count(page.next_after) || after !== null && page.next_after <= after) throw new Error('The Wasm comments response is malformed.');
      after = page.next_after;
    }
  }
  /** One function's comments as saved now, for the editor. */
  async function readFunction(sha256, functionIndex) {
    const page = await readPage(sha256, functionIndex ? functionIndex - 1 : null, 1);
    return commentsOf(page.rows.find(row => row.function === functionIndex));
  }

  const signature = functions => JSON.stringify([...functions ?? []].map(([index, value]) => [index, value.comment, [...value.instructions]]));
  function changed() {
    for (const listener of [...listeners]) {
      try {listener();} catch (error) {console.error(error);}
    }
  }
  async function readChanged() {
    let differs = false;
    for (const sha256 of [...watched]) {
      const state = names()?.wasmModule?.(sha256);
      // Before the first list, or while the file is damaged, nothing is replaced.
      if (!state || state.damaged) continue;
      const kept = modules.get(sha256);
      if (kept && state.version !== null && kept.version === state.version) continue;
      const before = writes, at = stamp();
      let functions;
      try {functions = state.version === 'none' ? new Map() : await readModule(sha256);} catch {continue;}
      // A comment saved or adopted here while this was read may be missing from it.
      if (writes !== before || !watched.includes(sha256)) continue;
      if (signature(kept?.functions) !== signature(functions) || !kept) differs = true;
      modules.set(sha256, {version: state.version, functions, at, newer: new Map()});
    }
    if (differs) changed();
  }
  /** Reads the watched modules the annotation store says have changed. */
  function sync() {
    if (syncing) {queued = true; return syncing;}
    syncing = readChanged().finally(() => {
      syncing = null;
      if (queued) {queued = false; sync();}
    });
    return syncing;
  }
  function watch(sha256) {
    if (!hash(sha256) || watched.at(-1) === sha256) return;
    const at = watched.indexOf(sha256);
    if (at >= 0) watched.splice(at, 1);
    watched.push(sha256);
    while (watched.length > WATCHED_MODULES) modules.delete(watched.shift());
    if (at < 0) queueMicrotask(sync);
  }

  /** The comments of one function: the store's once its module has been read,
   * else what the view's own read carried (`document`, an `analyst_comments`). */
  function commentsFor(sha256, functionIndex, document = null) {
    const module = modules.get(sha256);
    return module ? module.functions.get(functionIndex) ?? empty() : commentsOf(document);
  }
  const loaded = sha256 => modules.has(sha256);
  /** Takes the comments a view's own fresh read carried (`document`, an
   * `analyst_comments`, null when it had none), read since `at` (stamp). They
   * are newer than the module's until the next poll sees the change. */
  function adopt(sha256, functionIndex, document, at) {
    const module = modules.get(sha256);
    if (!module || at <= (module.newer.get(functionIndex) ?? module.at)) return;
    const found = commentsOf(document), kept = module.functions.get(functionIndex) ?? empty();
    if (signature([[0, found]]) === signature([[0, kept]])) return;
    // A read with none may be of a file that cannot be read, and a long list is
    // cut: the module is read again before anything is taken away.
    module.version = null;
    if (!document || document.omitted_instructions) {sync(); return;}
    writes++;
    module.functions.set(functionIndex, found);
    module.newer.set(functionIndex, at);
    changed();
  }
  function keep(target, text) {
    writes++;
    const module = modules.get(target.sha256);
    if (!module) return;
    const value = module.functions.get(target.function) ?? empty();
    const next = {comment: value.comment, instructions: new Map(value.instructions)};
    if (target.offset === null) next.comment = text;
    else if (text) next.instructions.set(target.offset, text);
    else next.instructions.delete(target.offset);
    module.functions.set(target.function, next);
    module.newer.set(target.function, stamp());
    module.version = null;
    changed();
  }

  /** Writes one comment. `expected` is what the writer last read there. */
  async function save(target, text, expected) {
    const entry = {function: target.function, ...(target.offset === null ? {} : {offset: target.offset}), comment: text, expected_comment: expected || null};
    let receipt;
    try {
      receipt = await request(`${ROUTE}/actions`, {method: 'POST', headers: {'Content-Type': 'application/json'},
        body: JSON.stringify({action: 'set_wasm_annotations', sha256: target.sha256, entries: [entry]})});
      if (receipt.schema !== 'wasm-annotation-result-v1' || receipt.sha256 !== target.sha256 ||
          receipt.saved + receipt.unchanged + receipt.conflicts + receipt.refused !== 1) throw new Error('The save receipt is malformed.');
    } catch (error) {
      return {ok: false, message: error.refused ? `Not saved. ${error.message}`
        : `The save could not be confirmed. ${error.message} Press Save again; a comment already saved is not written twice.`};
    }
    const left = receipt.not_saved?.[0];
    if (receipt.refused) return {ok: false, message: `Not saved. ${left?.reason ?? 'The store refused this comment.'}`};
    if (receipt.conflicts) {
      // A current text too long for the receipt is left out of it.
      const current = left?.current_omitted ? null : left?.analyst_comment ?? '';
      if (current !== null) keep(target, current);
      return {ok: false, conflict: true, current};
    }
    keep(target, text);
    return {ok: true};
  }
  // The store trims and reads CRLF as a line feed; compare as it will keep it.
  const normalize = text => String(text).replace(/\r\n?/g, '\n').trim();

  const element = (tag, className, text) => {const node = document.createElement(tag); if (className) node.className = className; if (text !== undefined) node.textContent = text; return node;};
  const button = (className, text) => {const node = element('button', className, text); node.type = 'button'; return node;};
  // Unsaved text by target, so closing the editor never loses what was typed.
  const drafts = new Map();
  const keyOf = target => `${target.sha256}:${target.function}:${target.offset ?? ''}`;
  let editor = null;

  /** Opens the editor on a function's comment, or with `offset` on one
   * instruction's (`scope: 'function'` starts on the function's). */
  function open({sha256, function: functionIndex, offset = null, scope = null, restore = null}) {
    if (!hash(sha256) || !count(functionIndex) || editor) return false;
    watch(sha256);
    const invoker = document.activeElement;
    const dialog = element('dialog', 'wasm-comment-dialog');
    const form = element('form'); form.noValidate = true;
    const title = element('h2', 'wasm-dialog-title'); title.id = 'wasm-comment-title';
    dialog.setAttribute('aria-labelledby', title.id);
    const name = researcher()?.nameOf(sha256, functionIndex);
    title.textContent = `Comment · func ${functionIndex}${name ? ` · ${name}` : ''}`;
    const scopes = element('div', 'wasm-comment-scopes'); scopes.setAttribute('role', 'group'); scopes.setAttribute('aria-label', 'What the comment is on');
    const onFunction = button('wasm-comment-scope', 'Function');
    const onInstruction = button('wasm-comment-scope', offset === null ? '' : `Instruction ${hex(offset)}`);
    scopes.append(onFunction, onInstruction);
    scopes.hidden = offset === null;
    const input = element('textarea', 'wasm-comment-input'); input.rows = 7; input.spellcheck = true;
    const size = element('span', 'wasm-comment-size');
    const hint = element('p', 'wasm-dialog-hint', 'Every connected agent reads comments: cite an artifact or request ID, never a captured value. Ctrl or ⌘ Enter saves, Esc closes, empty clears.');
    const status = element('p', 'wasm-dialog-status'); status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite');
    const saved = element('pre', 'wasm-comment-saved'); saved.hidden = true; saved.tabIndex = 0; saved.setAttribute('aria-label', 'Comment saved now');
    const actions = element('div', 'wasm-dialog-actions');
    const revert = button('secondary-button', 'Discard my text'); revert.hidden = true;
    const cancel = button('secondary-button', 'Cancel');
    const submit = element('button', 'primary-button', 'Save'); submit.type = 'submit';
    actions.append(size, revert, cancel, submit);
    form.append(title, scopes, input, status, saved, hint, actions);
    dialog.append(form);

    let target = null, base = null, busy = false, owner = 0;
    const say = (message, kind = 'error') => {status.textContent = message; status.dataset.kind = kind; status.hidden = !message;};
    const measure = () => {
      const bytes = byteLength(normalize(input.value));
      size.textContent = `${bytes.toLocaleString('en-US')} / ${COMMENT_BYTES.toLocaleString('en-US')} bytes`;
      size.dataset.over = String(bytes > COMMENT_BYTES);
    };
    const dirty = () => base !== null ? normalize(input.value) !== base : Boolean(normalize(input.value));
    const stash = () => {
      if (!target) return;
      if (dirty()) drafts.set(keyOf(target), input.value); else drafts.delete(keyOf(target));
    };
    const current = () => target.offset === null ? 'comment' : 'instruction comment';
    async function read() {
      const mine = ++owner, at = target;
      const value = await readFunction(at.sha256, at.function);
      if (mine !== owner) return null;
      return at.offset === null ? value.comment : value.instructions.get(at.offset) ?? '';
    }
    async function show(next) {
      stash();
      target = next; base = null; saved.hidden = true;
      onFunction.setAttribute('aria-pressed', String(target.offset === null));
      onInstruction.setAttribute('aria-pressed', String(target.offset !== null));
      input.setAttribute('aria-label', target.offset === null ? `Comment on func ${functionIndex}` : `Comment on the instruction at ${hex(target.offset)}`);
      const draft = drafts.get(keyOf(target));
      input.value = draft ?? ''; input.readOnly = true; submit.disabled = true; revert.hidden = true; measure();
      say(`Reading the saved ${current()}…`, 'pending');
      try {
        const value = await read();
        if (value === null) return;
        base = value;
        if (draft === undefined) input.value = value;
        say(draft === undefined || normalize(draft) === value ? '' : 'This is your unsaved text from before.', 'pending');
        revert.hidden = draft === undefined || normalize(draft) === value;
      } catch (error) {
        say(`The saved ${current()} could not be read. ${error.message} Save tries again.`);
      }
      input.readOnly = false; submit.disabled = false; measure();
      input.focus();
    }
    const close = () => {
      if (busy) return;
      owner++; stash(); editor = null;
      if (dialog.open && typeof dialog.close === 'function') dialog.close();
      dialog.remove();
      const back = restore?.() ?? invoker;
      if (back?.isConnected && back !== document.body) back.focus?.({preventScroll: true});
    };
    async function submitText() {
      if (busy || submit.disabled) return;
      const text = normalize(input.value);
      if (byteLength(text) > COMMENT_BYTES) {say(`A comment holds at most ${COMMENT_BYTES.toLocaleString('en-US')} bytes. Shorten it; nothing was saved.`); return;}
      busy = true; input.readOnly = true; submit.disabled = cancel.disabled = revert.disabled = true; say('Saving…', 'pending');
      let result;
      try {
        if (base === null) {
          // The first read failed: what is saved there is not yet known.
          const value = await read();
          base = value;
          result = value && value !== text ? {ok: false, conflict: true, current: value} : null;
        }
        result ??= await save(target, text, base);
        if (result.conflict && result.current === null) result.current = await read();
      } catch (error) {
        result = {ok: false, message: `Not saved. ${error.message}`};
      }
      busy = false; input.readOnly = false; submit.disabled = cancel.disabled = revert.disabled = false;
      if (result.ok) {drafts.delete(keyOf(target)); base = text; input.value = text; close(); return;}
      if (result.conflict) {
        base = result.current;
        say(base ? 'Someone else changed this comment. Yours was not saved; theirs is below. Save again to replace it.'
          : 'Someone else cleared this comment. Yours was not saved. Save again to keep it.');
        saved.textContent = base; saved.hidden = !base; revert.hidden = false;
      } else say(result.message);
      input.focus();
    }
    onFunction.addEventListener('click', () => {if (!busy && target.offset !== null) show({sha256, function: functionIndex, offset: null});});
    onInstruction.addEventListener('click', () => {if (!busy && target.offset === null) show({sha256, function: functionIndex, offset});});
    input.addEventListener('input', measure);
    revert.addEventListener('click', () => {drafts.delete(keyOf(target)); input.value = base ?? ''; saved.hidden = true; revert.hidden = true; say(''); measure(); input.focus();});
    cancel.addEventListener('click', close);
    form.addEventListener('submit', event => {event.preventDefault(); submitText();});
    dialog.addEventListener('keydown', event => {
      if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {event.preventDefault(); submitText();}
      else if (event.key === 'Escape') {event.preventDefault(); close();}
      event.stopPropagation();
    });
    // Escape while a save is in flight keeps the editor and its text.
    dialog.addEventListener('cancel', event => {event.preventDefault(); close();});
    dialog.addEventListener('close', () => {if (editor?.dialog === dialog && !busy) close();});
    document.body.append(dialog);
    editor = {dialog, close};
    if (typeof dialog.showModal === 'function') dialog.showModal(); else dialog.setAttribute('open', '');
    show({sha256, function: functionIndex, offset: offset !== null && scope !== 'function' ? offset : null});
    return true;
  }

  function subscribe(listener) {listeners.add(listener); return () => listeners.delete(listener);}

  // `;` comments what is under the cursor, as in a disassembler. It names the
  // same function F2 would (wasm_function_names.js).
  if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
    document.addEventListener('keydown', event => {
      if (event.key !== ';' || event.altKey || event.ctrlKey || event.metaKey || event.repeat || event.defaultPrevented) return;
      if (event.target?.closest?.('input, textarea, select, [contenteditable="true"], dialog')) return;
      try {if (document.querySelector('dialog:modal')) return;} catch {/* An offline DOM has no modal dialogs. */}
      const target = researcher()?.commentTarget?.(event.target);
      if (target && open(target)) event.preventDefault();
    });
  }

  globalThis.RebWasmComments = Object.freeze({watch, sync, subscribe, commentsFor, loaded, stamp, adopt, open, save,
    configure: options => {fetcher = options.fetcher ?? fetcher;}});
}());
