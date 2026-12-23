/* The Traffic list: sort orders, the 500-row read block and the rows mounted
 * near the view, request index rows in the row shape, selection, Failed
 * counts and URL/method/status/name search. Cells are traffic_view.js's. */

// One 500-row block is read at a time; only its rows near the view are mounted, with spacers for the rest.
const TRAFFIC_ROW_LIMIT = 500;
const TRAFFIC_ROW_MARGIN = 100;
const TRAFFIC_ROW_OVERSCAN = 8;
// Rows mounted when the list has no measured height, such as while hidden.
const TRAFFIC_ROW_UNMEASURED = 40;
function trafficTimeValue(request) {
  if (typeof request.time === 'number' && Number.isFinite(request.time)) return request.time;
  const milliseconds = /^(\d+(?:\.\d+)?) ms$/.exec(String(request.time));
  return milliseconds && Number.isFinite(Number(milliseconds[1])) ? Number(milliseconds[1]) : null;
}
// The order the request index gives texts (protocol/request-index-v2.md): by code
// point, whatever the language of the Mac. UTF-16 writes the code points past
// U+FFFF with units below U+E000, so those units rank last here.
function trafficTextOrder(left, right) {
  const shorter = Math.min(left.length, right.length);
  let at = 0;
  while (at < shorter && left.charCodeAt(at) === right.charCodeAt(at)) at += 1;
  if (at === shorter) return left.length - right.length;
  const rank = unit => unit >= 0xd800 && unit < 0xe000 ? unit + 0x10000 : unit;
  return rank(left.charCodeAt(at)) - rank(right.charCodeAt(at));
}
function trafficSortedRequests(requests, key = 'capture', direction = 1) {
  if (key === 'capture') return direction < 0 ? [...requests].reverse() : requests;
  const value = request => key === 'name' ? trafficTargetParts(request).name
    : key === 'time' ? trafficTimeValue(request)
      : key === 'status' ? /^\d+$/.test(String(request.status)) ? Number(request.status) : null
        : key === 'type' ? trafficTypeLabel(request.type)
          : key === 'size' ? Number.isSafeInteger(request.transferSize) ? request.transferSize : null
            : key === 'start' ? typeof request.firstTimestamp === 'bigint' ? request.firstTimestamp : null
              : key === 'initiator' ? trafficInitiatorLabel(request)
                : key === 'protocol' ? request.protocol ?? null : request.method;
  // Precompute URL/type keys once; stable ties retain evidence order.
  return requests.map((request, index) => {
    const found = value(request), text = found === null || ['number', 'bigint'].includes(typeof found) ? null : String(found);
    return {request, index, value: text ?? found, folded: text?.toLowerCase()};
  }).sort((a, b) => {
    if (a.value === null || b.value === null) return a.value === b.value ? a.index - b.index : a.value === null ? 1 : -1;
    const comparison = typeof a.value === 'number' ? a.value - b.value
      : typeof a.value === 'bigint' ? (a.value < b.value ? -1 : a.value > b.value ? 1 : 0)
        : trafficTextOrder(a.folded, b.folded) || trafficTextOrder(a.value, b.value);
    return comparison * direction || a.index - b.index;
  }).map(entry => entry.request);
}

function trafficWindow(requests, start, anchor = null) {
  const found = anchor === null ? -1 : requests.findIndex(request => request.id === anchor);
  const offset = Math.max(0, Math.min(found < 0 ? start : found, Math.max(0, requests.length - TRAFFIC_ROW_LIMIT)));
  return {start: offset, rows: requests.slice(offset, offset + TRAFFIC_ROW_LIMIT)};
}

function trafficRowHeight(container) {
  const height = container.querySelector('.request-row')?.offsetHeight;
  if (height > 0) container.dataset.rowHeight = String(height);
  return Number(container.dataset.rowHeight) || 28;
}

