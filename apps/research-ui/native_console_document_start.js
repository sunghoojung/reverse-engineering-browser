// The native Console's document-start experiment, a part of the Console
// (native_console.js makes it with createNativeConsoleDocumentStart where its
// block stood): the armed set and its badge, arming, removing and clearing
// scripts through the Console's queue, and the records the scripts report.
// `ctx` is the Console's shared state (see native_console.js). This file
// loads before native_console.js, which makes the part as it loads.

// Document-start script experiment. A separate opt-in: the panel never arms
// anything on its own, output is labeled page JavaScript rather than
// evidence, and every captured value is inserted as text.
function createNativeConsoleDocumentStart(ctx) {
  const {root, element, controls, recordLimit, recordBytes, numberId, transcript, boundary, button, loneNote, enqueue} = ctx;
  const ds = name => element(`ds-${name}`);
  const sequence = value => typeof value === 'string' && /^(0|[1-9][0-9]{0,19})$/.test(value);
  // Output sequences only grow within a browser session, whatever the set
  // does, so the cursor only moves forward until the next connection.
  let view = null, cursor = '0', refreshing = false, tick = 0, failed = false, armedKey = '';
  function requested() { return ds('enable').checked === true; }
  function armedCount() { return view?.document_start?.scripts?.length || 0; }
  function permitted() { return view?.document_start?.permitted === true; }
  // The browser may still run a set the owner could not confirm it cleared.
  function unconfirmed() { return view?.document_start?.status === 'unconfirmed'; }
  function message(text, error = false) {
    ds('notice').textContent = text; ds('notice').title = text;
    ds('notice').dataset.kind = error ? 'error' : 'status'; ds('notice').hidden = !text;
  }
  function render() {
    const live = ctx.documentSource === 'live_capture';
    const armed = armedCount();
    const badge = ds('badge');
    // The indicator stays outside the settings menu: an armed experiment, or
    // one whose removal was never confirmed, must be visible without opening
    // anything and must never read as off.
    const uncleared = unconfirmed();
    // Before any Console connection, the capture browser's own listing says
    // whether this live capture was launched with the permission. The
    // packaged app grants it by default, so it is shown, not assumed.
    const listed = !ctx.session && ctx.liveAvailable ? ctx.liveListing?.document_start_supported : undefined;
    const livePermitted = listed === true;
    badge.hidden = !ctx.session && !armed && !uncleared && !livePermitted;
    badge.textContent = uncleared ? 'Doc-start: unconfirmed' : armed ? `Doc-start: ${armed} armed` : permitted() ? 'Doc-start: ready'
      : livePermitted ? 'Doc-start: permitted' : 'Doc-start: off';
    badge.dataset.state = uncleared ? 'unconfirmed' : armed ? 'armed' : permitted() ? 'ready' : livePermitted ? 'permitted' : 'off';
    const described = uncleared
      ? 'Document-start scripts: clearing was not confirmed, so new matching documents may still run them. Open the experiment settings.'
      : armed ? `Document-start scripts: ${armed} armed. Open the experiment settings.`
        : livePermitted ? 'Document-start scripts: permitted for this live capture, none armed. Arming needs a live Console connection and a separate confirmation. Open the experiment settings.'
          : 'Document-start scripts: none armed. Open the experiment settings.';
    // A narrow header shows only a marker, so the hover title carries the state too.
    badge.setAttribute('aria-label', described); badge.title = described;
    root.dataset.documentStart = badge.dataset.state;
    const status = ds('state');
    status.textContent = failed ? 'Document-start state unavailable. The last known state is preserved; nothing was armed or cleared.'
      : uncleared ? (view.document_start.message || 'Clearing document-start scripts was not confirmed.')
      : !ctx.session ? (requested()
          ? 'Permitted for the next disposable session. Connect, then arm a rule. Nothing runs until you arm one.'
          : livePermitted ? 'This live capture permits document-start scripts. Connect to a selected live document, then arm a rule. Nothing runs until you arm one.'
          : listed === false ? 'This live capture does not permit document-start scripts: its browser is older than v0.5.1, or Allow document-start Console scripts was off when it started. Permit them for a disposable session above, or start a new live session with them allowed, under Advanced options in New Live Session…. Nothing is relaunched automatically.'
          : 'Connect a session with this permitted, or start a new live session with Allow document-start Console scripts on, under Advanced options in New Live Session….')
      : permitted() ? `Armed scripts: ${armed}. A matching new document runs them before its own scripts.`
      : (view?.document_start?.message || 'Document-start scripts are not available in this session.');
    ds('enable').disabled = !!ctx.session || !!ctx.pending || ctx.checking || live;
    const ready = !!ctx.session && permitted() && !ctx.pending && !ctx.submitting;
    ds('arm').disabled = !ready || !ds('origin').value.trim() || !ds('source').value.trim() || !ds('consent').checked;
    ds('clear').disabled = !ready;
    for (const name of ['origin', 'frame', 'path', 'source', 'consent']) ds(name).disabled = !ready;
    const scripts = view?.document_start?.scripts || [];
    const list = ds('armed');
    // Rebuilt only when the set changes, so a focused Remove stays focused.
    const key = JSON.stringify(scripts);
    if (key !== armedKey) {
      armedKey = key; list.replaceChildren();
      for (const script of scripts) {
        const item = document.createElement('li');
        const prefix = script.rule.path_prefix ? ` path ${script.rule.path_prefix}*` : ' any path';
        const label = document.createElement('span');
        label.textContent = `#${script.script_id} ${script.rule.origin} · ${script.rule.frame} frame ·${prefix} · ${countText(script.source_bytes, 'byte')} · ${script.digest} · ${countText(script.injected_documents, 'document')} · ${countText(script.records, 'record')} · ${script.refused} refused`;
        const remove = button('Remove', () => removeScript(script.script_id)); remove.className = 'native-console-button';
        remove.setAttribute('aria-label', `Remove document-start script ${script.script_id}`);
        item.append(label, remove); list.append(item);
      }
    }
    for (const remove of list.querySelectorAll('button')) remove.disabled = !ready;
    const unsupported = view?.unsupported;
    if (Array.isArray(unsupported) && unsupported.every(entry => typeof entry?.context === 'string')) {
      // Out of scope whatever a rule declares, so a rule that did not match
      // reads differently from a context that is never reached.
      ds('rule-help').textContent = `One exact origin and one frame kind. No pattern, wildcard or host suffix. Never reached: ${unsupported.map(entry => entry.context.replace(/_/g, ' ')).join(', ')}.`;
    }
    const output = view?.document_start?.output;
    const pendingProcesses = view?.document_start?.pending_renderer_processes;
    ds('counters').textContent = !output ? '' :
      `${output.retained} retained · ${output.dropped} dropped · ${output.unattributed} unattributed · ${output.stale} stale · ${pendingProcesses ? `${countText(pendingProcesses, 'renderer process', 'renderer processes')} not ready yet` : 'every renderer holds this set'}`;
  }
  function reset() {
    view = null; cursor = '0'; failed = false;
    ds('consent').checked = false; message(''); render();
  }
  function check(records) {
    // A read returns the oldest records after the cursor, each whole, a page
    // at a time, so there is no count or size to check, only each shape.
    if (!Array.isArray(records)) throw new TypeError('Malformed document-start output');
    for (const record of records) {
      if (!record || !sequence(record.sequence) || record.provenance !== 'console-document-start-script' ||
          !['injected', 'report', 'script_error', 'refused'].includes(record.record) ||
          !numberId(record.script_id) || !sequence(record.document_id) || !sequence(record.frame_id) ||
          typeof record.top_frame !== 'boolean' || typeof record.text !== 'string' ||
          typeof record.time !== 'number' || !Number.isFinite(record.time) || Math.abs(record.time) > 8640000000000000) {
        throw new TypeError('Malformed document-start record');
      }
    }
  }
  function rows(records, dropped, epoch) {
    // Clearing the transcript invalidates delayed replies without touching
    // the armed set or the browser's retained records.
    if (epoch !== ctx.outputGeneration) return;
    if (dropped) boundary(`${countText(dropped, 'document-start record was', 'document-start records were')} dropped before delivery.`);
    for (const record of records) {
      const level = record.record === 'script_error' ? 'error' : record.record === 'refused' ? 'warning' : 'info';
      const provenance = `page JavaScript · console-document-start-script · ${record.record} · script ${record.script_id} · document ${record.document_id} · ${record.top_frame ? 'top' : 'child'} frame`;
      transcript.add({level, build: () => recordRow(record, level, provenance),
        text: `${new Date(record.time).toLocaleTimeString()}${provenance}${record.text}`});
    }
  }
  function recordRow(record, level, provenance) {
    const row = document.createElement('article');
    row.className = 'native-console-result native-console-ds-record';
    row.dataset.level = level;
    row.dataset.record = record.record;
    row.dataset.consoleDocument = record.document_id;
    row.setAttribute('aria-label', `Document-start ${record.record} for script ${record.script_id} in document ${record.document_id}`);
    const time = document.createElement('span'); time.className = 'native-console-time';
    time.textContent = new Date(record.time).toLocaleTimeString(); row.append(time);
    const label = document.createElement('span'); label.className = 'native-console-ds-provenance';
    // Provenance is spelled out on every row: this is page JavaScript the
    // snippet produced, never native capture evidence.
    label.textContent = provenance;
    row.append(label);
    const output = document.createElement('pre'); output.textContent = record.text; loneNote(output, record.lone_surrogates); row.append(output);
    return row;
  }
  function apply(value, epoch = ctx.outputGeneration) {
    if (value?.contract_version !== 4 || !['idle', 'ready'].includes(value.state) ||
        (value.available !== undefined && typeof value.available !== 'boolean') || !value.document_start ||
        !['ok', 'error', 'idle', 'unavailable', 'unconfirmed'].includes(value.document_start.status)) {
      throw new TypeError('Malformed document-start state');
    }
    const next = value.document_start;
    if (!Array.isArray(next.scripts)) throw new TypeError('Malformed armed set');
    for (const script of next.scripts) {
      if (!numberId(script?.script_id) || typeof script.rule?.origin !== 'string' ||
          !['top', 'child'].includes(script.rule.frame) || !/^[0-9a-f]{16}$/.test(script.digest || '') ||
          !Number.isInteger(script.source_bytes)) {
        throw new TypeError('Malformed armed script');
      }
    }
    if (next.output) {
      check(next.output.records);
      if (!sequence(next.output.next_sequence) || !sequence(next.output.oldest_sequence) ||
          !Number.isInteger(next.output.dropped) || next.output.dropped < 0 || typeof next.output.more !== 'boolean') {
        throw new TypeError('Malformed document-start output');
      }
      if (next.output.records.length) {
        rows(next.output.records, next.output.dropped, epoch);
        cursor = next.output.records.at(-1).sequence;
      }
    }
    view = value; failed = false;
  }
  async function refresh(force = false) {
    // A connected panel keeps reading while it is hidden, so its transcript
    // holds what the browser retained before the browser has to evict it.
    if (refreshing || (!force && (root.hidden && !ctx.session || ctx.pending || ctx.submitting))) return;
    if (!force && ++tick % 4) return;
    refreshing = true;
    const epoch = ctx.generation, identity = ctx.session;
    const execute = async () => {
      try {
        // A backlog arrives a page at a time; read on while more remains.
        for (let more = true; more;) {
          const response = await fetch(`/api/native-console/document-start?after_sequence=${cursor}`, {cache: 'no-store'});
          const value = await response.json();
          if (epoch !== ctx.generation || identity !== ctx.session) return;
          if (!response.ok) throw new Error(typeof value.error === 'string' ? value.error : `Document-start read returned ${response.status}`);
          apply(value);
          more = value.document_start.output?.more === true && value.document_start.output.records.length > 0;
        }
      } catch (error) {
        // Preserve the last understandable state; a failed read changes nothing.
        if (epoch === ctx.generation) { failed = true; message(`${error.message} The read was not retried.`, true); }
      } finally { refreshing = false; render(); }
    };
    const result = ctx.queue.then(execute); ctx.queue = result.catch(() => {}); return result;
  }
  // Arming adds the script beside the ones already armed, so a set of any
  // size is built one script at a time; Remove and Clear take them away.
  ds('arm').addEventListener('click', () => {
    if (ds('arm').disabled) return;
    const script = {origin: ds('origin').value.trim(), frame: ds('frame').value, source: ds('source').value};
    const prefix = ds('path').value.trim();
    if (prefix) script.path_prefix = prefix;
    // The bound the backend applies: one command is one Console record.
    if (recordBytes({operation: 'add', scripts: [script]}) > recordLimit) {
      message('A document-start command can be at most 4 GiB, counting its JSON escapes. Nothing was armed.', true);
      return;
    }
    enqueue('add_document_start', {scripts: [script], confirm_document_start: true}, value => {
      const armed = value?.document_start?.status === 'ok';
      ds('consent').checked = false;
      apply(value);
      message(armed ? 'Armed. Reload a matching document to run it; documents already open are not injected.' : (value.document_start.text || 'Arming was refused.'), !armed);
      boundary(armed
        ? `Document-start script armed for ${script.origin} ${script.frame} frame. New matching documents run it before their own scripts.`
        : 'Document-start arming was refused. The armed set is unchanged.');
      render();
    });
  });
  function removeScript(id) {
    if (!ctx.session || !permitted() || ctx.pending || ctx.submitting) return;
    enqueue('remove_document_start', {script_ids: [id]}, value => {
      const removed = value?.document_start?.status === 'ok';
      apply(value);
      message(removed ? `Script #${id} removed. New documents stop running it; its records stay.` : (value.document_start.text || 'Removal was refused.'), !removed);
      boundary(removed
        ? `Document-start script #${id} removed. Work it already scheduled in a page is not rolled back.`
        : `Document-start script #${id} was not removed. The armed set is unchanged.`);
      render();
    });
  }
  ds('clear').addEventListener('click', () => {
    if (ds('clear').disabled) return;
    enqueue('clear_document_start', {}, value => {
      const cleared = value?.document_start?.status === 'ok';
      ds('consent').checked = false;
      apply(value);
      message(cleared
        ? 'Document-start scripts cleared. New documents run nothing and a retained report function is inert.'
        : (value?.document_start?.message || value?.document_start?.text || 'Nothing was armed in this session.'), !cleared);
      boundary(cleared
        ? 'Document-start scripts cleared. Work a snippet already scheduled in a page is not rolled back.'
        : 'Document-start scripts were not armed in this session; nothing was cleared.');
      render();
    });
  });
  for (const name of ['origin', 'source', 'path']) ds(name).addEventListener('input', render);
  ds('frame').addEventListener('change', render);
  ds('consent').addEventListener('change', render);
  ds('enable').addEventListener('change', render);
  ds('badge').addEventListener('click', () => {
    controls.connection.open = true; element('ds').open = true;
    (ds('origin').disabled ? ds('enable') : ds('origin')).focus();
  });
  return {refresh, render, reset, requested, armed: armedCount};
}
