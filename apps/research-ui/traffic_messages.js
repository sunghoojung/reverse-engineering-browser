/* A WebSocket in Traffic (protocol/native-websocket-v1.md): how it stands in
 * words, its facts on the General tab, and the Messages tab, which lists what
 * was sent and received in order and shows one message whole. The backend reads
 * the logs; captured text is only ever assigned to textContent. */

const TRAFFIC_SOCKET_REFUSALS = Object.freeze({
  content_security_policy: 'the page\'s Content Security Policy forbids it',
  mixed_content: 'a secure page may not open an insecure WebSocket (mixed content)',
  subresource_filter: 'the browser\'s filter for abusive ads forbids it',
  too_many_sockets: 'the page or its site had too many WebSockets open'});
const TRAFFIC_SOCKET_CODES = Object.freeze({1000: 'normal', 1001: 'going away', 1002: 'protocol error', 1003: 'type of data not accepted',
  1005: 'no code was sent', 1006: 'no closing handshake', 1007: 'not valid text', 1008: 'against a policy', 1009: 'message too big',
  1010: 'extension missing', 1011: 'server error', 1012: 'server restarts', 1013: 'try again later', 1015: 'TLS failed'});

// How a connection stands, in one sentence. `shields` is the row's.
function trafficSocketState(socket, shields = null) {
  const code = Number.isInteger(socket.code) ? ` with code ${socket.code}${TRAFFIC_SOCKET_CODES[socket.code] ? ` (${TRAFFIC_SOCKET_CODES[socket.code]})` : ''}` : '';
  const error = socket.net_error ? `: ${trafficNetError(socket.net_error)}` : '';
  if (socket.state === 'refused') return `Refused in the page: ${TRAFFIC_SOCKET_REFUSALS[socket.refusal] ?? 'its own security forbids it'}. The browser was never asked.`;
  if (socket.state === 'connecting') return socket.closer === 'still_open' ? 'Still connecting when the capture ended.'
    : 'Connecting. No answer of the server is recorded.';
  if (socket.state === 'open') return 'Open. No end is recorded.';
  if (socket.state === 'still_open') return 'Still open when the capture ended.';
  if (socket.state === 'failed') {
    if (shields === 'blocked') return 'Blocked by Shields. The request never reached the server.';
    if (socket.closer === 'browser') return `Refused by the browser${error}.`;
    if (socket.closer === 'page') return 'Given up by the page before it opened.';
    if (socket.closer === 'page_gone') return 'Never opened: its page went away first.';
    return socket.handshake_status ? `Refused by the server with HTTP ${socket.handshake_status}${error}.` : `Never opened${error}.`;
  }
  const unclean = socket.clean === false && ['page', 'server'].includes(socket.closer) ? ', and the page was told wasClean false' : '';
  return `${{page: 'Closed by the page', server: 'Closed by the server', network: 'Connection lost', page_gone: 'Ended when its page went away',
    browser: 'Ended by the browser'}[socket.closer] ?? 'Closed'}${code}${unclean}${socket.closer === 'network' ? error : ''}.`;
}

// Why a message, or part of one, is not there.
const TRAFFIC_MESSAGE_REASONS = Object.freeze({
  not_kept: 'this session records sizes, not contents', captured_cut: 'the capture ended before it was stored whole',
  record_missing: 'the record of this part of the log is gone', not_in_store: 'the browser sent this part of the log, but it is not in the session folder',
  artifact_unavailable: 'file storage was not available', transfer_refused: 'the transfer to file storage was full',
  disk_reserve: 'storing it would have left too little free disk', sensitive_capture_disabled: 'file storage was not started for page contents',
  file_damaged: 'the stored file is damaged', other_content: 'the stored file is not this log', log_malformed: 'this part of the log is not readable',
  log_damaged: 'this part of the log is damaged', unfinished: 'the connection or the capture ended before the rest of it came'});
function trafficMessageReason(reason) {
  return TRAFFIC_MESSAGE_REASONS[reason] ?? String(reason ?? 'no reason is recorded').replaceAll('_', ' ');
}

// What the connection lacks, or null: how many messages, or that only sizes or totals are known.
function trafficSocketGap(socket, incomplete = null) {
  if (incomplete) return incomplete;
  const {sent, received} = socket;
  const lost = sent.lost + received.lost;
  if (lost) return `${countText(lost, 'message')} not stored whole (${sent.lost.toLocaleString('en-US')} sent, ${received.lost.toLocaleString('en-US')} received). The list says where and why.`;
  if (socket.contents === 'sizes_only') return 'This session records the size and time of each message, not what it held.';
  return null;
}