// Follows the viewport, not the block: a position the block does not hold
// mounts as a placeholder, so a scroll past a held block is never blank.
function trafficMountedRange(container, top, height, total) {
  const first = Math.floor(Math.max(0, top || 0) / height);
  const shown = Math.ceil((container.clientHeight || 0) / height) || TRAFFIC_ROW_UNMEASURED;
  const from = Math.max(0, Math.min(total, first - TRAFFIC_ROW_OVERSCAN));
  return {from, to: Math.max(from, Math.min(total, first + shown + TRAFFIC_ROW_OVERSCAN))};
}

function trafficRowsCover(container) {
  const block = container.trafficBlock;
  if (!block) return true;
  const height = trafficRowHeight(container), total = block.options.total ?? block.requests.length;
  const first = Math.floor((container.scrollTop || 0) / height);
  const last = first + (Math.ceil((container.clientHeight || 0) / height) || TRAFFIC_ROW_UNMEASURED);
  return Math.min(first, total) >= block.from && Math.min(last, total) <= block.to;
}

function remountTrafficRows(container) {
  const block = container.trafficBlock;
  if (block && !trafficRowsCover(container)) renderTrafficRows(container, block.requests, {...block.options, newIds: new Set()});
}

// Moves the read block only when the viewport nears one of its edges.
function trafficBlockStart(container, total, start) {
  const maximum = Math.max(0, total - TRAFFIC_ROW_LIMIT);
  const height = trafficRowHeight(container);
  const first = Math.floor((container.scrollTop || 0) / height);
  const last = first + Math.ceil((container.clientHeight || 0) / height);
  start = Math.min(start, maximum);
  if ((start === 0 || first >= start + TRAFFIC_ROW_MARGIN) &&
      (start >= maximum || last <= start + TRAFFIC_ROW_LIMIT - TRAFFIC_ROW_MARGIN)) return start;
  return Math.max(0, Math.min(maximum, first - 2 * TRAFFIC_ROW_MARGIN));
}

// What a request watch match says, in the debugger sidebar's own words.
function trafficWatchText(watch) {
  if (!watch) return '';
  if (watch.rule !== null) return `Request watch rule ${watch.rule + 1} matched${watch.methodMatched ? ', method too' : ''}`;
  // Without a decode (the polling window carries none, and the index row did
  // not answer) the rule is unknown here, which is not the record lacking one.
  return watch.ruleRead === false ? 'A request watch rule matched (which one is not read here: the request index has not answered for this row)'
    : 'A request watch rule matched (the record names no rule it could decode)';
}

// The request watch rule that matched a row (protocol/request-index-v2.md), in
// the shape requestsFromEvents gives it.
function trafficIndexWatch(watch) {
  if (!watch || typeof watch !== 'object') return null;
  return {sessionId: watch.session_id, processId: watch.process_id, sequenceNumber: watch.sequence_number, frameId: watch.frame_id,
    rule: Number.isInteger(watch.rule) ? watch.rule : null, methodMatched: typeof watch.method_matched === 'boolean' ? watch.method_matched : null,
    ruleRead: true};
}

