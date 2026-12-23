/* Flow graph selection, a part of the flow graph view (createFlowGraphPanel
 * in flow_graph.js): the selected card and row, the stacks lit through them
 * or through a chosen request (read from the backend), Lineage, what the
 * host is told and asks for, following calls, and Find. `panel` is the
 * view's shared state (see flow_graph.js). */
function createFlowGraphSelection(panel) {
  const {host, open, onSelect, onFollow, filter, matchLabel, find, lineageButton, setSelectionText, requestAgain, pipeline, as, expect, stackAnswers,
    history, noHover, requestDraw, flash, setDetails, load, rebuild, renderEngine, nodeBox, firstRow, showRow, invalidateGeometry, card, freeArea,
    start, centerOn, ensureVisible, reveal: revealCards, showCards} = panel;
  // Made by a later part, so looked up when called.
  const renderInspector = (...args) => panel.renderInspector(...args);

  // Selection and the lit stack ---------------------------------------------
  const NO_REQUEST_STACK = 'No recorded stack for this request';
  /** The query of a renderer request's stacks. */
  const requestQuery = key => ({process_id: String(key.process), request_id: String(key.request)});
  /** The stacks that match `query`, from the backend (flow-graph-paths-v1):
   * its first page carries the cards and edges of every matching stack, which
   * is all the lit set needs. Answers are kept per generation. A graph that
   * moved on is read again, and the answer is asked for again then. */
  async function stackAnswer(query) {
    const key = new URLSearchParams(query).toString(), cached = stackAnswers.get(key);
    if (cached) { stackAnswers.delete(key); stackAnswers.set(key, cached); return cached; }
    const asked = panel.model;
    const response = await fetch(`/api/flow-graph/paths?${new URLSearchParams({session_id: asked.session, generation: asked.doc.generation, ...query, limit: '1'})}`, {cache: 'no-store'});
    if (response.status === 409) { if (asked === panel.model) load(true); throw Object.assign(Error('The graph changed; reading it again.'), {stale: true}); }
    if (!response.ok) {
      let detail = '';
      try { const body = await response.json(); detail = typeof body?.error === 'string' ? body.error : body?.error?.message ?? ''; } catch {}
      throw Error(detail || `The stacks route returned ${response.status}.`);
    }
    const answer = await response.json();
    if (answer?.schema !== 'flow-graph-paths-v1' || !Array.isArray(answer.nodes) || !Array.isArray(answer.edges)) throw Error('The stacks route returned an invalid answer.');
    if (asked !== panel.model) throw Object.assign(Error('The graph changed while its stacks were read.'), {stale: true});
    stackAnswers.set(key, answer);
    if (stackAnswers.size > FLOW_GRAPH_PATH_CACHE) stackAnswers.delete(stackAnswers.keys().next().value);
    return answer;
  }
  /** The chosen request's stacks when they are read, else null. */
  const requestAnswer = () => (panel.requestKey ? stackAnswers.get(new URLSearchParams(requestQuery(panel.requestKey)).toString()) ?? null : null);
  /** Lights what `answer` walks; none clears the lit stack. */
  function applyAnswer(answer, label) {
    panel.highlight = answer?.total ? {...flowGraphHighlight(panel.display, answer), answer} : null;
    panel.highlightLabel = panel.highlight ? label : '';
    renderSelection(); requestDraw();
  }
  /** Lights the stacks through card `index`. The lit set before it stays
   * until they arrive. Resolves to the answer, or null when another
   * selection, a clear or a new graph came first. */
  async function lightStacks(index) {
    const node = panel.display.nodes[index], token = ++panel.stackToken;
    panel.stacksPending = true;
    try {
      const answer = await stackAnswer({node: String(node.members[0])});
      if (token !== panel.stackToken) return null;
      panel.stacksPending = false;
      applyAnswer(answer, `${answer.total.toLocaleString()} ${answer.total === 1 ? 'stack passes' : 'stacks pass'} through ${flowGraphNodeName(node)}`);
      return answer;
    } catch (problem) {
      if (token === panel.stackToken) { panel.stacksPending = false; renderSelection(); if (!problem.stale) flash(`Could not read the stacks through this card. ${problem.message}`, 'error'); }
      return null;
    }
  }
  const stackCount = count => `${count.toLocaleString()} ${count === 1 ? 'stack' : 'stacks'}`;
  function renderSelection() {
    renderLineageButton();
    // A chosen request whose stack another selection replaced can be lit
    // again, unless it is known to have none.
    const known = requestAnswer();
    requestAgain.hidden = !(panel.requestKey && !panel.highlightFromRequest && (!known || known.total));
    if (panel.selected < 0 || !panel.display?.nodes[panel.selected]) { if (!panel.requestKey) setSelectionText(panel.requestUnrecorded ? NO_REQUEST_STACK : ''); return; }
    const node = panel.display.nodes[panel.selected], item = card(panel.selected), row = panel.selectedRow >= 0 ? item.rows[panel.selectedRow] : null;
    const parts = [flowGraphNodeName(node)];
    if (row) parts.push(`${row.op} ${row.target}${row.note ? ` (${row.note})` : ''}`);
    else parts.push(item.location ?? flowGraphNodeDetail(node));
    parts.push(panel.model.contexts[node.context]?.label.title ?? '');
    setSelectionText(parts.filter(Boolean).join(' · '), panel.stacksPending ? 'reading its stacks…' : panel.highlight ? stackCount(panel.highlight.paths) : '');
  }
  function selectCard(index, {reveal = true, focusPaths = true, row = -1} = {}) {
    if (!panel.display || index < 0 || index >= panel.display.nodes.length) return;
    // A card outside the drawn lineage is shown in the session.
    if (panel.lineageOn && !Number.isFinite(panel.layout?.x[index])) leaveLineage();
    panel.selected = index; panel.selectedRow = row;
    if (row >= 0) showRow(index, row);
    // In the lineage every card drawn is on the lit stack, so a selection
    // there keeps it; Draw its lineage lights another.
    if (focusPaths && !panel.lineageOn) { panel.highlightFromRequest = false; lightStacks(index); }
    renderSelection(); renderInspector();
    if (reveal) ensureVisible(index); else requestDraw();
    notify();
  }
  function clearSelection() {
    panel.selected = -1; panel.selectedRow = -1; panel.highlight = null; panel.highlightLabel = ''; panel.highlightFromRequest = false; setSelectionText();
    panel.stackToken += 1; panel.stacksPending = false;
    if (panel.lineageOn) setLineage(false);
    renderSelection(); renderInspector(); requestDraw();
    notify();
  }

  // Lineage --------------------------------------------------------------------
  /** Draws the cards the lit stack walks alone, left to right, in place of
   * the session; off, the session returns with the selection in view. */
  function setLineage(on) {
    if (on === panel.lineageOn) return;
    if (on && !panel.highlight) { flash('Select a card or a request first: Lineage draws the stacks it lights'); return; }
    panel.lineageOn = on;
    host.toggleAttribute('data-lineage', on);
    if (on) requestLineage();
    else {
      leaveLineage();
      if (panel.selected >= 0) centerOn(panel.selected); else start();
    }
    renderLineageButton(); renderEngine();
  }
  /** The session's layout in place of the lineage, the view left as is. */
  function leaveLineage() {
    panel.lineageOn = false; panel.lineageJob = 0; panel.lineage = null; panel.lineageFor = null;
    host.toggleAttribute('data-lineage', false);
    if (panel.sessionLayout && panel.layout !== panel.sessionLayout) { panel.layout = panel.sessionLayout; panel.labelSides = null; invalidateGeometry(); panel.hover = noHover(); }
    renderLineageButton(); renderEngine();
  }
  function renderLineageButton() {
    lineageButton.setAttribute('aria-pressed', String(panel.lineageOn));
    lineageButton.disabled = !panel.lineageOn && !panel.highlight;
  }
  /** Asks the pipeline to lay out the lit stack's cards and edges. */
  function requestLineage() {
    if (!panel.lineageOn || !panel.highlight || !panel.display) return;
    panel.lineageJob = ++panel.jobs; panel.lineageFor = panel.highlight;
    pipeline.send({op: 'lineage', id: panel.lineageJob, nodes: [...panel.highlight.nodes].sort((a, b) => a - b), edges: [...panel.highlight.edges].sort((a, b) => a - b)});
  }
  function landLineage({id, fold, layout: next}) {
    // A lineage of another fold is asked for again when that fold lands.
    if (id !== panel.lineageJob || !panel.lineageOn || fold !== panel.shownFold || !panel.display || next.x.length !== panel.display.nodes.length) return;
    panel.lineage = next; panel.layout = panel.lineage; panel.labelSides = null; invalidateGeometry(); panel.hover = noHover();
    renderEngine();
    const nodes = [...panel.lineageFor.nodes];
    if (!showCards(nodes) && panel.selected >= 0) { centerOn(panel.selected); slideWithin(nodes); }
  }
  /** Moves the view the least that keeps it within the cards' bounds where
   * they are wider or taller than the free area, so the selected card it was
   * centred on stays in view while no side of the view is left empty. */
  function slideWithin(indexes) {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const index of indexes) {
      if (!Number.isFinite(panel.layout.x[index])) continue;
      const box = nodeBox(index); x0 = Math.min(x0, box.x); y0 = Math.min(y0, box.y); x1 = Math.max(x1, box.x + box.w); y1 = Math.max(y1, box.y + box.h);
    }
    if (x0 === Infinity) return;
    const area = freeArea(), pad = 24 / panel.view.z;
    const left = panel.view.x + area.left / panel.view.z, right = panel.view.x + (area.right - (area.mini ? area.mini.w : 0)) / panel.view.z;
    const top = panel.view.y + area.top / panel.view.z, bottom = panel.view.y + area.bottom / panel.view.z;
    const slide = (from, to, low, high) => (to - from >= high - low + 2 * pad ? 0 : from < low - pad ? low - pad - from : to > high + pad ? high + pad - to : 0);
    panel.view.x += slide(left, right, x0, x1);
    panel.view.y += slide(top, bottom, y0, y1);
    requestDraw();
  }
  /** Lights the stacks through a card and draws their lineage. */
  async function drawLineageOf(index) {
    panel.highlightFromRequest = false;
    selectCard(index, {reveal: false, focusPaths: false});
    if (!(await lightStacks(index))) return;
    if (panel.lineageOn) requestLineage(); else setLineage(true);
  }

  // Workspace API ---------------------------------------------------------------
  /** What a host is told about a card and its chosen row. A chain card is
   * keyed by its first member, and `select(key)` with any member's key finds
   * the chain. Realm facts come from the node's context. */
  function selectionInfo(index, rowIndex = -1) {
    const node = panel.display?.nodes[index];
    if (!node || !panel.model) return null;
    const context = panel.model.contexts[node.context], first = panel.model.nodes[node.members[0]], item = rowIndex >= 0 ? card(index).rows[rowIndex] : null;
    return {key: flowGraphNodeKey(node.kind === 'chain' ? first : node), kind: node.kind, name: flowGraphNodeName(node), location: flowGraphNodeLocation(node) || null,
      process_id: context?.process_id ?? null, execution_context_id: context?.execution_context_id ?? null, url: node.url ?? null, artifact_id: node.artifact_id ?? null,
      function_index: node.function_index ?? null, row: item ? {index: rowIndex, site: item.site, op: item.op, target: item.target} : null,
      request: panel.highlightFromRequest && panel.requestKey ? {process: panel.requestKey.process, request: panel.requestKey.request} : null,
      on_request: walkedByRequest(node) ? {process: panel.requestKey.process, request: panel.requestKey.request} : null,
      callers: cardNeighbours(index, true), callees: cardNeighbours(index, false)};
  }
  /** Whether the chosen request's stack, once read, walks a card. */
  function walkedByRequest(node) {
    const walked = requestAnswer()?.nodes;
    return Boolean(walked?.some(item => node.members.includes(item)));
  }
  /** Every card on a drawn edge into (`incoming`) or out of a card, most
   * stacks first. */
  function cardNeighbours(index, incoming) {
    const seen = new Map();
    for (const e of (incoming ? panel.display.ins : panel.display.outs)[index]) {
      const edge = panel.display.edges[e], other = incoming ? edge.from : edge.to;
      if (other === index) continue;
      const key = cardKey(other);
      const entry = seen.get(key) ?? {key, name: flowGraphNodeName(panel.display.nodes[other]), kind: panel.display.nodes[other].kind, note: edge.kind, count: 0};
      entry.count += edge.count ?? 1;
      seen.set(key, entry);
    }
    return [...seen.values()].sort((a, b) => b.count - a.count);
  }
  /** The key a host knows a card by: its first member's, for a chain. */
  const cardKey = index => flowGraphNodeKey(panel.model.nodes[panel.display.nodes[index].members[0]]);
  /** The selection as onSelect describes it, or null. */
  const currentInfo = () => (panel.selected >= 0 ? selectionInfo(panel.selected, panel.selectedRow) : null);
  /** Tells the host when the selected card, row or lit request changed,
   * with `how` as its cause; 'silent' records it without telling. */
  function notify(how = panel.cause ?? 'pick') {
    const request = panel.highlightFromRequest && panel.requestKey ? [panel.requestKey.process, panel.requestKey.request] : null;
    const signature = panel.selected >= 0 ? JSON.stringify([cardKey(panel.selected), panel.selectedRow, request]) : '';
    if (signature === panel.reported) return;
    panel.reported = signature;
    if (how === 'silent' || typeof onSelect !== 'function') return;
    try { onSelect(currentInfo(), {cause: how}); } catch (problem) { console.error(problem); }
  }
  /** The model node with flowGraphNodeKey `key`, or -1. Its fixed fields
   * are compared before any key is built, so a lookup in a large graph
   * allocates almost nothing. */
  function modelIndexOfKey(key) {
    const parts = String(key).split('|');
    if (!panel.model || parts.length < 8) return -1;
    const [kind, context] = parts, line = parts.at(-2), column = parts.at(-1);
    for (let v = 0; v < panel.model.nodes.length; v += 1) {
      const node = panel.model.nodes[v];
      if (node.kind !== kind || String(node.context) !== context || String(node.line ?? '') !== line || String(node.column ?? '') !== column) continue;
      if (flowGraphNodeKey(node) === key) return v;
    }
    return -1;
  }
  /** The card holding the model node with key `key`, or -1. */
  function indexOfKey(key) {
    if (!panel.display || !panel.model) return -1;
    panel.keyIndex ??= new Map();
    const text = String(key);
    if (!panel.keyIndex.has(text)) { const v = modelIndexOfKey(text); panel.keyIndex.set(text, v >= 0 ? panel.display.displayOf[v] : -1); }
    return panel.keyIndex.get(text);
  }
  /** Selects the card that holds `key`; returns its info, or null. Before
   * the graph is drawn the key waits for it, and is applied then for the
   * host even when the call was silent, since it could not answer. */
  function selectKey(key, reveal) {
    if (key === null || key === undefined) return null;
    if (!panel.layout || panel.layingOut) { expect('key', {key: String(key), reveal, cause: 'host'}); return null; }
    const index = indexOfKey(key);
    if (index < 0) return null;
    selectCard(index, {reveal: false});
    if (reveal) revealCards([], index);
    return currentInfo();
  }
  /** The card (and row) a timeline sample's {artifact_id, function_index,
   * offset} names: a Wasm function of that module and index, and its row
   * whose call site is at that module offset, when one is. */
  function findMark() {
    panel.markTarget = null;
    if (!panel.mark || !panel.display) return;
    for (let index = 0; index < panel.display.nodes.length && !panel.markTarget; index += 1) {
      const node = panel.display.nodes[index];
      const hit = node.members.findIndex(member => { const item = panel.model.nodes[member]; return item?.kind === 'wasm' && String(item.artifact_id ?? '') === panel.mark.artifact_id && Number(item.function_index) === panel.mark.function_index; });
      if (hit < 0) continue;
      const rows = card(index).rows;
      let row = -1;
      if (node.kind === 'chain') row = hit < rows.length ? hit : -1;
      else if (panel.mark.offset !== null) row = rows.findIndex(item => (item.members ?? []).some(edge => (panel.model.edges[edge]?.sites ?? []).some(site => site.module_offset !== undefined && Number(site.module_offset) === panel.mark.offset)));
      panel.markTarget = {index, row};
      if (row >= 0) showRow(index, row);
    }
  }
  /** The request show() names, lit for the host once the graph is drawn;
   * none clears a stack it lit. One no renderer recorded clears what is
   * selected and says it has no stack, as a request without one does. */
  function showRequest(request, unrecorded = false) {
    panel.requestUnrecorded = false;
    if (!request) {
      if (panel.intent?.request) expect('request', null);
      if (panel.highlightFromRequest || unrecorded) clearSelection();
      panel.requestUnrecorded = unrecorded;
      renderSelection();
    } else if (panel.layout && !panel.layingOut) lightRequest(request);
    else expect('request', {reveal: true, cause: 'host'});
  }
  /** highlightRequest(request): resolves to the info of the card that made
   * the request once its stack is lit; null when it has no stack (the
   * selection clears) or the graph is not drawn yet (it is lit then). */
  function hostLightRequest(request, reveal) {
    if (!panel.layout || panel.layingOut) {
      panel.requestKey = request;
      if (request) expect('request', {reveal, cause: 'host'});
      return Promise.resolve(null);
    }
    return lightRequest(request, {reveal}).then(lit => (lit ? currentInfo() : null));
  }
  function setMark(next) {
    panel.mark = next && typeof next === 'object' && next.artifact_id !== undefined && next.artifact_id !== null && Number.isFinite(Number(next.function_index))
      ? {artifact_id: String(next.artifact_id), function_index: Number(next.function_index), offset: next.offset === undefined || next.offset === null || !Number.isFinite(Number(next.offset)) ? null : Number(next.offset)} : null;
    findMark(); requestDraw();
    return Boolean(panel.markTarget);
  }
  function toggleChain(index) {
    const node = panel.display?.nodes[index];
    if (!node) return;
    if (node.kind === 'chain') panel.expanded.add(node.key);
    else {
      // A member of an expanded chain folds it again.
      const key = panel.display.foldKey.get(node.members[0]);
      if (!key) return;
      panel.expanded.delete(key);
    }
    // The selected card stays where it is on screen: an expanded chain's
    // first member takes the chain card's place.
    panel.selected = index; rebuild();
  }
  /** Lights the stack of a renderer request {process, request}, read from
   * the backend, and selects the row that made it. Resolves to whether the
   * request has a stack here; the cause it was asked with reports it. */
  async function lightRequest(key, {reveal = true} = {}) {
    panel.requestKey = key;
    if (!panel.model || !panel.display || !key) return false;
    const how = panel.cause, token = ++panel.stackToken;
    panel.stacksPending = true; renderSelection();
    let answer;
    try { answer = await stackAnswer(requestQuery(key)); } catch (problem) {
      if (token === panel.stackToken) { panel.stacksPending = false; renderSelection(); if (!problem.stale) flash(`Could not read the request’s stack. ${problem.message}`, 'error'); }
      return false;
    }
    if (token !== panel.stackToken || panel.requestKey !== key || !panel.display) return false;
    panel.stacksPending = false;
    return as(how, () => showRequestStack(key, answer, reveal));
  }
  function showRequestStack(key, answer, reveal) {
    if (!answer.total) {
      // The previous request's stack must not stay lit for this one.
      clearSelection();
      panel.requestKey = key; requestAgain.hidden = true;
      setSelectionText(NO_REQUEST_STACK);
      return false;
    }
    applyAnswer(answer, 'Stack of the selected request');
    panel.highlightFromRequest = true;
    // The request is a row of the function that made it, or its own card
    // when nothing recorded calls it.
    const sinks = new Set(answer.nodes.filter(node => FLOW_GRAPH_SINKS.has(panel.model.nodes[node]?.kind)));
    let target = null;
    for (const index of [...panel.highlight.nodes].sort((a, b) => a - b)) {
      const row = card(index).rows.findIndex(item => item.sink && sinks.has(item.sink.members[0]));
      if (row >= 0) { target = {index, row}; break; }
    }
    if (!target) { const own = [...sinks].map(node => panel.display.displayOf[node]).find(index => index >= 0); if (own !== undefined) target = {index: own, row: -1}; }
    if (target) selectCard(target.index, {focusPaths: false, row: target.row, reveal: false});
    // A new request draws its own lineage while Lineage is on; else the
    // whole stack is shown when it fits legibly, or its top.
    if (panel.lineageOn) requestLineage();
    else if (reveal) revealCards([...panel.highlight.nodes], target?.index ?? -1);
    const caller = target ? panel.display.nodes[target.index] : null, sink = target && target.row >= 0 ? card(target.index).rows[target.row] : null;
    setSelectionText([`Selected request${sink ? ` ${sink.target}` : ''}`, caller ? `← ${flowGraphNodeName(caller)} ${card(target.index).location}` : '', caller ? panel.model.contexts[caller.context]?.label.title : ''].filter(Boolean).join(' · '),
      `${stackCount(panel.highlight.paths)} · ${panel.highlight.nodes.size.toLocaleString()} ${panel.highlight.nodes.size === 1 ? 'card' : 'cards'}`);
    requestAgain.hidden = true;
    return true;
  }
  const canOpen = node => Boolean(node?.artifact_id && node.status === 'resolved' && !FLOW_GRAPH_SINKS.has(node.kind));
  function activate(index) {
    const node = panel.display?.nodes[index];
    if (!node) return;
    if (node.kind === 'chain') toggleChain(index);
    // A Wasm function follows into the host's pane when it has one.
    else if (node.kind === 'wasm' && typeof onFollow === 'function') { try { onFollow(selectionInfo(index, index === panel.selected ? panel.selectedRow : -1)); } catch (problem) { console.error(problem); } }
    else if (canOpen(node)) open(node);
  }
  /** Follows a row's call to the card it reaches; Backspace comes back. */
  function follow(index, row) {
    const entry = card(index).rows[row], edge = panel.display.edges[entry?.edge];
    if (!edge) { if (entry?.sink) setDetails(true); return; }
    if (edge.to === index) return;
    remember();
    selectCard(edge.to);
  }
  function remember() {
    if (panel.selected >= 0) history.push({key: cardKey(panel.selected), row: panel.selectedRow, view: {...panel.view}});
  }
  function back() {
    const entry = history.pop();
    if (!entry) { flash('Nothing to go back to'); return; }
    const index = indexOfKey(entry.key);
    if (index < 0) { back(); return; }
    panel.view = {...entry.view}; selectCard(index, {reveal: false, row: entry.row});
  }
  /** Goes to the caller that reached this card most often. */
  function toCaller(index) {
    let best = -1;
    for (const e of panel.display.ins[index]) if (panel.display.edges[e].from !== index && (best < 0 || panel.display.edges[e].count > panel.display.edges[best].count)) best = e;
    if (best < 0) { flash('No recorded caller'); return; }
    remember();
    const caller = panel.display.edges[best].from;
    selectCard(caller, {row: card(caller).rows.findIndex(row => row.edge === best)});
  }
  /** J and K step through the selected card's calls, paging with them. */
  function stepRow(direction) {
    if (panel.selected < 0) return;
    const count = card(panel.selected).rows.length;
    if (!count) return;
    const next = panel.selectedRow < 0 ? (direction > 0 ? firstRow(panel.selected) : Math.min(count, firstRow(panel.selected) + FLOW_GRAPH_CARD.page) - 1) : Math.max(0, Math.min(count - 1, panel.selectedRow + direction));
    if (next === panel.selectedRow) return;
    selectCard(panel.selected, {reveal: false, focusPaths: false, row: next});
  }
  function copy(text, what) {
    if (!text) return;
    const clipboard = globalThis.navigator?.clipboard;
    if (!clipboard?.writeText) { flash(`Copy is not available here. ${what}: ${text}`, 'error'); return; }
    clipboard.writeText(text).then(() => flash(`Copied ${what.toLowerCase()}`), () => flash(`Could not copy the ${what.toLowerCase()}`, 'error'));
  }

  // Find ---------------------------------------------------------------------
  /** Find runs in the pipeline over every card's names, file, host, folded
   * members and requests; its answer applies to the fold it was made for. */
  function applyFilter() {
    const needle = filter.value.trim();
    find.hidden = !needle;
    if (!needle || !panel.display?.nodes.length) { panel.findJob = 0; landMatches([]); return; }
    panel.findJob = ++panel.jobs;
    matchLabel.textContent = 'finding…';
    pipeline.send({op: 'find', id: panel.findJob, needle});
  }
  function landFind({fold, matches: found}) {
    // A Find of another fold runs again when the fold on screen lands.
    if (fold === panel.shownFold) landMatches(Array.from(found));
  }
  function landMatches(list) {
    panel.matches = list; panel.matchSet = new Set(list); panel.matchIndex = -1;
    renderMatches(); requestDraw();
  }
  function renderMatches() {
    matchLabel.textContent = !panel.matches.length ? 'no matches' : panel.matchIndex < 0 ? `${panel.matches.length.toLocaleString()} ${panel.matches.length === 1 ? 'match' : 'matches'}` : `${(panel.matchIndex + 1).toLocaleString()} of ${panel.matches.length.toLocaleString()}`;
  }
  function stepMatch(direction) {
    if (!panel.matches.length) return;
    panel.matchIndex = (panel.matchIndex + direction + panel.matches.length) % panel.matches.length;
    renderMatches();
    // A match is shown at reading size, and the other matches stay undimmed.
    selectCard(panel.matches[panel.matchIndex], {reveal: false}); centerOn(panel.matches[panel.matchIndex]);
  }
  let filterTimer = 0;
  filter.addEventListener('input', () => { clearTimeout(filterTimer); filterTimer = setTimeout(applyFilter, 120); });
  filter.addEventListener('keydown', event => {
    if (event.key === 'Enter' && panel.matches.length) { event.preventDefault(); stepMatch(event.shiftKey ? -1 : 1); }
    else if (event.key === 'Escape' && filter.value) { event.stopPropagation(); filter.value = ''; applyFilter(); }
  });

  return {renderSelection, selectCard, clearSelection, setLineage, renderLineageButton, requestLineage, landLineage, drawLineageOf, cardKey,
    currentInfo, notify, modelIndexOfKey, indexOfKey, selectKey, findMark, showRequest, hostLightRequest, setMark, toggleChain, lightRequest, canOpen,
    activate, follow, back, toCaller, stepRow, copy, applyFilter, landFind, stepMatch};
}