// The identity the WebSocket reads take, from the index row or the row's own records.
function trafficSocketIdentity(request) {
  const root = request?.indexRow?.root ?? (typeof requestRootEvent === 'function' ? requestRootEvent(request) : null);
  if (!root) return null;
  return {session_id: String(root.session_id), request_id: String(root.request_id), process_id: String(root.process_id)};
}

function trafficMessageBytes(count) {
  return count === null || count === undefined ? 'not known' : trafficByteCount(count);
}

// `decode(bytes, description)` hands a message to the Tools screen.
function createTrafficMessages({fetcher = (input, init) => fetch(input, init), readable = () => true, onChange = () => {}, decode = null,
  layouts, request: layoutRequest} = {}) {
  let shown = null, filterTimer = 0, revision = 0, chosen = null, bodyTicket = 0, grown = false;
  const filter = {q: '', direction: 'all', opcode: 'all'};
  const nodes = {};
  // The connection read, one for the General and the Messages tab.
  const connection = {key: null, status: 'idle', answer: null, etag: null, error: null, facts: null, running: null, again: false};
  let list = null, body = null, answer = null, searching = null;

  const api = (route, identity, parameters = {}) => `/api/websocket${route}?${new URLSearchParams({...identity, ...parameters})}`;
  async function json(url, signal, etag = null) {
    const response = await fetcher(url, {cache: 'no-store', signal, headers: etag ? {'If-None-Match': etag} : {}});
    if (response.status === 304) return {unchanged: true};
    const value = await response.json().catch(() => null);
    if (!response.ok || !value) throw new Error(typeof value?.error === 'string' ? value.error : `the backend returned HTTP ${response.status}`);
    return {value, etag: response.headers.get('ETag')};
  }

  // Reads the connection when it is another one, or may have changed.
  function readConnection(request, force = false) {
    const identity = trafficSocketIdentity(request), key = identity && JSON.stringify(identity);
    const facts = JSON.stringify(request?.socket ?? null);
    if (connection.key !== key) {
      connection.running?.abort();
      Object.assign(connection, {key, status: key ? 'loading' : 'none', answer: null, etag: null, error: null, facts: null, running: null, again: false});
    }
    if (!key || !readable()) { if (!readable()) connection.status = 'unavailable'; return; }
    if (!force && connection.facts === facts && connection.status !== 'idle') return;
    connection.facts = facts;
    if (connection.running) { connection.again = true; return; }
    const controller = connection.running = new AbortController();
    json(api('', identity), controller.signal, connection.etag).then(({value, etag, unchanged}) => {
      if (connection.running !== controller) return;
      if (!unchanged) Object.assign(connection, {answer: value, etag});
      Object.assign(connection, {status: 'ready', error: null});
    }, error => {
      if (connection.running !== controller) return;
      // The next poll reads it again (`refresh`), not the next time it is drawn.
      Object.assign(connection, {status: connection.answer ? 'ready' : 'failed', error: String(error?.message ?? error), etag: null});
    }).finally(() => {
      if (connection.running !== controller) return;
      connection.running = null;
      if (connection.again) { connection.again = false; readConnection(request, true); }
      onChange();
    });
  }

  const socketOf = request => connection.answer?.request?.socket ?? request?.socket ?? null;
  const settled = socket => (Boolean(socket?.closer) || socket?.state === 'refused') && connection.answer?.index?.complete !== false;

  // The reason of each close, whoever gave it, once.
  function reasons() {
    const said = new Set();
    for (const entry of connection.answer?.connection?.ending?.entries ?? []) if (entry.reason) said.add(entry.reason);
    return [...said];
  }

  // General tab --------------------------------------------------------------
  function renderFacts(container, request) {
    let section = container.querySelector('.traffic-socket');
    if (request?.type !== 'socket') { section?.remove(); return; }
    readConnection(request);
    const socket = socketOf(request), detail = connection.answer?.connection ?? null;
    const rows = [];
    if (!socket) rows.push(['State', connection.status === 'loading' ? 'Reading the connection…'
      : connection.status === 'unavailable' ? 'Read from the local backend, which this view does not have.'
      : connection.error ? `Not read: ${connection.error}.` : connection.answer?.incomplete ?? 'The browser has no record of this connection.', 'prose']);
    else {
      const direction = ({messages, bytes, wire_bytes: wire}) =>
        `${countText(messages, 'message')}, ${trafficByteCount(bytes)}${wire === null || wire === bytes ? '' : ` (${trafficByteCount(wire)} on the wire)`}`;
      rows.push(['State', trafficSocketState(socket, request.shields), 'prose']);
      for (const reason of reasons()) rows.push(['Reason', reason, 'value']);
      if (detail?.handshake) {
        const {subprotocols_asked: asked, subprotocol_length: length, extensions, extensions_cut: cut} = detail.handshake;
        rows.push(['Sub-protocol', length ? 'Chosen by the server: see Sec-WebSocket-Protocol in Headers.' : asked ? `${countText(asked, 'was', 'were')} asked for, none chosen.` : 'None', 'prose'],
          ['Extensions', extensions ? `${extensions}${cut ? '…' : ''}` : 'None', extensions ? 'value' : 'prose']);
      }
      rows.push(['Sent', direction(socket.sent), 'value'], ['Received', direction(socket.received), 'value']);
      if (detail?.control_frames !== null && detail?.control_frames !== undefined) rows.push(['Ping and pong', countText(detail.control_frames, 'frame'), 'value']);
      const gap = trafficSocketGap(socket, connection.answer?.incomplete);
      if (gap) rows.push(['Not stored', gap, 'prose']);
    }
    const key = JSON.stringify(rows);
    if (section?.dataset.renderKey === key) return;
    const next = trafficNode('section', 'traffic-general traffic-socket');
    next.dataset.renderKey = key;
    next.append(trafficNode('h2', '', 'WebSocket'), ...rows.map(([label, value, kind]) => {
      const row = trafficNode('div', 'traffic-general-row'), text = trafficNode('span', 'traffic-general-value', value);
      text.dataset.kind = kind;
      row.append(trafficNode('span', '', label), text);
      return row;
    }));
    if (section) section.replaceWith(next); else container.querySelector('.traffic-general')?.after(next);
  }

  // Messages tab ------------------------------------------------------------
  const filtering = () => filter.q !== '' || filter.direction !== 'all' || filter.opcode !== 'all';
  const parameters = () => ({...(filter.q ? {q: filter.q} : {}), ...(filter.direction === 'all' ? {} : {direction: filter.direction}),
    ...(filter.opcode === 'all' ? {} : {opcode: filter.opcode})});
  const keyOf = item => item.not_stored ? `gap:${item.position}` : `${item.direction}:${item.number}`;

  // Positions `from` to `from + count` of the list. A run that is not stored is
  // one item of the answer and one row for each message it holds.
  async function readRows(from, count, signal) {
    const identity = shown.identity, rows = new Array(count).fill(undefined);
    let next = from;
    while (next !== null && next < from + count) {
      const at = next;
      const {value} = await json(api('/messages', identity, {...parameters(), offset: String(at), limit: String(from + count - at)}), signal);
      take(value);
      // A row is a place in the log, or with a filter one among the matches. An
      // item that is not stored stands for a run of them.
      let place = at;
      for (const item of value.messages) {
        const run = item.not_stored ? item.not_stored.sent.count + item.not_stored.received.count : 1;
        if (!filtering()) place = item.position;
        for (let step = Math.max(0, from - place); step < run && place + step < from + count; step += 1) {
          rows[place + step - from] = item.not_stored ? {...item, position: item.position + step, run: item.position} : item;
        }
        place += run;
      }
      next = value.next_offset === null || value.next_offset <= at ? null : value.next_offset;
      // A search that stopped for its time is asked again by `search` below.
      if (value.search && !value.search.complete && next !== null && next >= value.matching) next = null;
    }
    return rows;
  }

  // What every answer says beside its rows.
  function take(value) {
    answer = {total: value.total, matching: value.matching, search: value.search, socket: value.socket, incomplete: value.incomplete, index: value.index};
    showCount();
  }

  // The size of the list first, then its rows as they come near the view. A
  // filter goes on until the whole log is searched, in calls of two seconds.
  async function open(again = false) {
    searching?.abort();
    const controller = searching = new AbortController(), identity = shown.identity, at = ++revision;
    nodes.error.hidden = true;
    let offset = 0, first = !again, before = null;
    try {
      for (;;) {
        const {value} = await json(api('/messages', identity, {...parameters(), offset: String(offset), limit: '1', preview_bytes: '0'}), controller.signal);
        if (at !== revision) return;
        take(value);
        if (first) list.reset(value.matching, {key: chosen?.key ?? null}); else list.grow(value.matching, {again: again && offset === 0});
        first = false;
        showEmpty();
        if (!value.search || value.search.complete) break;
        const reached = [value.search.searched_segments, value.search.searched, value.matching].join();
        if (reached === before) throw new Error('the search does not get any further');
        before = reached;
        offset = value.matching;
      }
    } catch (error) {
      if (controller.signal.aborted || at !== revision) return;
      nodes.error.hidden = false;
      nodes.errorText.textContent = `The messages were not read: ${String(error?.message ?? error).replace(/\.$/, '')}.`;
      showEmpty();
    } finally {
      if (searching === controller) {
        searching = null;
        showCount();
        if (grown) { grown = false; void open(true); }
      }
    }
  }

  function showCount() {
    if (!nodes.count) return;
    const {total = 0, matching = 0, search = null} = answer ?? {};
    const count = value => value.toLocaleString('en-US');
    nodes.count.textContent = !answer ? '' : !filtering() ? countText(total, 'message')
      : `${count(matching)} of ${countText(total, 'message')}${search && !search.complete ? ` · searched ${total ? Math.floor(100 * search.searched / total) : 0}%` : ''}${
        search?.not_judged ? ` · ${countText(search.not_judged, 'message')} not searched: not stored` : ''}`;
  }

  // Why the list has no row, when it has none.
  function showEmpty() {
    const socket = answer?.socket ?? socketOf(shown.request);
    const none = answer && answer.matching === 0 && !searching?.signal.aborted;
    let text = '';
    if (none && filtering() && answer.total) text = !answer.search || answer.search.complete ? 'No message matches the filter.' : nodes.error.hidden ? 'Searching…' : '';
    else if (none) text = answer.incomplete ?? (!socket ? 'The browser has no record of this connection.'
      : ['failed', 'refused'].includes(socket.state) || socket.state === 'connecting' && socket.closer ? 'It never opened, so no message was sent or received.'
      : ['open', 'connecting'].includes(socket.state) ? 'No message is stored yet.'
      : socket.sent.messages + socket.received.messages ? 'Its messages are not stored.' : 'It closed without a message.');
    nodes.empty.textContent = text;
    nodes.empty.hidden = !text;
    nodes.table.hidden = Boolean(text) || !answer;
  }

  function fillRow(row, item) {
    const cell = (className, text, title) => { const node = trafficNode('span', className, text); if (title) node.title = title; row.append(node); return node; };
    row.dataset.direction = item.direction ?? 'none';
    if (item.not_stored) {
      const {sent, received} = item.not_stored;
      const why = `Not stored: ${trafficMessageReason(item.missing)}`;
      cell('traffic-message-direction', '–');
      cell('traffic-message-preview is-missing', why);
      row.title = `${why}. ${countText(sent.count, 'sent message')} and ${countText(received.count, 'received message')} are missing here.`;
      row.setAttribute('aria-label', why);
      return;
    }
    const sent = item.direction === 'sent', cut = !item.complete && item.missing !== 'not_kept';
    cell('traffic-message-direction', sent ? '↑' : '↓', sent ? 'Sent by the page' : 'Received from the server');
    const text = item.preview?.encoding === 'hex' ? (item.preview.text.match(/../g) ?? []).join(' ') : item.preview?.text;
    const preview = cell('traffic-message-preview');
    if (cut) preview.append(trafficNode('span', 'traffic-message-cut', 'Cut'));
    preview.append(item.length === 0 ? trafficNode('span', 'is-missing', cut ? 'No byte of it came' : 'Empty message')
      : text ? `${text}${item.preview.whole ? '' : '…'}` : trafficNode('span', 'is-missing', item.preview ? 'Content not stored' : 'Content not recorded'));
    if (cut) preview.title = `${item.missing === 'unfinished' ? `${trafficByteCount(item.length)} of it came` : `${trafficByteCount(item.stored_length)} of ${trafficByteCount(item.length)} are stored`}: ${trafficMessageReason(item.missing)}.`;
    cell('traffic-message-type', item.opcode === 'text' ? 'Text' : 'Binary');
    cell('traffic-message-size', trafficBytesLabel(item.length), `${trafficByteCount(item.length)}\nOn the wire: ${trafficMessageBytes(item.wire_length)}`);
    const time = trafficMessageTime(item);
    cell('traffic-message-time', time, `${item.time_ns} ns on the capture's clock`);
    row.setAttribute('aria-label', `${sent ? 'Sent' : 'Received'} ${item.opcode} message ${item.number}, ${trafficByteCount(item.length)}, ${time}${cut ? ', cut' : ''}${text ? `: ${text.slice(0, 200)}` : ''}`);
  }

  // Since the page asked for the connection, to the millisecond however long it is open.
  function trafficMessageTime(item) {
    const from = shown.request.firstTimestamp;
    if (typeof from !== 'bigint') return '–';
    const passed = Number(BigInt(item.time_ns) - from) / 1e6;
    const time = Math.abs(passed);
    return `${passed < 0 ? '−' : '+'}${time < 1000 ? trafficTimeLabel(time) : `${(time / 1000).toFixed(3)} s`}`;
  }

  // One message ---------------------------------------------------------------
  function choose(item) {
    if (chosen?.key === keyOf(item) && chosen.item.stored_length === item.stored_length && chosen.item.missing === item.missing && chosen.status !== 'cancelled') return;
    chosen?.controller?.abort();
    if (item.not_stored) { chosen = {key: keyOf(item), item, status: 'missing'}; bodyTicket += 1; drawMessage(); return; }
    chosen = {key: keyOf(item), item, status: 'loading', part: 0, received: 0, controller: new AbortController()};
    drawMessage();
    const ticket = ++bodyTicket;
    // A key held down passes many messages: only the one it stops at is read.
    setTimeout(() => { if (ticket === bodyTicket && chosen?.key === keyOf(item)) void readMessage(chosen, 0); }, chosen.item.length > 65536 ? 120 : 40);
  }

  // The stored bytes from `offset` on, up to the first ones that are missing.
  async function readMessage(entry, offset) {
    const {item, controller} = entry, identity = shown.identity;
    const named = {direction: item.direction, number: String(item.number)};
    let painted = Date.now();
    const current = () => chosen === entry && !controller.signal.aborted;
    Object.assign(entry, {status: 'loading', offset, received: 0});
    drawMessage();
    try {
      if (item.length && !item.preview) { entry.status = 'not_kept'; return; }
      const response = await fetcher(api('/message/content', identity, {...named, offset: String(offset)}), {cache: 'no-store', signal: controller.signal});
      if (!response.ok) throw new Error((await response.json().catch(() => null))?.error ?? `the backend returned HTTP ${response.status}`);
      const bytes = await sourceFactsReadBytes(response, item.length - offset, controller.signal, received => {
        entry.received = received;
        if (Date.now() - painted < 100 || !current()) return;
        painted = Date.now();
        drawMessage();
      });
      if (!current()) return;
      Object.assign(entry, {bytes, end: offset + bytes.length, hole: null, next: null});
      if (entry.end < item.length) {
        const {value} = await json(api('/message', identity, {...named, offset: String(entry.end), length: '1', encoding: 'hex'}), controller.signal);
        if (!current()) return;
        entry.hole = value.holes?.find(hole => hole.offset === entry.end) ?? null;
        entry.next = value.next_offset;
      }
      entry.status = 'ready';
    } catch (error) {
      if (chosen !== entry) return;
      Object.assign(entry, controller.signal.aborted ? {status: 'cancelled'} : {status: 'failed', error: String(error?.message ?? error).replace(/\.$/, '')});
    } finally {
      if (chosen === entry) drawMessage();
    }
  }

  function closeMessage(focus = true) {
    chosen?.controller?.abort();
    chosen = null;
    bodyTicket += 1;
    list.keep(null);
    drawMessage();
    if (focus) list.box.focus({preventScroll: true});
  }

  function drawMessage() {
    const pane = nodes.message;
    if (!pane) return;
    nodes.split.dataset.open = String(Boolean(chosen));
    pane.hidden = !chosen;
    const active = pane.contains(document.activeElement) ? document.activeElement.dataset.control : null;
    const caret = active === 'find' ? document.activeElement.selectionStart : null;
    const code = pane.querySelector('.traffic-response-code');
    const scroll = code && pane.dataset.key === chosen?.key ? {top: code.scrollTop, left: code.scrollLeft} : null;
    body.release();
    pane.replaceChildren();
    if (!chosen) { pane.dataset.key = ''; return; }
    const {item, status} = chosen;
    pane.dataset.key = chosen.key;
    const head = trafficNode('div', 'traffic-message-head');
    const button = (control, label, name, act, disabled = false) => {
      const node = trafficNode('button', 'secondary-button', label);
      Object.assign(node, {type: 'button', title: name});
      node.setAttribute('aria-label', name);
      node.setAttribute('aria-disabled', String(disabled));
      node.dataset.control = control;
      node.addEventListener('click', () => { if (!disabled) act(); });
      return node;
    };
    const count = answer?.matching ?? 0;
    const title = item.not_stored ? 'Not stored'
      : `${item.direction === 'sent' ? 'Sent' : 'Received'} message ${item.number.toLocaleString('en-US')}`;
    const facts = item.not_stored ? '' : [item.opcode, trafficByteCount(item.length), item.wire_length !== null && item.wire_length !== item.length ? `${trafficByteCount(item.wire_length)} on the wire` : '',
      trafficMessageTime(item)].filter(Boolean).join(' · ');
    const heading = trafficNode('h2', '', title);
    head.append(heading, trafficNode('span', 'traffic-message-facts', facts),
      button('previous', '↑', 'Previous message', () => step(-1), list.selected() <= 0), button('next', '↓', 'Next message', () => step(1), list.selected() >= count - 1),
      button('close', '×', 'Close the message (Escape)', () => closeMessage()));
    pane.append(head);
    const note = text => pane.append(trafficNode('p', 'traffic-body-note', text));
    if (item.missing === 'unfinished') note(`Cut after ${trafficByteCount(item.length)}: ${trafficMessageReason(item.missing)}.`);
    if (status === 'missing') {
      const {sent, received} = item.not_stored;
      const range = (name, {first, count: held}) => held ? `${name} ${held === 1 ? `message ${first.toLocaleString('en-US')}` : `messages ${first.toLocaleString('en-US')} to ${(first + held - 1).toLocaleString('en-US')}`}` : '';
      note(`${[range('Sent', sent), range(sent.count ? 'received' : 'Received', received)].filter(Boolean).join(' and ')} ${sent.count + received.count === 1 ? 'is' : 'are'} not stored: ${trafficMessageReason(item.missing)}.`);
    } else if (status === 'not_kept') note('This session records the size and time of each message, not what it held.');
    else if (status === 'failed') note(`The message could not be read: ${chosen.error}.`);
    else if (status === 'cancelled') note('Reading the message was cancelled.');
    else if (status === 'loading') { if (chosen.received) note(`Reading the message: ${trafficByteCount(chosen.received)} of ${trafficByteCount(item.length)}…`); }
    else {
      const {bytes, offset, end, hole, next} = chosen;
      if (offset || end < item.length) {
        note(`${bytes.length ? `Bytes ${offset.toLocaleString('en-US')} to ${(end - 1).toLocaleString('en-US')} of ${trafficByteCount(item.length)} are shown` : 'None of its bytes are stored here'}.${
          end < item.length ? ` ${hole?.length ? `The next ${trafficByteCount(hole.length)} are` : 'What follows is'} not stored: ${trafficMessageReason(hole?.reason ?? item.missing)}.` : ''}`);
      }
      const parts = trafficNode('div', 'traffic-hex-pager');
      if (offset) parts.append(button('part-first', 'First part', 'Show the message from its start', () => void readMessage(chosen, 0)));
      if (next !== null && next !== undefined) parts.append(button('part-next', 'Next part', `Show the message from byte ${next.toLocaleString('en-US')}`, () => void readMessage(chosen, next)));
      if (parts.childNodes.length) pane.append(parts);
      if (item.length === 0 && item.complete) note('The message is empty.');
      else if (bytes.length) {
        const json = item.opcode === 'text' && trafficMessageIsJson(chosen);
        pane.append(...body.nodes(pane, {kind: 'websocket_message', mime_type: json ? 'application/json' : 'text/plain', url: ''},
          {key: `${shown.key}:${chosen.key}:${offset}`, bytes, binary: item.opcode !== 'text'}, end < item.length || offset > 0));
      }
    }
    if (status === 'loading' && item.length > 65536) pane.append(button('cancel', 'Cancel', 'Stop reading the message', () => chosen.controller.abort()));
    if (['failed', 'cancelled'].includes(status)) pane.append(button('read', 'Read the message', 'Read the message again', () => {
      chosen.controller = new AbortController();
      void readMessage(chosen, chosen.offset ?? 0);
    }));
    const drawn = scroll && pane.querySelector('.traffic-response-code');
    if (drawn) { drawn.scrollTop = scroll.top; drawn.scrollLeft = scroll.left; }
    if (active) {
      const control = pane.querySelector(`[data-control="${active}"]`) ?? (active === 'cancel' ? pane.querySelector('[data-control="read"], .traffic-response-code') : null) ?? list.box;
      control.focus({preventScroll: true});
      if (caret !== null) control.setSelectionRange?.(caret, caret);
    }
    body.showFind();
  }

  // Its text reads as JSON: an object or a list that parses, read once.
  function trafficMessageIsJson(entry) {
    if (entry.json === undefined || entry.jsonOffset !== entry.offset) {
      entry.jsonOffset = entry.offset;
      try { const text = new TextDecoder().decode(entry.bytes); entry.json = /^\s*[[{]/.test(text) && Boolean(JSON.parse(text)); } catch { entry.json = false; }
    }
    return entry.json;
  }

  function step(by) {
    list.select(list.selected() + by);
  }

  function openInTools() {
    const {item, bytes, offset, end} = chosen;
    const part = offset || end < item.length ? `, bytes ${offset} to ${end - 1} of ${item.length}` : '';
    decode(bytes, `${item.direction === 'sent' ? 'Sent' : 'Received'} WebSocket message ${item.number} of request ${shown.request.id}${part}.`, shown.request);
  }

  function build(container) {
    const layoutsOf = createCodeLayouts({request: layoutRequest, layouts, onChange: () => { if (chosen?.status === 'ready') drawMessage(); }});
    body = createTrafficBodyView({layouts: layoutsOf, onChange: drawMessage, label: 'Message', pretty: true,
      actions: () => decode ? [['open-in-tools', 'Open in Tools', 'Put these bytes into the Decoder', openInTools]] : []});
    list = createTrafficMessageList({label: 'Messages', read: readRows, fill: fillRow, keyOf, onSelect: choose,
      onError: error => { nodes.error.hidden = false; nodes.errorText.textContent = `Some messages were not read: ${String(error?.message ?? error).replace(/\.$/, '')}.`; }});
    nodes.state = trafficNode('p', 'traffic-message-state');
    nodes.state.setAttribute('role', 'status');
    nodes.totals = trafficNode('p', 'traffic-message-totals');
    nodes.gap = trafficNode('p', 'traffic-message-gap');
    const tools = trafficNode('div', 'traffic-message-tools');
    const input = nodes.filter = document.createElement('input');
    Object.assign(input, {type: 'search', className: 'traffic-response-find', placeholder: 'Filter: text in a message', maxLength: 1024});
    input.setAttribute('aria-label', 'Filter messages by text');
    input.addEventListener('input', () => {
      clearTimeout(filterTimer);
      filterTimer = setTimeout(() => { if (filter.q !== input.value) { filter.q = input.value; void open(); } }, 200);
    });
    const group = trafficNode('div', 'traffic-payload-toggle');
    group.setAttribute('role', 'group');
    group.setAttribute('aria-label', 'Direction');
    for (const [value, label] of [['all', 'All'], ['sent', 'Sent'], ['received', 'Received']]) {
      const button = trafficNode('button', 'secondary-button', label);
      button.type = 'button';
      button.dataset.direction = value;
      button.setAttribute('aria-pressed', String(filter.direction === value));
      button.addEventListener('click', () => {
        if (filter.direction === value) return;
        filter.direction = value;
        for (const node of group.children) node.setAttribute('aria-pressed', String(node === button));
        void open();
      });
      group.append(button);
    }
    const type = document.createElement('select');
    type.className = 'traffic-message-type-filter';
    type.setAttribute('aria-label', 'Type of message');
    for (const [value, label] of [['all', 'All types'], ['text', 'Text'], ['binary', 'Binary']]) {
      const option = trafficNode('option', '', label);
      option.value = value;
      type.append(option);
    }
    type.addEventListener('change', () => { filter.opcode = type.value; void open(); });
    nodes.count = trafficNode('span', 'traffic-message-count');
    nodes.count.setAttribute('role', 'status');
    tools.append(input, group, type, nodes.count);
    nodes.error = trafficNode('div', 'traffic-message-error');
    nodes.errorText = trafficNode('span');
    const retry = trafficNode('button', 'secondary-button', 'Read again');
    retry.type = 'button';
    retry.addEventListener('click', () => { readConnection(shown.request, true); void open(true); });
    nodes.error.setAttribute('role', 'alert');
    nodes.error.hidden = true;
    nodes.error.append(nodes.errorText, retry);
    nodes.split = trafficNode('div', 'traffic-message-split');
    nodes.table = trafficNode('div', 'traffic-message-table');
    const head = trafficNode('div', 'traffic-message-row traffic-message-columns');
    head.setAttribute('aria-hidden', 'true');
    for (const [name, label] of [['direction', ''], ['preview', 'Message'], ['type', 'Type'], ['size', 'Size'], ['time', 'Time']]) head.append(trafficNode('span', `traffic-message-${name}`, label));
    nodes.table.append(head, list.box);
    nodes.empty = trafficNode('p', 'traffic-message-empty');
    nodes.empty.hidden = true;
    nodes.message = trafficNode('section', 'traffic-message');
    nodes.message.setAttribute('aria-label', 'Selected message');
    nodes.message.hidden = true;
    nodes.split.append(nodes.table, nodes.empty, nodes.message);
    // Escape closes the message first, and only then the request.
    nodes.split.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || !chosen) return;
      event.preventDefault();
      event.stopPropagation();
      closeMessage();
    });
    container.replaceChildren(nodes.state, nodes.totals, nodes.gap, tools, nodes.error, nodes.split);
  }

  function renderHead() {
    const {request} = shown, socket = socketOf(request);
    const set = (node, text) => { if (node.textContent !== text) node.textContent = text; node.hidden = !text; };
    set(nodes.state, socket ? `${trafficSocketState(socket, request.shields)}${reasons().map(reason => ` Reason: ${reason}`).join('')}`
      : connection.status === 'loading' ? 'Reading the connection…' : connection.error ? `The connection was not read: ${connection.error}.` : '');
    nodes.state.dataset.state = socket?.state ?? '';
    set(nodes.totals, socket && !['failed', 'refused'].includes(socket.state)
      ? `Sent ${countText(socket.sent.messages, 'message')}, ${trafficBytesLabel(socket.sent.bytes)} · Received ${countText(socket.received.messages, 'message')}, ${trafficBytesLabel(socket.received.bytes)}` : '');
    set(nodes.gap, socket ? trafficSocketGap(socket, connection.answer?.incomplete) ?? '' : '');
  }

  function render(container, request) {
    if (!request) { container.replaceChildren(trafficNode('div', 'exchange-no-selection', 'Select a request to inspect its messages.')); shown = null; return; }
    if (!nodes.split || !container.contains(nodes.split)) build(container);
    const identity = trafficSocketIdentity(request), key = JSON.stringify([request.id, identity]);
    const other = shown?.key !== key;
    const facts = JSON.stringify(connection.answer?.request?.socket ?? null);
    const changed = !other && shown.facts !== facts;
    if (other) {
      searching?.abort();
      revision += 1;
      searching = answer = null;
      grown = false;
      if (chosen) { chosen.controller?.abort(); chosen = null; }
    }
    shown = {request, identity, key, facts};
    readConnection(request);
    renderHead();
    if (other) {
      list.reset(0);
      drawMessage();
      nodes.empty.hidden = nodes.table.hidden = true;
      if (!readable() || !identity) {
        nodes.empty.textContent = readable() ? 'This row names no connection.' : 'Messages are read from the local backend, which this view does not have.';
        nodes.empty.hidden = false;
      } else void open();
    // Its totals moved: more messages are stored, or it ended.
    } else if (changed && identity && readable()) { if (searching) grown = true; else void open(true); }
  }

  return {render, renderFacts,
    // After each poll: a connection that has not ended may have gone on.
    refresh(request) {
      if (request?.type === 'socket' && (!settled(socketOf(request)) || connection.error)) readConnection(request, true);
    }};
}