// A request index row (protocol/request-index-v2.md) in the Traffic row shape.
function trafficIndexRequest(row, origin) {
  return {id: row.id, path: row.path, method: row.method, status: row.status, time: row.time, type: row.type, origin,
    targetKind: row.target_kind, hostOnly: row.target_kind === 'host', failed: row.failed, interrupted: row.interrupted,
    tabId: row.tab_id, tabIds: row.tab_ids, extensionId: row.extension_id ?? null, operation: row.operation,
    tabLink: row.tab_link ?? null, tabReason: row.tab_reason ?? null, initiatorFrame: row.initiator_frame ?? null, tabLinkLabel: row.tab_link ? globalThis.RebRequestTabs?.linkLabel(row.tab_link) ?? '' : '', target: row.target, host: row.host, urlTruncated: row.url_truncated,
    targetLength: row.target_length, targetMalformed: row.target_malformed,
    firstTimestamp: BigInt(row.first_time_ns), lastTimestamp: BigInt(row.last_time_ns),
    transferSize: row.transfer_size, resourceSize: row.resource_size, fromCache: row.from_cache, shields: row.shields ?? null,
    blockedReason: row.blocked_reason ?? null, headersLost: row.headers_lost ?? [],
    unfollowedRedirect: row.unfollowed_redirect ? {path: row.unfollowed_redirect.path, urlTruncated: row.unfollowed_redirect.url_truncated} : null,
    fromServiceWorker: row.from_service_worker, memoryCache: row.memory_cache === true, staticData: row.static_data === true,
    raceNetwork: row.race_network === true, endLost: row.end_lost === true, watch: trafficIndexWatch(row.watch),
    // Index-only facts: every row's body case, and the row a reuse names with its body.
    responseBodyIndex: row.response_body ?? null, memoryCacheSource: row.memory_cache_source?.id ?? null,
    memoryCacheSourceRow: row.memory_cache_source ?? null,
    preflightFor: row.preflight_for ?? null, preflights: row.preflights ?? [],
    mimeType: row.mime_type, protocol: row.protocol, socket: row.socket ?? null,
    responseTimestamp: row.response_time_ns === null ? null : BigInt(row.response_time_ns), errorCode: row.error_code,
    loaderObserved: row.loader_observed, initiator: row.initiator, mainFrame: row.main_frame, browserInternal: row.browser_internal,
    events: [], details: [], indexRow: row};
}

// Native request failures and the Failed row label are not queue drops.
// Counting them must not write error_code or change dropped_connections.
function trafficRequestFailed(request) {
  return Boolean(request && typeof request === 'object' && (request.failed === true || request.status === 'failed'));
}

function trafficFailedRequestCount(requests) {
  if (!Array.isArray(requests)) return 0;
  let count = 0;
  for (const request of requests) if (trafficRequestFailed(request)) count += 1;
  return count;
}

// Selection does not change row content, order or geometry. Keep keyboard
// movement independent of retained-body search and avoid layout reads/writes.
function renderTrafficRowSelection(container, selectedId) {
  const block = container.trafficBlock;
  if (block) {
    block.options = {...block.options, selectedId};
    const at = block.requests.findIndex(request => request?.id === selectedId);
    if (at >= 0) container.dataset.selectedPosition = String(block.start + at); else delete container.dataset.selectedPosition;
  }
  const rows = [...container.querySelectorAll('.request-row')].filter(row => row.dataset.requestId);
  const selectedVisible = rows.some(row => row.dataset.requestId === selectedId);
  rows.forEach((row, index) => {
    const selected = row.dataset.requestId === selectedId;
    const ariaSelected = String(selected);
    if (row.getAttribute('aria-selected') !== ariaSelected) row.setAttribute('aria-selected', ariaSelected);
    const tabIndex = selected || !selectedVisible && index === 0 ? 0 : -1;
    if (row.tabIndex !== tabIndex) row.tabIndex = tabIndex;
  });
}

