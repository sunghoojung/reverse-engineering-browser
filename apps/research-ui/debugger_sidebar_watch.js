/* The Watch rules section, a part of the Sources debugger sidebar
 * (debugger_sidebar.js): the armed and kept rule sets as text, and the form
 * that arms them through the Console's live connection (native_console.js). */

function debuggerRulesText(rules) {
  const rows = [];
  const requests = Array.isArray(rules?.requests) ? rules.requests : [];
  rows.push(['Requests', requests.length ? requests.map(rule => `${rule.method ?? 'any method'} · URL contains “${rule.url_contains}”`) : ['off']]);
  rows.push(['Listeners', Array.isArray(rules?.events) && rules.events.length ? [rules.events.join(', ')] : ['off']]);
  rows.push(['Timers', [rules?.timers ? 'scheduled and fired' : 'off']]);
  rows.push(['CSP violations', [rules?.csp ? 'on' : 'off']]);
  rows.push(['Exceptions', [{uncaught: 'uncaught and unhandled rejections', all: 'caught and uncaught'}[rules?.exceptions] ?? 'off']]);
  const dom = Array.isArray(rules?.dom) ? rules.dom : [];
  rows.push(['DOM mutations', dom.length ? dom.map((node, index) => `element ${index + 1} (handle ${node.handle}): ${['attributes', 'subtree', 'removal'].filter(field => node[field]).join(', ') || 'nothing'}`) : ['off']]);
  return rows;
}

// The rules that are on, one row each, then one row naming those that are
// off, so an armed set reads at a glance. A kept scope holds no DOM rules.
function debuggerRulesList(rules, {dom = true} = {}) {
  const list = debuggerNode('dl', 'debugger-rules');
  const off = [];
  for (const [label, values] of debuggerRulesText(rules)) {
    if (!dom && label === 'DOM mutations') continue;
    if (values.length === 1 && values[0] === 'off') { off.push(label); continue; }
    list.append(debuggerNode('dt', '', label));
    for (const value of values) list.append(debuggerNode('dd', '', value));
  }
  if (off.length) list.append(debuggerNode('dt', 'debugger-off', 'Off'), debuggerNode('dd', 'debugger-off', off.join(', ')));
  return list;
}

function debuggerParseRules(form, carried) {
  const encoder = new TextEncoder();
  const requests = [];
  for (const line of form.requests.value.split('\n').map(text => text.trim()).filter(Boolean)) {
    const match = /^([A-Z]{1,16})\s+(.+)$/.exec(line);
    const rule = match ? {method: match[1], url_contains: match[2]} : {url_contains: line};
    const bytes = encoder.encode(rule.url_contains).length;
    if (bytes < 1 || bytes > 256) return {error: 'Each request rule is 1 to 256 bytes of URL text, after an optional uppercase method.'};
    requests.push(rule);
  }
  if (requests.length > 32) return {error: 'At most 32 request rules.'};
  const events = [...new Set(form.events.value.split(/[\s,]+/).filter(Boolean))];
  if (events.length > 64 || events.some(name => name.length > 27 || !/^[!-~]+$/.test(name))) {
    return {error: 'At most 64 event types, each 1 to 27 printable ASCII characters.'};
  }
  const rules = {requests, events, timers: form.timers.checked, csp: form.csp.checked, exceptions: form.exceptions.value, dom: carried};
  if (!requests.length && !events.length && !rules.timers && !rules.csp && rules.exceptions === 'off' && !carried.length) {
    return {error: 'Add at least one rule, or use Clear rules to disarm.'};
  }
  return {rules};
}

