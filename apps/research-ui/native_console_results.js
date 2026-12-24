// The native Console's result rows, a part of the Console (native_console.js
// makes it with createNativeConsoleResults where these functions stood):
// boundary rows, command results and the values in them, expanded one page
// of properties at a time, page messages, and the text runs and source
// locations they hold. `ctx` is the Console's shared state (see
// native_console.js). This file loads before native_console.js, which makes
// the part as it loads.
function createNativeConsoleResults(ctx) {
  const {controls, types, levels, numberId, transcript, notice, runtime, appendCommandColors, saveSnippet} = ctx;
  function changedRow(row) { transcript.changed(row); }
  function boundary(text) {
    transcript.add({text, build: () => { const row = document.createElement('div'); row.className = 'native-console-boundary'; row.textContent = text; return row; }});
  }
  function button(label, action) {
    const control = document.createElement('button'); control.type = 'button'; control.textContent = label;
    control.addEventListener('click', async event => {
      try { await action(event); }
      catch (error) { notice(`${error.message}. The action was not retried.`, true); }
    }); return control;
  }
  // WebKit measures a word, text with no break opportunity in it, as one
  // width, and past a few thousand characters that width loses precision:
  // the lines of a 1 MiB message held a character too many or too few, and
  // its last line ran past the wrap width. A word of more than 4096 code
  // units, without a space, tab or line break, goes in as runs of at most
  // that many, each ending on a grapheme boundary and the next after a <wbr>.
  // The <wbr> keeps WebKit from laying out the runs as one word, which takes
  // seconds, and the word breaks anywhere, so each line stays full up to the
  // wrap width. Copy, Find and textContent see one text. Absent text is
  // empty, as it is for textContent.
  const textRun = 4096, graphemes = new Intl.Segmenter(undefined, {granularity: 'grapheme'});
  function textRuns(text) {
    if (text.length <= textRun) return text ? [text] : [];
    const nodes = [];
    let segments = null, plain = 0;
    for (let at = 0, first = 0; at <= text.length; ++at) {
      const code = at < text.length ? text.charCodeAt(at) : 32;
      if (code !== 32 && code !== 9 && code !== 10 && code !== 12 && code !== 13) continue;
      if (at - first > textRun) {
        segments ??= graphemes.segment(text);
        const start = segments.containing(first).index, word = document.createElement('span');
        word.className = 'native-console-word';
        for (let from = start; from < at;) {
          let next = Math.min(from + textRun, at);
          if (next < at) { const cluster = segments.containing(next); next = cluster.index > from ? cluster.index : cluster.index + cluster.segment.length; }
          if (from > start) word.append(document.createElement('wbr'));
          word.append(text.slice(from, next)); from = next;
        }
        if (start > plain) nodes.push(text.slice(plain, start));
        nodes.push(word); plain = at;
      }
      first = at + 1;
    }
    if (plain < text.length) nodes.push(text.slice(plain));
    return nodes;
  }
  function appendText(node, value) { node.append(...textRuns(value == null ? '' : String(value))); return node; }
  // A command or function source is colored over its first 8192 characters,
  // as the composer colors it. A long word in a colored token or in the
  // plain rest goes in as runs.
  const coloredCode = 8192;
  function appendCode(container, value) {
    const source = value == null ? '' : String(value), colored = source.length <= coloredCode ? source.length : graphemes.segment(source).containing(coloredCode).index;
    const code = document.createDocumentFragment(); appendCommandColors(code, source.slice(0, colored));
    for (const node of [...code.childNodes]) {
      if (node.nodeType === 3) container.append(...textRuns(node.data));
      else { if (node.textContent.length > textRun) node.replaceChildren(...textRuns(node.textContent)); container.append(node); }
    }
    return appendText(container, source.slice(colored));
  }
  const locationText = value => value && typeof value.url === 'string' && Number.isInteger(value.line) && value.line >= 1 ? `${value.url || 'console'}:${value.line}:${value.column || 1}` : '';
  function location(container, value) {
    if (!locationText(value)) return;
    const control = button(locationText(value), () => {
      const live = ctx.documentSource === 'live_capture';
      const detail = {url: value.url, line: value.line, unavailable: false, live};
      document.dispatchEvent(new CustomEvent('reb-console-location', {detail}));
      if (detail.unavailable) notice(live ? `No source for ${value.url} in this evidence workspace.` : `No source for ${value.url} in this evidence workspace. The console runs in a separate disposable browser.`);
    });
    control.className = 'native-console-location'; control.title = ctx.documentSource === 'live_capture' ? 'Search captured sources by URL; this document is from the live capture' : 'Search captured sources by URL; this disposable browser is a separate context'; control.setAttribute('aria-label', `Search captured sources by URL: ${value.url}, line ${value.line}`); container.append(control);
  }
  async function copy(text) {
    try { await navigator.clipboard.writeText(text); notice('Copied to clipboard.'); }
    catch { notice('Clipboard unavailable. Select the result and use Copy.', true); }
  }
  async function copyValue(value, scope) {
    if (value?.handle && value.type === 'object') {
      const page = await runtime({operation: 'inspect', handle: value.handle, offset: 0}, scope.target, false, scope.session, scope.generation);
      if (page?.status === 'ok') { await copy(JSON.stringify({preview: value.text, properties: page.properties, more: page.more}, null, 2)); return; }
    }
    await copy(value?.text || '');
  }
  function checkValue(value) {
    if (!value || !types.includes(value.type) || typeof value.text !== 'string' || value.handle != null && !numberId(value.handle)) throw new TypeError('Malformed runtime value');
  }
  // Text that held lone surrogates, which UTF-8 cannot carry, says so.
  function loneNote(container, count) {
    if (!(count > 0)) return;
    const note = document.createElement('span'); note.className = 'native-console-note';
    note.textContent = ` (${countText(count, 'lone surrogate')} shown as U+FFFD)`; container.append(note);
  }
  // Each level expands only when opened, one page at a time, so any depth can be inspected.
  // `entries` marks the value of an [[Entries]] row, whose rows are entries.
  function renderValue(container, value, scope, entries = false) {
    checkValue(value);
    if (value.handle && ['object', 'function', 'promise'].includes(value.type)) {
      const disclosure = document.createElement('details'); disclosure.className = 'native-console-object';
      const summary = document.createElement('summary'); appendCode(summary, value.text); loneNote(summary, value.lone_surrogates);
      const children = document.createElement('div'); children.className = 'native-console-properties';
      const actions = document.createElement('div'); actions.className = 'native-console-actions';
      const status = document.createElement('div'); status.className = 'native-console-property-status'; status.setAttribute('role', 'status');
      const pager = document.createElement('div'); pager.className = 'native-console-property-pager';
      let loaded = false, offset = 0, nextOffset = 0, loading = false, released = false, retryOffset = 0, pageUnavailable = false, moreAvailable = false;
      const previous = button('Previous properties', () => inspect(pageUnavailable ? 0 : Math.max(0, offset - 16)));
      const more = button('Next properties', () => inspect(nextOffset));
      const retry = button('Retry inspection', () => inspect(retryOffset)); retry.hidden = true;
      previous.disabled = true; more.disabled = true; pager.hidden = true; pager.append(previous, more, retry);
      async function inspect(pageOffset = 0) {
        if (loading || released) return; loading = true; retryOffset = pageOffset;
        let focusBeforeUpdate = null;
        status.textContent = 'Loading properties…'; children.setAttribute('aria-busy', 'true');
        // Keep keyboard focus on stable pager buttons while the request runs.
        // The loading guard rejects repeat activation without disabling focus.
        for (const control of [previous, more, retry]) control.setAttribute('aria-disabled', 'true');
        try {
          const result = await runtime({operation: 'inspect', handle: value.handle, offset: pageOffset}, scope.target, false, scope.session, scope.generation);
          if (!disclosure.isConnected) return;
          focusBeforeUpdate = document.activeElement;
          if (!result || result.status !== 'ok') throw new Error(result?.text || 'Inspection unavailable. Refresh documents if the connection was lost.');
          if (!Array.isArray(result.properties) || result.properties.filter(property => !property?.internal && property?.name !== '[[Prototype]]' || entries).length > 16 || typeof result.more !== 'boolean' || !Number.isInteger(result.offset) || result.offset < 0 || result.offset > pageOffset + 16 || result.more && result.offset <= pageOffset || result.offset < pageOffset && (result.more || result.properties.length !== 0)) throw new TypeError('Malformed property page.');
          const fragment = document.createDocumentFragment();
          for (const property of result.properties) {
            if (typeof property.name !== 'string') throw new TypeError('Malformed property name.');
            checkValue(property.value);
            const row = document.createElement('div'); row.className = 'native-console-property';
            const name = document.createElement('span'); name.className = 'native-console-property-name'; name.textContent = property.name;
            // A row that is no property of the object, such as [[Prototype]].
            if (property.internal && !entries) row.dataset.internal = 'true';
            loneNote(name, property.name_lone_surrogates); name.append(': '); row.append(name);
            // An entry of a Map: its key, then its value.
            if (property.key) { checkValue(property.key); row.className += ' native-console-entry'; renderValue(row, property.key, scope); const arrow = document.createElement('span'); arrow.className = 'native-console-entry-arrow'; arrow.textContent = '=>'; row.append(arrow); }
            renderValue(row, property.value, scope, property.internal === true && property.name === '[[Entries]]'); fragment.append(row);
          }
          // Replace one property page. Navigating a large object never grows a
          // permanent list or retains detached child pages and their handles.
          children.replaceChildren(fragment); loaded = true; offset = pageOffset; nextOffset = result.offset; moreAvailable = result.more;
          // Native enumeration uses min(live length, requested offset + 16).
          // A live object can shrink below a previously available page.
          pageUnavailable = pageOffset > 0 && !result.more && result.properties.length === 0 && result.offset <= pageOffset;
          previous.textContent = pageUnavailable ? 'First properties' : 'Previous properties';
          retry.textContent = pageUnavailable ? 'Reload this page' : 'Retry inspection'; retry.hidden = !pageUnavailable;
          const rows = entries ? ['Entries', 'entry', 'entries'] : ['Properties', 'property', 'properties'];
          const own = result.properties.filter(property => entries || !property.internal && property.name !== '[[Prototype]]').length;
          const range = own ? `${rows[0]} ${pageOffset + 1}–${result.offset || own}` : 'No own properties';
          status.textContent = pageUnavailable ? `This page is no longer available (${countText(result.offset, rows[1], rows[2])} remain). Return to the first page or reload this page if the object changes.` : result.properties.length ? `${range}${!entries && result.properties.some(property => property.name === '[[Prototype]]') ? ' + prototype' : ''}` : entries ? 'No entries.' : 'No inspectable properties.';
          previous.disabled = offset === 0; more.disabled = !result.more;
          pager.hidden = previous.disabled && more.disabled && retry.hidden;
        } catch (error) {
          status.textContent = `${error.message}${loaded ? ' Previous page preserved.' : ''}`;
          previous.disabled = !loaded || offset === 0; more.disabled = !loaded || !moreAvailable;
          retry.textContent = 'Retry inspection'; pager.hidden = false; retry.hidden = false;
        } finally {
          loading = false; children.setAttribute('aria-busy', 'false');
          for (const control of [previous, more, retry]) control.removeAttribute('aria-disabled');
          if ([previous, more, retry].includes(focusBeforeUpdate) && (focusBeforeUpdate.disabled || focusBeforeUpdate.hidden) &&
              [focusBeforeUpdate, document.body].includes(document.activeElement)) {
            (!previous.disabled ? previous : !more.disabled ? more : !retry.hidden ? retry : summary).focus();
          }
          changedRow(container.closest('.native-console-result'));
        }
      }
      actions.append(button('Copy properties', () => copyValue(value, scope)), button('Store as variable', async () => {
        const result = await runtime({operation: 'store', handle: value.handle}, scope.target, false, scope.session, scope.generation);
        if (result) notice(result.status === 'ok' ? `Stored as ${result.text} in the selected page.` : result.text, result.status !== 'ok');
      }), button('Release', async () => {
        const result = await runtime({operation: 'release', handle: value.handle}, scope.target, false, scope.session, scope.generation);
        if (result?.status === 'ok') { released = true; loaded = true; children.replaceChildren(); summary.textContent = `${value.text} (released)`; status.textContent = 'Value released. Run a new command to inspect it again.'; pager.hidden = true; actionDetails.hidden = true; changedRow(container.closest('article')); }
      }));
      location(actions, value.location);
      if (value.type === 'function') actions.append(button('Show function source', async () => {
        const result = await runtime({operation: 'source', handle: value.handle}, scope.target, false, scope.session, scope.generation);
        if (result?.text && disclosure.isConnected) { pager.hidden = true; status.textContent = result.status === 'ok' ? 'Native function source' : 'Source unavailable'; const source = document.createElement('pre'); appendCode(source, result.text); children.replaceChildren(source); disclosure.open = true; loaded = true; changedRow(container.closest('article')); }
      }));
      // An element describes itself by its tag; window and document by their
      // class, and the runtime lists their listeners too
      // (getEventListeners(window)). A browser from before the Console named
      // classes calls every object Object. It refuses any other object, and
      // says so.
      const element = value.text.startsWith('<');
      if (element || value.type === 'object' && /^(Object|Window|(HTML|XML)?Document)$/.test(value.text)) actions.append(button('Event listeners', async () => {
        const result = await runtime({operation: 'listeners', handle: value.handle}, scope.target, false, scope.session, scope.generation);
        if (!result) return;
        children.replaceChildren(); pager.hidden = true; status.textContent = 'Registered event listeners'; loaded = true; disclosure.open = true;
        if (result.status !== 'ok') { appendText(children, result.text); return; }
        if (!result.properties?.length) children.textContent = 'No registered listeners.';
        for (const property of result.properties || []) {
          const row = document.createElement('div'); row.className = 'native-console-property'; row.append(document.createTextNode(property.name)); loneNote(row, property.name_lone_surrogates); row.append(': '); renderValue(row, property.value, scope); children.append(row);
        }
        changedRow(container.closest('article'));
      }));
      // Monitoring is per element only.
      if (element) actions.append(button('Monitor events', async () => { const result = await runtime({operation: 'monitor', handle: value.handle}, scope.target, false, scope.session, scope.generation); if (result) notice(result.text); }),
        button('Stop monitoring', async () => { const result = await runtime({operation: 'unmonitor', handle: value.handle}, scope.target, false, scope.session, scope.generation); if (result) notice(result.text); }));
      const actionDetails = document.createElement('details'); actionDetails.className = 'native-console-value-actions';
      const actionSummary = document.createElement('summary'); actionSummary.textContent = 'Value actions'; actionDetails.append(actionSummary, actions);
      disclosure.append(summary, status, children, pager, actionDetails); container.append(disclosure);
      disclosure.addEventListener('toggle', () => { if (disclosure.open && !loaded && !retry.hidden) return; if (disclosure.open && !loaded) inspect(); });
      if (value.type === 'promise') {
        actions.append(button('Await', () => awaitValue(container, value, scope)), button('Stop waiting', async () => { container.dataset.wait = String(Number(container.dataset.wait || 0) + 1); container.dataset.awaiting = 'false'; const result = await runtime({operation: 'cancel', handle: value.handle}, scope.target, false, scope.session, scope.generation); if (result) notice(result.text || 'Stopped waiting; page work continues.'); }));
      }
    } else {
      const output = document.createElement('span'); output.className = 'native-console-primitive'; output.dataset.type = value.type;
      appendText(output, value.type === 'string' ? JSON.stringify(value.text) : value.text); container.append(output); loneNote(container, value.lone_surrogates);
    }
  }
  // A command whose own top-level await is pending: the browser says so in the
  // value. One from before #799 did not, and what begins with await always is.
  const unfinished = (value, source) => value?.type === 'promise' && (value.top_level_await === true || /^\s*await\b/.test(source));
  // Where such a command shows its value, to how it takes its result.
  const commands = new WeakMap();
  // Asks until the promise settles, for as long as its row is in the transcript
  // and its document and session are the selected ones. A row that is not drawn
  // yet, was scrolled away, or stands in a closed panel is still waited for.
  function awaitValue(container, value, scope) {
    if (container.dataset.awaiting === 'true') return;
    const started = Date.now(), token = ctx.generation, row = container.closest('article'), command = commands.get(container);
    // Checks often at first, then once a second, for as long as it takes.
    const delay = () => Date.now() - started < 10000 ? 200 : 1000;
    const wait = String(Number(container.dataset.wait || 0) + 1); container.dataset.wait = wait;
    container.dataset.awaiting = 'true';
    command?.progress('waiting');
    const current = () => container.dataset.wait === wait && transcript.holds(row) && row.contains(container) && token === ctx.generation && ctx.session === scope.session && controls.target.value === scope.target;
    function settle(result) {
      const settled = document.createElement('div'); settled.className = 'native-console-value';
      if (result.value) { renderValue(settled, result.value, scope); row.dataset.status = result.status; row.dataset.level = result.status === 'ok' ? 'result' : 'error'; }
      // Stop ended the read while the page was busy. The promise is still there.
      else appendText(settled, result.status === 'stopped' ? 'Stopped waiting. Await asks again.' : result.text || 'Await stopped');
      container.querySelector('summary').textContent = result.status === 'rejected' ? 'Promise {<rejected>}' : result.status === 'ok' ? 'Promise {<fulfilled>}' : value.text; container.append(settled);
    }
    async function tick() {
      let polling = false, result = null;
      try {
        if (current()) result = await runtime({operation: 'await', handle: value.handle}, scope.target, true, scope.session, scope.generation);
        if (!current()) result = null;
        // One that gave way to a command, or was refused, was never asked.
        polling = ['pending', 'gave_way', 'refused'].includes(result?.status);
        if (polling) setTimeout(tick, delay());
        else if (command && result?.value) { commands.delete(container); command.finish(result); }
        else if (result) settle(result);
      } finally {
        // Only a newer wait owns the flag, so every other exit lets Await run again.
        if (!polling && container.dataset.wait === wait) container.dataset.awaiting = 'false';
      }
      if (polling) return;
      if (!result?.value && container.dataset.awaiting !== 'true') command?.progress('left');
      changedRow(row);
    }
    tick();
  }
  function result(value, source, scope) {
    const row = document.createElement('article'); row.className = 'native-console-result'; row.dataset.requestId = value.request_id || '';
    row.dataset.commandId = scope.command; row.dataset.commandNumber = scope.command; row.dataset.consoleSession = scope.session; row.dataset.consoleDocument = scope.target;
    const output = document.createElement('div'); output.className = 'native-console-value';
    row.append(output);
    let shown = value.value;
    if (shown) renderValue(output, shown, scope);
    else { appendText(output, value.text || value.status); loneNote(output, value.lone_surrogates); location(row, value.location); }
    if (Array.isArray(value.stack)) for (const frame of value.stack) { const entry = document.createElement('div'); location(entry, frame); row.append(entry); }
    const details = document.createElement('details'); details.className = 'native-console-result-details';
    const summary = document.createElement('summary'); summary.textContent = '⋯';
    const label = document.createElement('div'); label.className = 'native-console-result-type'; const context = document.createTextNode('');
    function describe(status) {
      row.dataset.status = status; row.dataset.level = status === 'ok' ? 'result' : 'error'; if (shown) row.dataset.type = shown.type;
      row.setAttribute('aria-label', `Result for command ${scope.command}: ${status}`); summary.setAttribute('aria-label', `Result details: ${status}`);
      context.textContent = `${status} · session ${scope.session} · document ${scope.target} · ${scope.live ? 'live capture' : 'disposable experiment'}`;
    }
    describe(value.status);
    label.append(context, button('Copy result', () => shown ? copyValue(shown, scope) : copy(value.text || '')), button('Save snippet', () => saveSnippet(source)), button('Experiment activity', async () => {
      // Each read drains the oldest page of this document's activity, so read
      // until none remains and show every page that arrived.
      const events = []; let dropped = 0, read = false, reply;
      do {
        reply = await runtime({operation: 'traffic'}, scope.target, false, scope.session, scope.generation);
        if (reply?.status !== 'ok') break;
        read = true; dropped += reply.dropped || 0;
        for (const event of reply.events || []) events.push(event);
      } while (reply.more === true);
      if (read) document.dispatchEvent(new CustomEvent('reb-console-traffic', {detail: {session: scope.session, target: scope.target, request: value.request_id, events, dropped}}));
    })); details.append(summary, label); row.append(details); transcript.add({node: row, command: source});
    if (unfinished(value.value, source)) {
      commands.set(output, {progress: scope.progress, finish(result) {
        shown = result.value; describe(result.status); output.replaceChildren(); renderValue(output, shown, scope); scope.progress(result.status);
      }});
      awaitValue(output, value.value, scope);
    }
    return row;
  }
  function logRow(message) {
    const row = document.createElement('article'); row.className = 'native-console-result native-console-log'; row.dataset.level = message.level;
    const time = document.createElement('span'); time.className = 'native-console-time'; time.textContent = new Date(message.time).toLocaleTimeString(); row.append(time);
    const output = document.createElement('pre'); appendText(output, message.text); loneNote(output, message.lone_surrogates); row.append(output); location(row, message);
    if (message.stack) { const details = document.createElement('details'); const summary = document.createElement('summary'); summary.textContent = 'Stack'; const stack = document.createElement('pre'); appendText(stack, message.stack); loneNote(stack, message.stack_lone_surrogates); details.append(summary, stack); row.append(details); }
    return row;
  }
  function logs(value, epoch = ctx.outputGeneration) {
    if (!Array.isArray(value.messages) || !Number.isInteger(value.dropped) || value.dropped < 0 || value.more != null && typeof value.more !== 'boolean') throw new TypeError('Malformed console messages');
    if (value.messages.some(message => !message || !levels.includes(message.level) || typeof message.text !== 'string' || typeof message.time !== 'number' || !Number.isFinite(message.time) || Math.abs(message.time) > 8640000000000000 || message.stack != null && typeof message.stack !== 'string')) throw new TypeError('Malformed page message');
    if (epoch !== ctx.outputGeneration) return;
    if (value.dropped) boundary(`${countText(value.dropped, 'page message')} dropped before delivery.`);
    for (const message of value.messages) {
      transcript.add({level: message.level, build: () => logRow(message),
        text: `${new Date(message.time).toLocaleTimeString()}${message.text}${locationText(message)}${message.stack ? `Stack${message.stack}` : ''}`});
    }
  }
  return {changedRow, boundary, button, loneNote, appendCode, copyValue, renderValue, unfinished, result, logs};
}