// `requests` is the block from list position `start` of `total`; a missing entry is not loaded yet.
// `scale` ({start, end, origin} in nanoseconds) places the waterfall bars.
function renderTrafficRows(container, requests, options) {
  const {start = 0, total = requests.length, selectedId, newIds, onSelect, onKey, nameOf = () => null, pending = 'Loading…', scale = null} = options;
  requests = requests.slice(0, TRAFFIC_ROW_LIMIT);
  const scaleKey = scale ? `${scale.start}:${scale.end}:${scale.origin ?? ''}` : null;
  const previousRows = new Map([...container.querySelectorAll('.request-row')].map(row => [row.dataset.requestId, row]));
  const focused = document.activeElement;
  const focusedId = container.contains(focused) && focused !== container ? focused.dataset.requestId : null;
  const scrollTop = container.scrollTop || 0;
  const height = trafficRowHeight(container);
  // Away from the top, the first row in view stays in place when rows arrive above it.
  const anchor = scrollTop > 0 ? [...previousRows.values()].find(row => row.dataset.requestId && (Number(row.dataset.position) + 1) * height > scrollTop) : null;
  const anchorAt = anchor ? requests.findIndex(request => request?.id === anchor.dataset.requestId) : -1;
  const top = anchorAt >= 0 ? (start + anchorAt) * height - (Number(anchor.dataset.position) * height - scrollTop) : scrollTop;
  const {from, to} = trafficMountedRange(container, top, height, total);
  container.trafficBlock = {requests, options, start, from, to};
  const mounted = Array.from({length: to - from}, (_, index) => requests[from - start + index] ?? null);
  const selectedAt = requests.findIndex(request => request?.id === selectedId);
  if (selectedAt >= 0) container.dataset.selectedPosition = String(start + selectedAt); else delete container.dataset.selectedPosition;
  const selectedVisible = mounted.some(request => request?.id === selectedId);
  const firstLoaded = mounted.findIndex(Boolean);
  const rows = mounted.map((request, index) => {
    const position = from + index;
    if (!request) {
      const placeholder = trafficNode('div', 'request-row request-placeholder', pending);
      placeholder.setAttribute('aria-hidden', 'true');
      placeholder.dataset.position = String(position);
      placeholder.classList.toggle('is-striped', position % 2 === 1);
      return placeholder;
    }
    let row = previousRows.get(String(request.id));
    if (!row) {
      row = trafficNode('button', 'request-row'); row.type = 'button';
      row.setAttribute('role', 'option'); row.dataset.requestId = request.id;
      // A reused row keeps its element, so its handlers are the latest
      // render's: a row first drawn from the newest window selects through
      // the request index once the index draws it (traffic_selection.js selectTrafficRow).
      row.addEventListener('click', () => (container.trafficBlock?.options.onSelect ?? onSelect)(row.dataset.requestId));
      row.addEventListener('keydown', event => (container.trafficBlock?.options.onKey ?? onKey)(event));
      row.addEventListener('animationend', () => row.classList.remove('is-new'));
      row.addEventListener('animationcancel', () => row.classList.remove('is-new'));
      if (newIds.has(request.id) && (typeof matchMedia !== 'function' || !matchMedia('(prefers-reduced-motion: reduce)').matches)) row.classList.add('is-new');
    }
    const researcherName = nameOf(request);
    const time = value => typeof value === 'bigint' ? String(value) : null;
    const key = JSON.stringify([request.path, request.method, request.status, request.time,
      request.type, request.origin, request.hostOnly, request.failed, request.targetKind, request.operation, researcherName,
      request.tabLinkLabel, request.transferSize, request.resourceSize, request.fromCache, request.fromServiceWorker, request.shields,
      request.blockedReason, request.headersLost,
      request.memoryCache, request.staticData, request.raceNetwork, request.endLost, request.mimeType, request.protocol, trafficWatchText(request.watch),
      request.initiator, request.socket ?? null, trafficInitiatorFrame(request)?.title, request.errorCode, request.loaderObserved, time(request.firstTimestamp), time(request.lastTimestamp),
      time(request.responseTimestamp), scaleKey]);
    // Reuse the row itself on lifecycle changes, preserving focus and its single
    // arrival animation. Unchanged rows do not rebuild captured text children.
    if (row.dataset.renderKey !== key) {
      row.dataset.renderKey = key;
      row.dataset.origin = request.origin;
      row.dataset.targetKind = request.targetKind ?? 'unknown';
      row.dataset.pending = String(request.status === 'pending' && !request.failed);
      // Resource kind and verb select the row's colors; the cells keep their text.
      row.dataset.type = Object.hasOwn(TRAFFIC_TYPE_LABELS, request.type) ? request.type : 'other';
      row.dataset.method = trafficMethodClass(request.method);
      const target = trafficTargetParts(request);
      const cell = (column, className, text, title) => {
        const node = trafficNode('span', className, text);
        node.dataset.column = column;
        if (title) node.title = title;
        return node;
      };
      const url = `${request.path}${request.urlTruncated ? '…' : ''}`;
      const name = cell('name', 'request-name', undefined, `${url}\n${trafficOriginLabel(request)} · ${request.method} · network · ${request.operation ?? 'network'} · request ${request.id}${request.tabLinkLabel ? ` · ${request.tabLinkLabel}` : ''}${request.tabReason ? ` · no tab: ${request.tabReason}` : ''}${request.hostOnly ? ' · URL path and query not captured' : request.urlTruncated ? ` · path and query truncated from ${countText(request.targetLength, 'byte')}` : ''}`);
      // A researcher name leads the cell; the captured path and host stay visible.
      if (researcherName) name.append(trafficNode('span', 'researcher-name', researcherName));
      if (request.watch) {
        const watched = trafficNode('span', 'request-watched', 'Watched');
        watched.title = `${trafficWatchText(request.watch)}. The General tab links to its observation in the Sources debugger.`;
        name.append(watched);
      }
      const headersLost = trafficHeadersLostText(request);
      if (headersLost) {
        const lost = trafficNode('span', 'request-lost', trafficHeadersLostLabel(request));
        lost.title = headersLost;
        name.append(lost);
      }
      const host = trafficNode('span', 'request-host', target.host);
      if (request.tabLinkLabel) host.append(trafficNode('span', 'request-tab-link', `${target.host ? ' · ' : ''}${request.tabLinkLabel}`));
      name.append(trafficNode('span', 'request-resource', target.name), host);
      const statusCell = trafficStatusCell(request);
      const status = cell('status', statusCell.className, statusCell.text, statusCell.title);
      const type = cell('type', 'request-type', trafficTableTypeLabel(request.type),
        `${trafficTypeLabel(request.type)}${request.mimeType ? ` · ${request.mimeType}` : ''}`);
      const protocol = cell('protocol', 'request-protocol', request.protocol ?? '—',
        request.protocol ? `Negotiated protocol (ALPN): ${request.protocol}` : 'No negotiated protocol recorded.');
      const initiatorLabel = trafficInitiatorLabel(request);
      const initiatorFrame = trafficInitiatorFrame(request);
      const initiator = cell('initiator', 'request-initiator', initiatorFrame?.label ?? initiatorLabel ?? '—',
        initiatorFrame?.title ?? (initiatorLabel ? TRAFFIC_INITIATOR_TITLES[request.initiator] : 'No versioned lifecycle record says who started this request.'));
      const sizeCell = trafficSizeCell(request);
      // A served row's label fills the default column; traffic_ledger.css shows its resource size once the column is widened.
      const size = cell('size', `request-size${sizeCell.served ? ' is-served' : ''}`, undefined, sizeCell.title);
      size.append(trafficNode('span', 'size-transfer', sizeCell.transfer));
      if (sizeCell.resource) size.append(trafficNode('span', 'size-resource', sizeCell.resource));
      const timeLabel = trafficTimeLabel(request.time);
      // The tooltip keeps the exact duration.
      const timeCell = cell('time', 'request-time', timeLabel,
        request.time === 'pending' ? 'No terminal record yet.'
          : `${typeof request.time === 'string' ? request.time : timeLabel} from the first to the last record.`);
      const waterfall = cell('waterfall', 'request-waterfall', undefined, trafficWaterfallTitle(request, scale));
      const geometry = trafficWaterfall(request, scale);
      if (geometry && !geometry.outside) {
        const bar = trafficNode('span', `waterfall-bar${geometry.pending ? ' is-pending' : ''}`);
        bar.style.left = `${geometry.left}%`;
        bar.style.width = `${geometry.width}%`;
        // The newest rows start at the end of the scale. Pull the 2 px minimum
        // bar back inside the cell, which clips anything past its edge.
        bar.style.marginLeft = `min(0px, calc(${100 - geometry.left}% - 2px))`;
        const wait = trafficNode('span', 'waterfall-wait');
        wait.style.width = `${geometry.width > 0 ? geometry.wait * 100 / geometry.width : 100}%`;
        bar.append(wait);
        waterfall.append(bar);
      }
      row.replaceChildren(name, status, type, cell('method', 'request-method', request.method, request.method),
        protocol, initiator, size, timeCell, waterfall);
      row.setAttribute('aria-label', `${researcherName ? `${researcherName} (researcher name). ` : ''}${trafficOriginLabel(request)} ${request.hostOnly ? 'host-only metadata' : 'request'}: ${request.method} ${request.path}, ${status.textContent}, ${sizeCell.transfer}, ${timeLabel}, ${request.operation ?? 'network'}, request ${request.id}${request.watch ? `, ${trafficWatchText(request.watch)}` : ''}${headersLost ? `. ${headersLost}` : ''}`);
    }
    row.setAttribute('aria-selected', String(request.id === selectedId));
    // Positions in the whole list, not the mounted rows.
    if (row.dataset.position !== String(position)) {
      row.dataset.position = String(position);
      row.setAttribute('aria-posinset', String(position + 1));
    }
    if (row.getAttribute('aria-setsize') !== String(total)) row.setAttribute('aria-setsize', String(total));
    row.classList.toggle('is-striped', position % 2 === 1);
    row.tabIndex = request.id === selectedId || !selectedVisible && index === firstLoaded ? 0 : -1;
    return row;
  });
  const spacers = container.trafficSpacers ??= [0, 1].map(() => {
    const spacer = trafficNode('div', 'request-spacer');
    spacer.setAttribute('aria-hidden', 'true');
    return spacer;
  });
  const below = Math.max(0, total - to);
  spacers[0].style.height = `${from * height}px`;
  spacers[1].style.height = `${below * height}px`;
  const nodes = [...(from > 0 ? [spacers[0]] : []), ...rows, ...(below > 0 ? [spacers[1]] : [])];
  // Remove first, so a row that stays is never moved. WebKit drops a click whose
  // pressed row was reparented before the release, and scrolling would move all of them.
  const kept = new Set(nodes);
  for (const child of [...container.children]) if (!kept.has(child)) child.remove();
  nodes.forEach((node, index) => {
    const current = container.children[index];
    if (current !== node) container.insertBefore(node, current ?? null);
  });
  if ((container.scrollTop || 0) !== top) container.scrollTop = top;
  if (focusedId && document.activeElement !== focused) {
    // A focused row scrolled out of the mounted rows leaves focus on the list; it returns when the row does.
    container.dataset.focusId = focusedId;
    container.focus({preventScroll: true});
  }
  const returning = container.dataset.focusId && document.activeElement === container
    ? rows.find(row => row.dataset.requestId === container.dataset.focusId) : null;
  if (returning) {
    delete container.dataset.focusId;
    returning.focus({preventScroll: true});
  }
  container.tabIndex = rows.length ? -1 : 0;
}

// Search covers the method, host or URL and status a row carries and any
// researcher name shown beside it, never retained headers or bodies.
function trafficSearchRequests(requests, needle, nameOf = () => null) {
  const matches = new Map();
  for (const request of requests) {
    if (!needle || `${request.method} ${request.path} ${request.status}`.toLowerCase().includes(needle)) {
      matches.set(request.id, {label: 'URL / method / status'});
    } else if (nameOf(request)?.toLowerCase().includes(needle)) {
      matches.set(request.id, {label: 'Researcher name'});
    }
  }
  return {matches};
}