// Watch rules: what the renderer confirmed, and arming through the Console's
// own live connection to the document the researcher selected and confirmed.
// There is one form, drawn for one Console document; it is drawn again when
// the Console holds another, and it sends nothing if that changed since.
function debuggerWatchSection() {
  // The last outcome names its document, so it outlives a form drawn again.
  // An arm or clear outcome lasts only while the state read after it agrees.
  let form = null, outcome = null;
  // `after` is the count of reads begun when the outcome came; only a read
  // begun later can confirm or end it.
  const say = (text, kind = 'notice', target = null, after = 0) => { outcome = {text, kind, target, after}; };
  const sameDocument = (left, right) => Boolean(left && right) && left.session_id === right.session_id && left.target_id === right.target_id;
  function build(view, live) {
    const element = debuggerNode('form', 'debugger-watch-form');
    element.noValidate = true;
    element.dataset.target = live.target_id;
    // The label and a short hint share one line above the control.
    const field = (label, control, hint) => {
      const wrap = debuggerNode('label', 'debugger-field');
      const head = debuggerNode('span', 'debugger-field-head');
      head.append(debuggerNode('span', 'debugger-field-label', label));
      if (hint) head.append(debuggerNode('span', 'debugger-field-hint', hint));
      wrap.append(head, control);
      return wrap;
    };
    const requests = debuggerNode('textarea', 'debugger-input');
    requests.rows = 2; requests.maxLength = 8800; requests.spellcheck = false; requests.placeholder = 'POST /api/login';
    const events = debuggerNode('input', 'debugger-input');
    events.type = 'text'; events.maxLength = 1860; events.spellcheck = false; events.autocomplete = 'off'; events.placeholder = 'click, submit';
    const check = text => { const label = debuggerNode('label', 'debugger-check'); const box = debuggerNode('input'); box.type = 'checkbox'; label.append(box, debuggerNode('span', '', text)); return {label, box}; };
    const timers = check('Timers'), csp = check('CSP violations');
    const exceptions = debuggerNode('select', 'debugger-select');
    for (const [value, text] of [['off', 'Off'], ['uncaught', 'Uncaught'], ['all', 'Caught and uncaught']]) {
      const option = debuggerNode('option', '', text); option.value = value; exceptions.append(option);
    }
    const exceptionsField = debuggerNode('label', 'debugger-check debugger-exceptions');
    exceptionsField.append(debuggerNode('span', '', 'Exceptions'), exceptions);
    const switches = debuggerNode('div', 'debugger-watch-switches');
    switches.append(timers.label, csp.label, exceptionsField);
    const dom = debuggerNode('p', 'debugger-note');
    // Keeping hands the rules to the browser, which arms every later document
    // of this document's exact origin and frame kind before its own scripts.
    const keep = debuggerNode('label', 'debugger-keep');
    const keepBox = debuggerNode('input');
    keepBox.type = 'checkbox';
    const keepText = debuggerNode('span', 'debugger-keep-text');
    keep.append(keepBox, keepText, debuggerNode('span', 'debugger-field-hint',
      'Armed before their own scripts, in any tab, until Clear rules or a Console Stop. DOM rules stay here.'));
    // What a rule cannot see, said where it is armed: a wait for it would time
    // out with nothing missing (protocol/native-debugger-observation-v1.md).
    const limits = debuggerNode('p', 'debugger-note debugger-watch-limits',
      'Main thread of armed documents only, never workers or other documents. Navigation clears these rules; kept rules arm later documents from their first script, not ones already open.');
    const arm = debuggerNode('button', 'secondary-button debugger-arm');
    arm.type = 'submit';
    const actions = debuggerNode('div', 'debugger-watch-actions');
    const output = debuggerNode('p', 'debugger-note debugger-watch-result');
    output.setAttribute('role', 'status');
    const own = {element, document: {session_id: live.session_id, target_id: live.target_id, label: live.label ?? ''},
      requests, events, timers: timers.box, csp: csp.box, exceptions, dom, keep: keepBox, keepText, arm, output, sending: false, draftFor: null};
    own.clear = debuggerButton('Clear rules', 'secondary-button', () => send(view, own, null));
    own.clear.title = 'Disarms this document\'s rules and forgets any kept ones.';
    actions.append(arm, own.clear);
    element.append(field('Requests', requests, 'one per line, method optional'),
      field('Listeners', events, 'event types, comma-separated'), switches, dom, keep, limits, actions, output);
    element.addEventListener('submit', event => { event.preventDefault(); send(view, own, 'arm'); });
    return own;
  }
  function fill(own, rules, kept) {
    own.keep.checked = Boolean(kept);
    own.requests.value = (rules?.requests ?? []).map(rule => rule.method ? `${rule.method} ${rule.url_contains}` : rule.url_contains).join('\n');
    own.events.value = (rules?.events ?? []).join(', ');
    own.timers.checked = Boolean(rules?.timers);
    own.csp.checked = Boolean(rules?.csp);
    own.exceptions.value = ['uncaught', 'all'].includes(rules?.exceptions) ? rules.exceptions : 'off';
  }
  // Rules come from the form that was submitted, and go only to the document
  // that form names, which must still be the Console's live document.
  async function send(view, own, action) {
    if (own.sending) return;
    const live = view.hooks.consoleLive?.() ?? null;
    if (!sameDocument(live, own.document)) {
      say(live
        ? `Not sent: the Console now holds document ${live.target_id}, not document ${own.document.target_id} this form was drawn for. Nothing was armed.`
        : `Not sent: the Console is no longer connected to document ${own.document.target_id}. Nothing was armed.`);
      view.repaint();
      return;
    }
    const armed = view.document?.watch?.armed;
    const carried = sameDocument(armed, live) && Array.isArray(armed.rules?.dom) ? armed.rules.dom : [];
    let rules = null;
    if (action === 'arm') {
      const parsed = debuggerParseRules(own, carried);
      if (parsed.error) { say(parsed.error); view.repaint(); return; }
      rules = parsed.rules;
    }
    const keep = action === 'arm' && own.keep.checked;
    own.sending = true;
    say(action === 'arm' ? `Arming on document ${live.target_id}…` : `Clearing the rules of document ${live.target_id}…`);
    view.repaint();
    try {
      const reply = await view.hooks.watch(rules, keep);
      // The browser names what it keeps; an older one leaves kept out.
      const kept = !keep ? '' : reply?.kept
        ? ` Kept for every later ${reply.kept.origin} ${reply.kept.frame === 'top' ? 'top-frame' : 'child-frame'} document.`
        : reply && 'kept' in reply ? ' Nothing is kept: only DOM rules were armed.' : ' This browser does not keep rules for later documents; nothing is kept.';
      // Only the page's own error is a refused set. Every other end leaves what
      // was armed, or says nothing of it.
      if (!reply) say(`No confirmed answer from document ${live.target_id}. The rules may have changed; nothing was retried.`);
      else if (!['ok', 'error'].includes(reply.status)) say(`Not confirmed by document ${live.target_id}: ${debuggerSentence(reply.text || reply.status)} Nothing was retried.`);
      else if (reply.status === 'error') say(`Refused by document ${live.target_id}: ${reply.text || reply.status}. A refused set leaves nothing armed.`);
      else if (action === 'arm') say(`Armed on document ${live.target_id}. The renderer confirmed the set below.${kept}`, 'armed', live.target_id, view.readsStarted());
      else say(`Cleared on document ${live.target_id}. Nothing is kept for later documents.`, 'cleared', live.target_id, view.readsStarted());
    } catch (error) {
      say(`Not confirmed by document ${live.target_id}: ${error?.message ?? error}. Nothing was retried.`);
    } finally {
      own.sending = false;
      // A read of the confirmed set starts now; the outcome shows meanwhile.
      view.readAfterAction();
      view.repaint();
    }
  }
  function drop() {
    form?.element.remove();
    form = null;
  }
  return {
    id: 'watch-rules', title: 'Watch rules', order: 20,
    summary: view => view.document?.watch?.state ?? '',
    render(body, view) {
      const unread = debuggerUnread(view);
      if (unread) { drop(); body.replaceChildren(unread); return; }
      let armedBox = body.querySelector(':scope > .debugger-watch-state');
      if (!armedBox) { drop(); armedBox = debuggerNode('div', 'debugger-watch-state'); body.replaceChildren(armedBox); }
      const watch = view.document.watch, armed = watch.state === 'armed' ? watch.armed : null;
      const kept = watch.state === 'busy' ? null : watch.kept ?? null;
      // A read that started after the outcome and disagrees with it ends it:
      // "Armed on document 22" never stands above "No rules armed".
      if (outcome && view.readSerial > outcome.after && view.status === 'ready' && watch.state !== 'busy') {
        const armedThere = armed?.target_id === outcome.target;
        if ((outcome.kind === 'armed' && !armedThere) || (outcome.kind === 'cleared' && armedThere)) outcome = null;
      }
      // Until a read begun after the outcome answers, and while the Console
      // holds the session, the set below is not the one the outcome names.
      const pending = Boolean(outcome) && !(view.readSerial > outcome.after);
      const text = outcome?.kind === 'armed' && (pending || watch.state === 'busy')
        ? `Armed on document ${outcome.target}. Reading the set the renderer confirmed…`
        : outcome?.kind === 'cleared' && pending ? `Cleared on document ${outcome.target}. Reading the set that is left…` : outcome?.text ?? '';
      const live = view.hooks.consoleLive?.() ?? null;
      const nodes = [];
      // A heading line for each armed set: what holds it, then what it cannot see.
      const heading = (title, limit, detail) => {
        const line = debuggerNode('p', 'debugger-watch-head');
        line.append(debuggerNode('strong', '', title), ' ', debuggerNode('span', 'debugger-watch-limit', limit));
        line.title = detail;
        return line;
      };
      // Nobody knows what the last watch or unwatch did, so nothing below may
      // read as "off", and Clear rules is how to know.
      const unknown = watch.state === 'unknown';
      if (unknown) nodes.push(debuggerNote('A watch command ended without an answer, so rules may be armed on the Console document. Arm or clear them to know.', 'warning'));
      if (watch.state === 'busy') nodes.push(debuggerNote('A Console action holds the session; reading the armed set again shortly.', 'warning'));
      else if (!armed && !kept && !unknown) {
        // One line and, without a live connection, the way to get one.
        const empty = debuggerNode('div', 'debugger-empty-row');
        empty.append(debuggerNode('span', 'debugger-empty-text', 'No rules armed'));
        if (!live && view.hooks.canOpenConsole?.()) {
          const open = debuggerButton('Open Console', 'secondary-button debugger-open-console', () => view.hooks.openConsole());
          open.title = 'Rules arm through the Console\'s live connection: choose Live capture there, select a document, confirm, then Connect.';
          empty.append(open);
        }
        nodes.push(empty);
      } else {
        if (armed) {
          nodes.push(heading(`Armed on Console document ${armed.target_id}`, kept?.target_id === armed.target_id ? 'main thread only · kept' : 'main thread only · navigation clears',
            `Console session ${armed.session_id}. Only its main thread is observed. Navigation, a new capture, Clear rules or a Console Stop disarms them.`));
          const thread = view.thread;
          if (thread?.kind === 'document' && thread.target_id !== armed.target_id) nodes.push(debuggerNote(`Selected document ${thread.target_id} has no rules; they are on document ${armed.target_id}.`, 'warning'));
          nodes.push(debuggerRulesList(armed.rules));
        } else if (!unknown) {
          nodes.push(debuggerNote('No Console document holds rules of its own now.'));
        }
        if (kept) {
          const frame = kept.frame === 'top' ? 'top-frame' : 'child-frame';
          nodes.push(heading(`Kept for every later ${kept.origin} ${frame} document`, `from document ${kept.target_id}`,
            'Each one is armed before its own scripts run, in any tab; documents already open are not. Clear rules or a Console Stop forgets it.'));
          // The kept rules are the armed set without DOM rules; list them only
          // when no armed set above shows them.
          if (!armed || armed.target_id !== kept.target_id) nodes.push(debuggerRulesList(kept.rules, {dom: false}));
        }
        if (!live && view.hooks.canOpenConsole?.()) {
          const open = debuggerButton('Open Console to change', 'debugger-link debugger-open-console', () => view.hooks.openConsole());
          open.title = 'Rules change through the Console\'s live connection to the document.';
          nodes.push(open);
        }
      }
      if (!live) {
        drop();
        if (text) nodes.push(debuggerNote(text, 'warning'));
        debuggerReplace(armedBox, nodes);
        return;
      }
      debuggerReplace(armedBox, nodes);
      // The Console holds another document: that document gets a form of its own.
      if (form && (!sameDocument(form.document, live) || !body.contains(form.element))) drop();
      if (!form) { form = build(view, live); body.append(form.element); }
      const same = sameDocument(armed, live);
      const keptHere = same && kept?.target_id === armed.target_id;
      const key = JSON.stringify(same ? [armed.rules, keptHere] : null);
      // A draft being typed is never overwritten by a poll.
      const focused = document.activeElement;
      if (form.draftFor !== key && !(focused && form.element.contains(focused))) { fill(form, same ? armed.rules : null, keptHere); form.draftFor = key; }
      // The browser keeps the origin and frame kind of the document itself.
      const listed = view.document.threads?.frames?.find(frame => String(frame.target_id) === String(live.target_id));
      const keptOrigin = listed?.origin ? `${listed.origin} ${listed.frame === 'top' ? 'top-frame' : 'child-frame'}` : 'same-origin, same-kind';
      const keepText = `Keep for every later ${keptOrigin} document`;
      if (form.keepText.textContent !== keepText) form.keepText.textContent = keepText;
      form.keep.disabled = form.sending;
      const carried = same && Array.isArray(armed.rules?.dom) ? armed.rules.dom.length : 0;
      form.dom.textContent = carried
        ? `Keeps the ${carried} DOM ${carried === 1 ? 'rule' : 'rules'} the Console armed here.`
        : 'DOM rules come from the Console\'s watch command.';
      form.arm.textContent = form.sending ? 'Working…' : `Arm on document ${form.document.target_id}`;
      form.arm.title = `Arms these rules on Console document ${form.document.target_id}${form.document.label ? ` (${form.document.label})` : ''} through the live Console connection, replacing the whole set; a refused set leaves nothing armed. Nothing pauses and no value is read.`;
      form.arm.disabled = form.sending;
      // Clear also forgets the kept scope, even after its document navigated.
      form.clear.disabled = form.sending || !(same || kept || unknown);
      if (form.output.textContent !== text) form.output.textContent = text;
      form.output.hidden = !text;
    },
    release() { drop(); }
  };
}
