/* The agent dock's transcript, a part of the dock (agent_panel.js makes it
 * with createAgentPanelTranscript): rows drawn from the safe markdown subset
 * with verified citations and colored code, only the rows near the viewport
 * mounted once the log is long, and earlier rows read back from the local
 * transcript. Tool calls and approvals are drawn by agent_panel_tools.js.
 * `ctx` is the dock's shared state (see agent_panel.js). This file loads
 * before agent_panel.js. */
function createAgentPanelTranscript(ctx) {
  'use strict';
  const {dock, rowId, call, element, button, view, transcript, citeChecks, heights, mountedRows, icon, log, spacerTop, rowsHost, spacerBottom, input,
    restoreFocus, focusKeyIn, scheduleTranscript, formatBytes, citeKey, citeLabel, parseMarkdown, verifyCitation} = ctx;
  // Made by a later part (agent_panel_tools.js), so looked up when called.
  const toolRow = (...args) => ctx.toolRow(...args);
  const approvalRow = (...args) => ctx.approvalRow(...args);

  // Below this every row stays mounted, which is cheaper than measuring them.
  const WINDOW_THRESHOLD = 80;
  const OVERSCAN_PIXELS = 900;
  // A focused row this close to the window stays mounted with the rows between.
  // Farther away, focus moves to the log instead, so one focused row (a
  // request waiting for a decision) never keeps the whole log mounted.
  const FOCUS_KEEP_ROWS = 40;
  const ESTIMATED_ROW_HEIGHT = 84;

  function renderInlineTokens(parent, tokens) {
    for (const token of tokens) {
      if (token.type === 'text') parent.append(document.createTextNode(token.text));
      else if (token.type === 'code') parent.append(element('code', 'agent-inline-code', token.text));
      else if (token.type === 'strong') parent.append(element('strong', '', token.text));
      else if (token.type === 'em') parent.append(element('em', '', token.text));
      else parent.append(citationNode(token));
    }
  }

  function citationNode(token) {
    const key = citeKey(token.fields);
    const known = citeChecks.get(key);
    if (known?.status === 'verified') {
      const link = button('agent-cite', citeLabel(token.fields), () => openCitation(token.fields, known), `Open evidence ${citeLabel(token.fields)}`);
      link.title = 'Verified against this session\'s evidence';
      return link;
    }
    // A pending or unverified citation updates in place when its check ends, so
    // a check finishing never rebuilds the rows under the pointer.
    const placeholder = citationPlaceholder(token, key, known);
    placeholder.dataset.citeKey = key;
    placeholder.dataset.citeFields = JSON.stringify(token.fields);
    placeholder.dataset.citeRaw = token.raw;
    return placeholder;
  }

  function citationPlaceholder(token, key, known) {
    if (!known) { citeChecks.set(key, {status: 'checking'}); verify(token.fields, key); }
    const plain = element('span', 'agent-cite-plain');
    plain.textContent = token.raw;
    if (known?.status === 'unverified') {
      plain.title = `Not verified: ${known.reason}. This identifier was not found in the evidence.`;
      const note = element('span', 'agent-cite-note', 'not verified');
      const wrap = element('span');
      wrap.append(plain, note);
      return wrap;
    }
    return plain;
  }

  async function verify(fields, key) {
    const result = await verifyCitation(fields, {
      artifacts: state.artifacts ?? [], events: state.events ?? [],
      fetchArtifact: async (session, artifact) => {
        const response = await fetch(`/api/artifacts?session_id=${session}&artifact_id=${artifact}&limit=2`, {cache: 'no-store'});
        return response.ok ? (await response.json()).artifacts ?? [] : [];
      },
      fetchEvents: async (session, process) => {
        const response = await fetch(`/api/events?session_id=${session}&process_id=${process}&limit=5000`, {cache: 'no-store'});
        return response.ok ? (await response.json()).events ?? [] : [];
      },
    }).catch(() => ({status: 'unverified', reason: 'could not be checked'}));
    citeChecks.set(key, result);
    for (const node of rowsHost.querySelectorAll('[data-cite-key]')) {
      if (node.dataset.citeKey !== key) continue;
      node.replaceWith(citationNode({type: 'cite', fields: JSON.parse(node.dataset.citeFields), raw: node.dataset.citeRaw}));
    }
  }

  function openCitation(fields, known) {
    const notice = 'Opened from a model citation. The identifier is exact; the claim around it is the model\'s.';
    if (known.kind === 'artifact') {
      const identity = investigationArtifactIdentity(known.artifact);
      const range = fields.offset !== undefined && known.artifact.kind === 'javascript'
        ? {start: Number(fields.offset), end: Math.min(known.artifact.byte_size, Number(fields.offset) + 1)} : undefined;
      if (known.artifact.kind === 'request_body') {
        const owner = state.requests.find(item => item.requestBodyArtifactId === known.artifact.artifact_id);
        if (owner) { openInvestigation({kind: 'request', identity: investigationRequestIdentity(owner), relation: notice}); return; }
      }
      openInvestigation({kind: 'artifact', identity, range, relation: notice});
      return;
    }
    const identity = investigationEventIdentity(known.event);
    const request = state.requests.find(item => investigationSame(investigationEventIdentity(requestTraceRoot(item)), identity));
    if (request) { openInvestigation({kind: 'request', identity: investigationRequestIdentity(request), relation: notice}); return; }
    if (fingerprintLists(signalEventKey(known.event))) {
      state.selectedSignalEventKey = signalEventKey(known.event);
      showScreen('signals');
      renderFingerprintActivity();
      investigationNotice(notice);
      return;
    }
    if (/^(wasm|vm|native_guest|guest)/i.test(String(known.event.type ?? known.event.category ?? ''))) {
      showScreen('vm');
      investigationNotice(`${notice} This event opens the VM workspace; exact VM rows are selected there.`);
      return;
    }
    // The record can be older than the newest window: the screen changes once it is found.
    const screen = investigationScreen(), revision = investigationRevision;
    void evidenceWorkspace.openRecord(known.event, {
      still: () => revision === investigationRevision && screen === investigationScreen(), reveal: () => showScreen('evidence')
    }).then(opened => {
      if (opened.status === 'opened') investigationNotice(notice);
      else if (opened.message) investigationNotice(`${opened.message} Nothing was opened.`, 'unavailable');
    });
  }

  // One element per block, so a streamed reply can keep the blocks it already drew (mountRow).
  function renderBlock(parent, block) {
    if (block.type === 'paragraph') { const node = element('p', 'agent-para'); renderInlineTokens(node, block.inline); parent.append(node); }
    else if (block.type === 'heading') { const node = element('p', 'agent-para agent-heading'); renderInlineTokens(node, block.inline); parent.append(node); }
    else if (block.type === 'list') {
      const list = element(block.ordered ? 'ol' : 'ul', 'agent-list');
      for (const item of block.items) { const li = element('li'); renderInlineTokens(li, item); list.append(li); }
      parent.append(list);
    } else parent.append(codeBlock(block));
  }

  // Fenced code and tool JSON take the shared code view's lexer and colors
  // (code_view.js). Every token is a text node, so model output stays inert.
  function fenceSyntax(lang) {
    const name = String(lang ?? '').toLowerCase();
    if (/^(?:js|javascript|jsx|mjs|cjs)$/.test(name)) return codeViewSyntax('javascript');
    if (name === 'json') return codeViewSyntax('json');
    if (name === 'css') return {kind: 'plain', mime_type: 'text/css'};
    if (/^(?:html|xml|svg)$/.test(name)) return {kind: 'plain', mime_type: 'text/html'};
    return codeViewSyntax('text');
  }

  function codeText(className, text, syntax) {
    return codeViewColor(element('pre', className), text, syntax);
  }

  function toolText(text) {
    return codeText('agent-tool-pre', text, codeViewSyntax(/^\s*[[{]/.test(text) ? 'json' : 'text'));
  }

  function codeBlock(block) {
    const wrap = element('div', 'agent-code');
    const header = element('div', 'agent-code-head');
    header.append(element('span', 'agent-code-lang', block.lang || 'text'));
    // A refused write says so: WebKit refuses one outside the click's activation.
    const copy = button('agent-code-copy', 'Copy', async () => {
      const copied = await navigator.clipboard.writeText(block.text).then(() => true, () => false);
      copy.textContent = copied ? 'Copied' : 'Copy failed';
      copy.classList.toggle('copied', copied);
      copy.classList.toggle('failed', !copied);
    }, 'Copy code');
    header.append(copy);
    const pre = codeText('agent-code-body', block.text, fenceSyntax(block.lang));
    wrap.append(header, pre);
    return wrap;
  }

  function renderRow(row) {
    const node = element('div', `agent-row agent-row-${row.role}`);
    node.dataset.rowId = row.id;
    if (row.role === 'user') {
      node.append(element('div', 'agent-user-bubble', row.text));
      if (row.pins?.length) {
        const pins = element('div', 'agent-row-pins');
        for (const pin of row.pins) pins.append(element('span', 'agent-chip agent-chip-pinned', `pinned · ${pin.label} · ${formatBytes(pin.bytes)}${pin.truncated ? ' (cut)' : ''}`));
        node.append(pins);
      }
    } else if (row.role === 'tool') {
      node.append(toolRow(row));
    } else if (row.role === 'approval') {
      node.append(approvalRow(row));
    } else if (row.role !== 'assistant') {
      node.classList.toggle('agent-row-error', row.kind === 'error');
      const box = element('div', 'agent-notice');
      if (row.kind === 'error') box.append(icon('error', 'agent-notice-icon'));
      box.append(element('span', 'agent-notice-text', row.text));
      node.append(box);
    }
    // An assistant row's blocks are drawn by mountRow, which keeps them across streamed deltas.
    return node;
  }

  // Mounts only the rows near the viewport once the log is long, keeps a
  // focused row mounted, and reuses nothing else so detached rows can be freed.
  function renderTranscript() {
    const rows = transcript.rows();
    const stats = transcript.stats();
    const headNote = (stats.droppedRows || view.olderAvailable) ? olderBanner(stats) : null;
    if (!rows.length) { ctx.lastWindow = ''; mountedRows.clear(); rowsHost.replaceChildren(); spacerTop.style.height = spacerBottom.style.height = '0'; return; }
    const windowed = rows.length > WINDOW_THRESHOLD;
    const viewport = log.clientHeight || 600;
    const estimates = rows.map(row => heights.get(row.id) ?? ESTIMATED_ROW_HEIGHT);
    let total = 0;
    const offsets = estimates.map(height => { const at = total; total += height; return at; });
    let first = 0, last = rows.length - 1;
    if (windowed) {
      const top = view.follow ? Math.max(0, total - viewport) : log.scrollTop;
      first = offsets.findIndex((offset, index) => offset + estimates[index] >= top - OVERSCAN_PIXELS);
      if (first < 0) first = 0;
      const bottom = top + viewport + OVERSCAN_PIXELS;
      last = offsets.findIndex(offset => offset > bottom);
      last = last < 0 ? rows.length - 1 : last;
      const focused = document.activeElement?.closest?.('.agent-row')?.dataset.rowId;
      if (focused) {
        const index = rows.findIndex(row => row.id === focused);
        // A focused row that left the byte budget is gone too; its focus goes to the log.
        if (index >= 0 && index >= first - FOCUS_KEEP_ROWS && index <= last + FOCUS_KEEP_ROWS) { first = Math.min(first, index); last = Math.max(last, index); }
        else log.focus({preventScroll: true});
      }
    }
    const key = `${first}:${last}:${rows.length}:${rows.slice(first, last + 1).map(row => row.text?.length ?? 0).join(',')}:${stats.droppedRows}:${view.olderAvailable}`;
    if (key !== ctx.lastWindow) {
      ctx.lastWindow = key;
      const nodes = headNote ? [headNote] : [];
      const shown = new Set();
      for (let index = first; index <= last; index += 1) {
        nodes.push(mountRow(rows[index]));
        shown.add(rows[index].id);
      }
      for (const id of mountedRows.keys()) if (!shown.has(id)) mountedRows.delete(id);
      // Nodes already in place stay attached; only new or changed rows go in.
      const wanted = new Set(nodes);
      for (const child of [...rowsHost.children]) if (!wanted.has(child)) child.remove();
      let at = rowsHost.firstChild;
      for (const node of nodes) {
        if (node === at) at = at.nextSibling;
        else rowsHost.insertBefore(node, at);
      }
      // A row redrawn while it held focus gives it to the same control, or to
      // the composer when that control is gone (a decided approval).
      for (const {node, key: focusKey} of refocus.splice(0)) {
        if (!restoreFocus(node, focusKey)) (input.disabled ? log : input).focus({preventScroll: true});
      }
    }
    refocus.length = 0;
    // A new approval takes focus unless the researcher is working elsewhere.
    if (ctx.approvalFocus) {
      const card = [...rowsHost.querySelectorAll('[data-row-id]')].find(node => node.dataset.rowId === ctx.approvalFocus)?.querySelector('.agent-approval');
      const active = document.activeElement;
      if (card && (!active || active === document.body || dock.contains(active))) card.focus();
      if (card) ctx.approvalFocus = null;
    }
    spacerTop.style.height = windowed ? `${offsets[first]}px` : '0';
    spacerBottom.style.height = windowed ? `${Math.max(0, total - offsets[last] - estimates[last])}px` : '0';
    for (const node of rowsHost.querySelectorAll('.agent-row')) {
      const height = node.getBoundingClientRect().height;
      if (height) heights.set(node.dataset.rowId, height);
    }
    // Code blocks and wrapped text can settle after this frame; follow once more.
    if (view.follow) { log.scrollTop = log.scrollHeight; requestAnimationFrame(() => { if (view.follow) log.scrollTop = log.scrollHeight; }); }
  }

  // Everything renderRow draws from. A row whose signature is unchanged keeps
  // its node, so a streamed delta rebuilds only its own row: rebuilding every
  // mounted row took about 100 ms a frame with 20 colored code blocks in view.
  // Citation checks update mounted nodes in place (verify).
  function rowSignature(row) {
    return JSON.stringify([row.role, row.kind, row.text, row.name, row.arguments, row.state, row.result ?? null, row.resultBytes,
      Boolean(row.openTool), row.callId, row.pins?.map(pin => [pin.label, pin.bytes, pin.truncated]) ?? null]);
  }

  const refocus = [];
  function mountRow(row) {
    const signature = rowSignature(row), kept = mountedRows.get(row.id);
    if (kept?.signature === signature) return kept.node;
    if (row.role !== 'assistant') {
      const node = renderRow(row);
      const focusKey = kept ? focusKeyIn(kept.node) : undefined;
      if (focusKey !== undefined) refocus.push({node, key: focusKey});
      mountedRows.set(row.id, {signature, node});
      return node;
    }
    // A streamed reply keeps its unchanged leading blocks and redraws from the
    // first changed one: redrawing ten finished code blocks on every delta
    // took about 60 ms a frame.
    const node = kept?.blocks ? kept.node : renderRow(row);
    const blocks = parseMarkdown(row.text), keys = blocks.map(block => JSON.stringify(block)), before = kept?.blocks ?? [];
    let same = 0;
    while (same < keys.length && keys[same] === before[same]) same += 1;
    while (node.children.length > same) node.lastElementChild.remove();
    for (const block of blocks.slice(same)) renderBlock(node, block);
    mountedRows.set(row.id, {signature, node, blocks: keys});
    return node;
  }

  function olderBanner(stats) {
    const banner = element('div', 'agent-row agent-older');
    const text = stats.droppedRows ? `${stats.droppedRows} earlier row${stats.droppedRows === 1 ? '' : 's'} left this view to stay under ${formatBytes(stats.budget)}.` : 'Earlier rows are in the local transcript.';
    banner.append(element('span', '', text), view.olderAvailable || stats.droppedRows
      ? button('agent-button agent-button-small', 'Load earlier', loadOlder) : element('span'));
    return banner;
  }

  async function loadOlder() {
    const response = await call('transcript', {before: view.olderBefore ?? undefined}).catch(() => null);
    if (!response) return;
    const empty = !transcript.rows().length;
    ingestRows(response.rows ?? []);
    noteUnreadable(response);
    // After a new conversation the model has none of these rows; say so as turning on does.
    if (empty && response.rows?.length) transcript.add({id: rowId('n'), role: 'notice', text: 'Earlier rows from this session. They are shown here and not resent to the model.'});
    view.olderBefore = response.before;
    view.olderAvailable = response.before !== null && response.before !== undefined;
    scheduleTranscript(true);
  }

  // Rows from the file are shown, never resent: the model's history is native.
  function ingestRows(rows) {
    const merged = [];
    for (const row of rows) {
      if (row.role === 'assistant') {
        const previous = merged.at(-1);
        if (previous?.role === 'assistant' && previous.id === row.rowId) previous.text += row.delta;
        else merged.push({id: row.rowId || rowId('a'), role: 'assistant', text: row.delta ?? '', restored: true});
      } else if (row.role === 'user') merged.push({id: rowId('u'), role: 'user', text: row.text ?? '', pins: row.pins, restored: true});
      else if (row.role === 'tool') merged.push({...row, id: row.id || rowId('t'), restored: true});
      else merged.push({id: rowId('n'), role: 'notice', text: row.text ?? '', kind: row.kind, restored: true});
    }
    transcript.prepend(merged);
  }

  // Lines a torn write left in the file are skipped by count, never silently.
  function noteUnreadable(page) {
    const count = Number(page?.unreadable) || 0;
    if (count) transcript.add({id: rowId('n'), role: 'notice', kind: 'error', text: `${count} unreadable ${count === 1 ? 'line' : 'lines'} of the local transcript ${count === 1 ? 'was' : 'were'} skipped here.`});
  }

  log.addEventListener('scroll', () => {
    const atBottom = log.scrollHeight - log.scrollTop - log.clientHeight < 32;
    view.follow = atBottom;
    if (transcript.rows().length > WINDOW_THRESHOLD) scheduleTranscript();
  });

  return {toolText, renderTranscript, rowSignature, loadOlder, ingestRows, noteUnreadable};
}
