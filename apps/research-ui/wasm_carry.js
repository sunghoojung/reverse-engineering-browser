/* Carry annotations: copies a module's researcher names and comments to
 * another build over the functions the module comparison matched
 * (`carry_wasm_annotations`, protocol/wasm-annotations-v1.md). The dry run is
 * shown first, and nothing is written until the person confirms it. Names from
 * captured modules are inserted only as text. */
(function () {
  'use strict';
  const ROUTE = '/api/wasm/annotations/actions', TIMEOUT_MS = 120000, LISTED = 200;
  const KINDS = [['names', 'name', 'names'], ['comments', 'function comment', 'function comments'], ['instruction_comments', 'instruction comment', 'instruction comments']];
  const REASONS = {weak_match: 'matched only by call graph or structure', ambiguous: 'several functions match equally', not_compared: 'the comparison stopped at a limit',
    no_match: 'no matching function', already_named: 'already named there', already_commented: 'already commented there',
    instructions_differ: 'the body changed', not_an_instruction: 'the offset starts no instruction', limit: 'a store limit'};
  const number = value => Number(value).toLocaleString('en-US');
  const amount = value => Number.isSafeInteger(value) && value >= 0;
  const totalOf = copied => KINDS.reduce((sum, [key]) => sum + copied[key], 0);
  const listOf = copied => KINDS.map(([key, one, many]) => `${number(copied[key])} ${copied[key] === 1 ? one : many}`).join(', ');
  const element = (tag, className, text) => {const node = document.createElement(tag); if (className) node.className = className; if (text !== undefined) node.textContent = text; return node;};
  const button = (className, text) => {const node = element('button', className, text); node.type = 'button'; return node;};

  async function carry(from, to, dryRun, signal) {
    let response, value = null;
    try {
      response = await fetch(ROUTE, {method: 'POST', cache: 'no-store', signal, headers: {'Content-Type': 'application/json'},
        body: JSON.stringify({action: 'carry_wasm_annotations', artifact_id: from, compare_artifact_id: to, dry_run: dryRun})});
      value = await response.json();
    } catch (error) {
      if (!response) throw new Error(error?.name === 'AbortError' ? 'The local service did not answer in time.' : 'The local service is unreachable.');
    }
    if (!response.ok) throw Object.assign(new Error(typeof value?.error === 'string' ? value.error : `Local storage returned HTTP ${response.status}.`), {refused: saveRefusal(response, value) !== null});
    if (value?.schema !== 'wasm-annotation-carry-v1' || value.artifact_id !== from || value.compare_artifact_id !== to || value.dry_run !== dryRun ||
        !KINDS.every(([key]) => amount(value.copied?.[key])) || !amount(value.already_the_same) || !amount(value.annotated_functions) ||
        !value.skipped || !Array.isArray(value.skipped_functions)) throw new Error('The carry result is malformed.');
    return value;
  }

  // What a report says, as elements: what moves, what stays and why.
  function describe(report) {
    const nodes = [];
    const lead = !report.annotated_functions ? 'The source module has no names or comments.'
      : totalOf(report.copied) ? `${report.dry_run ? 'Would copy' : 'Copied'} ${listOf(report.copied)}.`
        : report.dry_run ? 'There is nothing to copy.' : 'Nothing was copied.';
    nodes.push(element('p', 'wasm-carry-lead', lead));
    if (report.already_the_same) nodes.push(element('p', '', `${number(report.already_the_same)} already the same there.`));
    if (report.comparison === 'partial') nodes.push(element('p', 'wasm-carry-warning', 'The comparison stopped at a limit, so some matches may be missing.'));
    if (report.names_document) nodes.push(element('p', 'wasm-carry-warning', 'Names saved by an earlier version could not be read and may be missing.'));
    const reasons = Object.entries(report.skipped);
    if (reasons.length) {
      const list = element('ul', 'wasm-carry-reasons');
      list.append(...reasons.map(([reason, value]) => element('li', '', `${number(value)} left behind: ${REASONS[reason] ?? reason}`)));
      nodes.push(list);
    }
    if (report.skipped_functions.length) {
      const details = element('details', 'wasm-carry-skipped');
      const omitted = report.skipped_functions_omitted ? `, ${number(report.skipped_functions_omitted)} more not listed` : '';
      details.append(element('summary', '', `Functions left behind (${number(Math.min(LISTED, report.skipped_functions.length))}${omitted})`));
      const list = element('ul');
      list.append(...report.skipped_functions.slice(0, LISTED).map(entry => element('li', '',
        `func ${entry.function}${amount(entry.compare_function) ? ` → func ${entry.compare_function}` : ''}: ${Object.keys(entry.reasons ?? {}).map(reason => REASONS[reason] ?? reason).join(', ')}`)));
      details.append(list);
      nodes.push(details);
    }
    return nodes;
  }

  let open = false;
  /** `from` and `to` are {artifact_id, sha256, name}. */
  globalThis.openWasmCarry = function openWasmCarry({from, to, restore = null}) {
    if (open) return false;
    open = true;
    const invoker = document.activeElement;
    let pair = {from, to}, preview = null, abort = null, owner = 0, writing = false;
    const dialog = element('dialog', 'wasm-carry-dialog');
    const title = element('h2', 'wasm-dialog-title', 'Carry names and comments'); title.id = 'wasm-carry-title';
    dialog.setAttribute('aria-labelledby', title.id);
    const direction = element('div', 'wasm-carry-direction');
    const sides = element('p', 'wasm-carry-sides');
    const swap = button('secondary-button wasm-carry-swap', 'Swap direction');
    direction.append(sides, swap);
    const hint = element('p', 'wasm-dialog-hint', 'Functions matched by the same bytes, normalized bytes or an import, export or name-section name. A match is a hypothesis. Nothing the other module already has is replaced.');
    const report = element('div', 'wasm-carry-report'); report.tabIndex = 0; report.setAttribute('aria-label', 'Carry result');
    const status = element('p', 'wasm-dialog-status'); status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite');
    const actions = element('div', 'wasm-dialog-actions');
    const again = button('secondary-button', 'Preview again'); again.hidden = true;
    const cancel = button('secondary-button', 'Cancel');
    const confirm = button('primary-button', 'Copy'); confirm.disabled = true;
    actions.append(again, cancel, confirm);
    dialog.append(title, direction, hint, status, report, actions);
    const say = (message, kind = 'error') => {status.textContent = message; status.dataset.kind = kind; status.hidden = !message;};
    const label = side => `#${side.artifact_id}${side.name ? ` ${side.name}` : ''}${side.sha256 ? ` · ${side.sha256.slice(0, 8)}` : ''}`;

    async function run(dryRun) {
      const mine = ++owner;
      abort?.abort(); abort = new AbortController();
      const timer = setTimeout(() => abort.abort(), TIMEOUT_MS);
      try {return {mine, value: await carry(pair.from.artifact_id, pair.to.artifact_id, dryRun, abort.signal)};}
      catch (error) {return {mine, error};}
      finally {clearTimeout(timer);}
    }
    async function look() {
      sides.textContent = `From ${label(pair.from)} to ${label(pair.to)}`;
      preview = null; confirm.hidden = false; confirm.disabled = true; confirm.textContent = 'Copy'; again.hidden = true; cancel.textContent = 'Cancel';
      report.replaceChildren(); say('Previewing. Nothing is written yet…', 'pending');
      const {mine, value, error} = await run(true);
      if (mine !== owner) return;
      if (error) {say(`The preview failed. ${error.message.replace(/\.$/, '')}. Nothing was written.`); again.hidden = false; return;}
      preview = value;
      report.replaceChildren(...describe(value));
      say('Preview only. Nothing has been written.', 'pending');
      const total = totalOf(value.copied);
      confirm.disabled = !total;
      confirm.textContent = total ? `Copy ${number(total)} to #${pair.to.artifact_id}` : 'Nothing to copy';
    }
    async function write() {
      if (!preview || writing) return;
      writing = true; confirm.disabled = swap.disabled = cancel.disabled = true; say('Copying…', 'pending');
      const {value, error} = await run(false);
      writing = false; swap.disabled = cancel.disabled = false; preview = null;
      // Whatever happened, show the store as it is now.
      Promise.resolve(globalThis.RebEvidenceNames?.controller?.()?.poll?.()).then(() => globalThis.RebWasmComments?.sync());
      if (error) {
        say(error.refused ? `Not copied. ${error.message}`
          : `The copy could not be confirmed. ${error.message} Preview again to see what is left; a carry never replaces an entry.`);
        again.hidden = false; cancel.textContent = 'Close';
      } else {
        report.replaceChildren(...describe(value));
        say('Done.', 'ok');
        confirm.hidden = true; cancel.textContent = 'Close';
      }
      cancel.focus();
    }
    const close = () => {
      if (writing) return;
      owner++; abort?.abort(); open = false;
      if (dialog.open && typeof dialog.close === 'function') dialog.close();
      dialog.remove();
      const back = restore?.() ?? invoker;
      if (back?.isConnected && back !== document.body) back.focus?.({preventScroll: true});
    };
    swap.addEventListener('click', () => {pair = {from: pair.to, to: pair.from}; look();});
    again.addEventListener('click', () => look());
    confirm.addEventListener('click', write);
    cancel.addEventListener('click', close);
    dialog.addEventListener('keydown', event => {if (event.key === 'Escape') {event.preventDefault(); close();} event.stopPropagation();});
    dialog.addEventListener('cancel', event => {event.preventDefault(); close();});
    dialog.addEventListener('close', () => {if (open && !writing && dialog.isConnected) close();});
    document.body.append(dialog);
    if (typeof dialog.showModal === 'function') dialog.showModal(); else dialog.setAttribute('open', '');
    // Never the button that writes.
    cancel.focus();
    look();
    return true;
  };
}());
