/* The Payload tab: the captured query string and the retained request body
 * (protocol/native-network-v2.md), parsed and as sent. Captured values are only
 * ever assigned as text; a binary body is shown as hex and never interpreted. */

// Rows render in blocks as they near the visible part of their box, so a large
// body costs only the rows a researcher reaches.
function trafficPayloadArea({className, label, role = null, count, makeRow, selectable = false, selected = -1,
  onSelect = () => {}, onKey = () => false}) {
  const box = trafficNode('div', `traffic-payload-view ${className}`);
  box.setAttribute('aria-label', label);
  if (role) box.setAttribute('role', role);
  box.tabIndex = selectable && count ? -1 : 0;
  const blocks = [], rows = [];
  let focusIndex = Math.max(0, Math.min(count - 1, selected));
  const fill = block => {
    const node = blocks[block];
    if (!node || node.dataset.filled) return;
    node.dataset.filled = 'true';
    observer?.unobserve(node);
    node.style.removeProperty('height');
    const end = Math.min(count, (block + 1) * TRAFFIC_PAYLOAD_BLOCK_ROWS);
    for (let index = block * TRAFFIC_PAYLOAD_BLOCK_ROWS; index < end; index += 1) {
      const row = makeRow(index);
      if (selectable) {
        row.dataset.index = String(index);
        row.tabIndex = index === focusIndex ? 0 : -1;
        row.setAttribute('aria-selected', String(index === selected));
      }
      node.append(rows[index] = row);
    }
  };
  const observer = typeof IntersectionObserver === 'function' ? new IntersectionObserver(entries => {
    for (const entry of entries) if (entry.isIntersecting) fill(Number(entry.target.dataset.block));
  }, {root: box, rootMargin: '600px 0px'}) : null;
  for (let block = 0; block * TRAFFIC_PAYLOAD_BLOCK_ROWS < count; block += 1) {
    const node = trafficNode('div', 'traffic-payload-block');
    node.dataset.block = String(block);
    if (role) node.setAttribute('role', role === 'table' ? 'rowgroup' : 'presentation');
    node.style.height = `${Math.min(TRAFFIC_PAYLOAD_BLOCK_ROWS, count - block * TRAFFIC_PAYLOAD_BLOCK_ROWS) * 18}px`;
    box.append(node);
    blocks.push(node);
    observer?.observe(node);
  }
  const reveal = index => {
    fill(Math.floor(index / TRAFFIC_PAYLOAD_BLOCK_ROWS));
    return rows[index] ?? null;
  };
  fill(0);
  reveal(focusIndex);
  // Keyboard moves keep the focus ring on a row the move just mounted.
  const select = (index, focus = true, keyboard = true) => {
    if (index < 0 || index >= count) return;
    const previous = rows[focusIndex];
    if (previous) {
      previous.tabIndex = -1;
      previous.setAttribute('aria-selected', 'false');
    }
    focusIndex = selected = index;
    const row = reveal(index);
    row.tabIndex = 0;
    row.setAttribute('aria-selected', 'true');
    if (focus) row.focus(keyboard ? {focusVisible: true} : undefined);
    row.scrollIntoView?.({block: 'nearest'});
    onSelect(index);
  };
  if (selectable) {
    box.addEventListener('keydown', event => {
      const index = Number(event.target.closest?.('[data-index]')?.dataset.index ?? focusIndex);
      if (onKey(event, index)) {
        event.preventDefault();
        return;
      }
      const next = {ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: count - 1}[event.key];
      if (next === undefined) return;
      event.preventDefault();
      select(Math.max(0, Math.min(count - 1, next)));
    });
    box.addEventListener('click', event => {
      const row = event.target.closest?.('[data-index]');
      if (row && box.contains(row)) select(Number(row.dataset.index), true, false);
    });
  }
  return {box, rows, reveal, select, dispose: () => observer?.disconnect()};
}

function trafficPayloadButton(label, className = 'secondary-button') {
  const button = trafficNode('button', className, label);
  button.type = 'button';
  return button;
}

function trafficPayloadToggle(labels, active, onChange) {
  const group = trafficNode('div', 'traffic-payload-toggle');
  group.setAttribute('role', 'group');
  labels.forEach((label, index) => {
    const button = trafficPayloadButton(label);
    button.setAttribute('aria-pressed', String(index === active));
    button.addEventListener('click', () => onChange(index));
    group.append(button);
  });
  return group;
}

function trafficPayloadSection(id, title, meta) {
  const element = trafficNode('section', 'traffic-payload-section');
  element.dataset.section = id;
  const head = trafficNode('div', 'traffic-payload-head');
  const heading = trafficNode('h2', '', title);
  if (meta) heading.append(trafficNode('span', 'traffic-payload-count', meta));
  head.append(heading);
  element.append(head);
  return {element, head};
}

function trafficPayloadPairText(pair) {
  const shown = trafficPayloadPair(pair);
  return `${shown.name}\n${shown.value}`;
}

function trafficPayloadPartText(part) {
  return [part.name, part.filename, part.type, part.value].join('\n');
}

// A row is marked when its text holds the query; the current match is named by its row.
function trafficPayloadRowMark(row, shown, section, index, text) {
  const {needle} = shown.find;
  if (!needle || !text.toLowerCase().includes(needle)) return;
  row.classList.add('is-match');
  const current = trafficPayloadFindCurrent(shown.find);
  if (current?.section === section && current.row === index) row.classList.add('is-current');
}

function trafficPayloadPairRow(pair, index, shown, section) {
  const shownPair = trafficPayloadPair(pair);
  const row = trafficNode('div', 'traffic-payload-pair');
  row.setAttribute('role', 'row');
  const name = trafficNode('span', 'traffic-payload-name', shownPair.name);
  const value = trafficNode('span', 'traffic-payload-value', shownPair.value);
  for (const cell of [name, value]) cell.setAttribute('role', 'cell');
  if (!trafficPayloadPrefs.encoded && (pair.decodedName === null || pair.decodedValue === null)) {
    row.classList.add('is-undecodable');
    row.title = 'Not valid percent-encoding; shown as sent.';
  }
  trafficPayloadRowMark(row, shown, section, index, trafficPayloadPairText(pair));
  row.append(name, value);
  return row;
}

function trafficPayloadPairsArea(pairs, label, section, shown) {
  const area = trafficPayloadArea({className: 'traffic-payload-pairs', label, role: 'table', count: pairs.length, selectable: true,
    selected: shown.selected?.section === section ? shown.selected.index : -1,
    makeRow: index => trafficPayloadPairRow(pairs[index], index, shown, section),
    onSelect: index => {shown.selected = {section, index};}});
  const head = trafficNode('div', 'traffic-payload-pair traffic-payload-columns');
  head.setAttribute('role', 'row');
  for (const text of ['Name', 'Value']) {
    const cell = trafficNode('span', '', text);
    cell.setAttribute('role', 'columnheader');
    head.append(cell);
  }
  area.box.prepend(head);
  return area;
}

function trafficPayloadPartRow(part, index, shown) {
  const row = trafficNode('div', 'traffic-payload-part');
  row.setAttribute('role', 'listitem');
  const head = trafficNode('div', 'traffic-payload-part-head');
  head.append(trafficNode('span', 'traffic-payload-name', part.name ?? '(unnamed part)'));
  const meta = [part.filename === null ? null : `file ${part.filename || '(empty name)'}`, part.type, trafficByteCount(part.size),
    part.cut === 'read' ? 'continues past this read' : part.cut ? 'cut at the capture limit' : null].filter(Boolean).join(' · ');
  head.append(trafficNode('span', 'traffic-payload-part-meta', meta));
  row.append(head);
  if (part.value !== null) row.append(trafficNode('div', 'traffic-payload-value', part.value));
  else if (part.filename === null && part.size) row.append(trafficNode('div', 'traffic-payload-part-meta', 'Not UTF-8 text or over 64 KiB; see Source.'));
  trafficPayloadRowMark(row, shown, 'payload', index, trafficPayloadPartText(part));
  return row;
}

// Source text or one hex window, marked from the body's count over the whole document.
function trafficPayloadLinesArea(rows, shown, status) {
  const base = rows.hex?.base ?? 0;
  const searchOf = () => shown.find.parts.find(part => part.search && part.section === 'payload')?.search ?? null;
  const marks = (first, last) => codeViewFindMarks(searchOf(), rows.rows, first, last, base);
  const offset = () => {
    const current = trafficPayloadFindCurrent(shown.find);
    return current?.part.search && current.part.search === searchOf() ? current.offset : -1;
  };
  const view = createCodeView({text: rows.text, rows: rows.rows, syntax: rows.syntax, label: rows.hex ? 'Request payload hex' : 'Request payload source',
    className: 'traffic-payload-view traffic-payload-lines', rowClass: 'traffic-payload-line', wrap: trafficPayloadPrefs.wrap && !rows.hex,
    marks, current: offset(), layout: rows.layout?.status === 'ready' && rows.layout.map ? rows.layout : null,
    onRaw: raw => {status.textContent = codeViewRawText(raw);}});
  // Marks again for a new current match or more of the count, painting the
  // current match's row now; the row a document offset is on.
  view.remark = () => {
    const at = offset();
    view.mark(marks, at, at < 0 ? [] : [codeViewRowAt(rows.rows, at - base)]);
  };
  view.rowOf = at => codeViewRowAt(rows.rows, at - base);
  view.shows = rows;
  return view;
}

function trafficPayloadProgress(text) {
  const progress = trafficNode('p', 'traffic-payload-note traffic-payload-progress', text);
  progress.setAttribute('role', 'status');
  return {box: progress, dispose() {}, reveal: () => null};
}

function trafficPayloadPartsArea(parts, shown) {
  return trafficPayloadArea({className: 'traffic-payload-parts', label: 'Multipart parts', role: 'list', count: parts.length,
    selectable: true, selected: shown.selected?.section === 'payload' ? shown.selected.index ?? -1 : -1,
    makeRow: index => trafficPayloadPartRow(parts[index], index, shown),
    onSelect: index => {shown.selected = {section: 'payload', index};}});
}

function trafficPayloadTreeArea(model, shown, rerender, label = 'Request payload tree') {
  const visible = trafficPayloadVisible(model, shown.expanded);
  const {needle} = shown.find;
  const current = needle ? trafficPayloadFindCurrent(shown.find) : null;
  const selectedId = shown.selected?.section === 'payload' ? shown.selected.id : null;
  const expandable = node => node.group || trafficPayloadContainer(node.value);
  const toggle = (index, open) => {
    const node = visible[index];
    if (!expandable(node) || shown.expanded.has(node.id) === open) return false;
    if (open) shown.expanded.add(node.id);
    else shown.expanded.delete(node.id);
    shown.selected = {section: 'payload', id: node.id};
    rerender();
    return true;
  };
  const area = trafficPayloadArea({className: 'traffic-payload-tree', label, role: 'tree',
    count: visible.length, selectable: true, selected: selectedId ? visible.findIndex(node => node.id === selectedId) : -1,
    makeRow: index => {
      const node = visible[index];
      const row = trafficNode('div', 'traffic-payload-node');
      row.setAttribute('role', 'treeitem');
      row.setAttribute('aria-level', String(node.depth + 1));
      row.style.setProperty('--depth', String(node.depth));
      if (expandable(node)) row.setAttribute('aria-expanded', String(shown.expanded.has(node.id)));
      if (node.group) {
        row.append(trafficNode('span', 'traffic-payload-index', `[${node.start} … ${node.end - 1}]`));
      } else {
        if (node.key !== null) {
          row.append(trafficNode('span', typeof node.key === 'number' ? 'traffic-payload-index' : 'traffic-payload-key', String(node.key)),
            trafficNode('span', 'traffic-payload-colon', ': '));
        }
        const [text, kind] = trafficPayloadLeaf(model, node.value);
        const leaf = trafficNode('span', `traffic-payload-leaf is-${kind}`, text);
        if (kind === 'number' && Number.isInteger(node.value) && !Number.isSafeInteger(node.value)) {
          leaf.title = 'Beyond exact double precision; Source shows the digits as sent.';
        }
        row.append(leaf);
      }
      if (needle && !node.group && trafficPayloadNodeMatches(node.key, node.value, needle)) {
        row.classList.add('is-match');
        if (current?.section === 'payload' && current.id === node.id) row.classList.add('is-current');
      }
      return row;
    },
    onSelect: index => {shown.selected = {section: 'payload', id: visible[index].id};},
    onKey: (event, index) => {
      const node = visible[index];
      if (event.key === 'ArrowRight') {
        if (!toggle(index, true) && expandable(node) && visible[index + 1]?.depth === node.depth + 1) area.select(index + 1);
        return true;
      }
      if (event.key === 'ArrowLeft') {
        if (!toggle(index, false)) {
          const parent = visible.findIndex(candidate => candidate.id === node.parent);
          if (parent >= 0) area.select(parent);
        }
        return true;
      }
      if (event.key === 'Enter' || event.key === ' ') {
        toggle(index, !shown.expanded.has(node.id));
        return true;
      }
      return false;
    }});
  area.box.addEventListener('click', event => {
    const row = event.target.closest?.('[data-index]');
    if (row && area.box.contains(row)) toggle(Number(row.dataset.index), !shown.expanded.has(visible[Number(row.dataset.index)].id));
  });
  area.node = id => visible.find(node => node.id === id) ?? null;
  area.indexOf = id => visible.findIndex(node => node.id === id);
  return area;
}

// The index of every row whose text holds the query.
function trafficPayloadSearchRows(items, needle, text) {
  const rows = [];
  for (let row = 0; row < items.length; row += 1) {
    if (text(items[row]).toLowerCase().includes(needle)) rows.push(row);
  }
  return rows;
}

function trafficPayloadPartJson(part) {
  return {name: part.name, filename: part.filename, type: part.type, size: part.size, ...(part.value === null ? {} : {value: part.value}),
    ...(part.cut ? {cut: true} : {})};
}

function trafficPayloadQuerySection(query, shown, panel) {
  const {element, head} = trafficPayloadSection('query', 'Query String Parameters', query.pairs ? String(query.pairs.length) : '');
  const inert = {name: 'query', element, render() {}, search: () => [], reveal: () => null, copy: () => null, copyAll: () => null, dispose() {}};
  if (!query.pairs?.length) {
    element.append(trafficNode('p', 'traffic-payload-note', query.note ?? (query.pairs ? 'The query string is empty.'
      : 'The captured part of the path has no query string.')));
    return inert;
  }
  head.append(trafficPayloadToggle(['Decoded', 'Encoded'], Number(trafficPayloadPrefs.encoded), index => {
    trafficPayloadPrefs.encoded = index === 1;
    head.querySelectorAll('[aria-pressed]').forEach((button, at) => button.setAttribute('aria-pressed', String(at === index)));
    panel.refresh();
  }));
  const holder = trafficNode('div', 'traffic-payload-holder');
  element.append(holder);
  let area = null;
  return {name: 'query', element,
    render() {
      area?.dispose();
      area = trafficPayloadPairsArea(query.pairs, 'Query string parameters', 'query', shown);
      holder.replaceChildren(area.box);
    },
    search: (_raw, needle) => [{section: 'query', list: trafficPayloadSearchRows(query.pairs, needle, trafficPayloadPairText)}],
    reveal(match) {
      this.render();
      return area.reveal(match.row);
    },
    copy(asJson) {
      if (shown.selected?.section !== 'query') return null;
      const pair = trafficPayloadPair(query.pairs[shown.selected.index]);
      return {text: asJson ? JSON.stringify(pair, null, 2) : pair.value, what: 'the selected parameter'};
    },
    copyAll: asJson => asJson ? {text: JSON.stringify(query.pairs.map(pair => trafficPayloadPair(pair)), null, 2),
      what: 'the query string parameters'} : {text: query.raw, what: 'the query string as captured'},
    dispose: () => area?.dispose()};
}

// Cancel during a read and Read the body after one, handled by screen_controls.js.
function trafficPayloadReadButton(action, label, key) {
  const button = trafficPayloadButton(label, 'secondary-button traffic-body-read');
  button.dataset.contentAction = action;
  button.dataset.contentKey = key;
  return button;
}

function trafficPayloadBodySection(body, view, shown, panel) {
  const {element, head} = trafficPayloadSection('payload', 'Request Payload', body?.contentType ?? '');
  element.dataset.state = body === undefined ? 'none' : body === null ? 'missing' : body.malformed ? 'malformed' : body.state;
  const note = text => {if (text) element.append(trafficNode('p', 'traffic-payload-note', text));};
  const inert = {name: 'payload', element, render() {}, search: () => [], reveal: () => null, progress() {}, copy: () => null, copyAll: () => null, dispose() {}};
  const model = shown.model;
  if (body === undefined) {
    note('This row has no native body record.');
    return inert;
  }
  if (!['captured', 'captured_truncated'].includes(body?.state)) {
    note(trafficBodyCapture(body));
    return inert;
  }
  if (view?.status !== 'ready') note(`${trafficBodyContent(body, view).note}${model ? ' Showing the last read copy.' : ''}`);
  if (view?.status === 'loading' && view.controller && view.key) element.append(trafficPayloadReadButton('cancel', 'Cancel', view.key));
  if (view?.status === 'cancelled' && view.key) element.append(trafficPayloadReadButton('read', 'Read the body', view.key));
  if (!model) return inert;
  if (view?.status === 'ready' && view.verified === false) note('The retained digest could not be rechecked in this view.');
  const parsed = Boolean(model.json || model.pairs || model.parts);
  const sourceMode = () => !parsed || trafficPayloadPrefs.source;
  const sourceRows = () => trafficPayloadSourceRows(model, shown.hexOffset);
  const options = trafficNode('div', 'traffic-payload-options');
  head.append(options);
  const holder = trafficNode('div', 'traffic-payload-holder');
  element.append(holder);
  let area = null;
  const controller = {name: 'payload', element,
    render({focus = false, keepScroll = false} = {}) {
      const scroll = keepScroll ? area?.box.scrollTop ?? 0 : 0;
      area?.dispose();
      const source = sourceMode(), rows = source ? sourceRows() : null;
      const pending = rows?.status === 'pending';
      const focusedOption = options.contains(globalThis.document?.activeElement) ? document.activeElement.textContent : null;
      options.replaceChildren();
      if (parsed) {
        options.append(trafficPayloadToggle(['Parsed', 'Source'], Number(source), index => {
          trafficPayloadPrefs.source = index === 1;
          panel.refresh();
        }));
      }
      if (rows && !rows.hex) {
        const wrap = trafficPayloadButton('Wrap');
        wrap.setAttribute('aria-pressed', String(trafficPayloadPrefs.wrap));
        wrap.addEventListener('click', () => {
          trafficPayloadPrefs.wrap = !trafficPayloadPrefs.wrap;
          wrap.setAttribute('aria-pressed', String(trafficPayloadPrefs.wrap));
          area.box.classList.toggle('is-wrapped', trafficPayloadPrefs.wrap);
        });
        options.append(wrap);
      }
      const notes = [model.parsedNote, pending ? '' : rows?.note, rows?.hex ? 'Binary bytes are shown as hex and never interpreted.' : '',
        !source && model.parts && !model.parts.parts.length ? 'No part precedes the closing boundary.' : '']
        .filter(Boolean).map(text => trafficNode('p', 'traffic-payload-note', text));
      // Every byte is shown, one hex window at a time.
      const pager = rows?.hex && rows.hex.total > CODE_VIEW_HEX_BYTES ? [trafficHexPager(rows.hex, start => {
        shown.hexOffset = start;
        controller.render();
      })] : [];
      const raw = trafficNode('p', 'traffic-payload-note code-view-raw');
      raw.setAttribute('role', 'status');
      area = pending ? trafficPayloadProgress(rows.note) : source ? trafficPayloadLinesArea(rows, shown, raw)
        : model.json ? trafficPayloadTreeArea(model, shown, () => controller.render({focus: true, keepScroll: true}))
          : model.pairs ? trafficPayloadPairsArea(model.pairs, 'Form fields', 'payload', shown)
            : trafficPayloadPartsArea(model.parts.parts, shown);
      holder.replaceChildren(...notes, ...pager, area.box, ...(rows?.layout?.status === 'ready' && rows.layout.map ? [raw] : []));
      area.box.scrollTop = scroll;
      if (focusedOption) [...options.querySelectorAll('button')].find(button => button.textContent === focusedOption)?.focus();
      if (focus) area.box.querySelector('[tabindex="0"]')?.focus();
    },
    search(raw, needle) {
      if (sourceMode()) {
        // A pending layout is searched once it arrives (shown.relayout).
        const rows = sourceRows();
        if (rows.status === 'pending') return [];
        const document = rows.hex ? sourceFindHexDocument(model.bytes) : sourceFindTextDocument(rows.text);
        return [{section: 'payload', search: startSourceFind(document, raw, {onProgress: search => panel.progress(search)})}];
      }
      if (model.json) return [{section: 'payload', tree: true, list: trafficPayloadTreeSearch(model, needle)}];
      return [{section: 'payload', list: model.pairs ? trafficPayloadSearchRows(model.pairs, needle, trafficPayloadPairText)
        : trafficPayloadSearchRows(model.parts.parts, needle, trafficPayloadPartText)}];
    },
    reveal(match) {
      if (match.steps) trafficPayloadExpand(model, shown.expanded, match.steps);
      if (match.part.search) {
        // A hex match in another window opens that window; the shown view is marked again in place.
        const hex = sourceMode() ? sourceRows().hex : null;
        if (hex && hex.windowOf(match.offset) !== hex.start) shown.hexOffset = hex.windowOf(match.offset);
        if (area?.shows === sourceRows()) area.remark();
        else this.render();
        return area.rowOf ? area.reveal(area.rowOf(match.offset)) : null;
      }
      this.render();
      return area.reveal(match.steps ? area.indexOf(match.id) : match.row);
    },
    // More of the count: the shown source is marked again.
    progress() {
      area?.remark?.();
    },
    copy(asJson) {
      if (shown.selected?.section !== 'payload' || sourceMode()) return null;
      let value;
      if (model.json) {
        const node = area.node?.(shown.selected.id);
        if (!node) return null;
        value = trafficPayloadNodeValue(model, node);
        return {text: asJson || typeof value !== 'string' ? JSON.stringify(value, null, asJson || trafficPayloadContainer(value) ? 2 : 0) : value,
          what: 'the selected value'};
      }
      value = model.pairs ? trafficPayloadPair(model.pairs[shown.selected.index]) : trafficPayloadPartJson(model.parts.parts[shown.selected.index]);
      return {text: asJson ? JSON.stringify(value, null, 2) : value.value ?? value.filename ?? '', what: 'the selected value'};
    },
    copyAll(asJson) {
      if (!asJson) return model.binary ? {text: sourceRows().text, what: sourceRows().what} : {text: model.text, what: 'the payload as sent'};
      const value = model.json ? model.json.value : model.pairs ? model.pairs.map(pair => trafficPayloadPair(pair))
        : model.parts ? model.parts.parts.map(trafficPayloadPartJson) : model.binary ? undefined : model.text;
      return value === undefined ? null : {text: JSON.stringify(value, null, 2), what: 'the payload'};
    },
    dispose: () => area?.dispose()};
  return controller;
}

function trafficPayloadDetails(body, view) {
  const details = trafficNode('details', 'traffic-payload-details');
  details.toggleAttribute('open', trafficPayloadPrefs.details === true);
  details.addEventListener('toggle', () => {trafficPayloadPrefs.details = details.hasAttribute('open');});
  details.append(trafficNode('summary', '', 'Capture details'));
  const rows = body === undefined ? [['Capture', 'This row has no native body record.', 'prose']]
    : [['Capture', trafficBodyCapture(body), 'prose'], ...trafficBodyRows(body, view?.artifact)];
  if (['captured', 'captured_truncated'].includes(body?.state)) {
    rows.push(['Retained', `${trafficByteCount(body.capturedLength)} of ${trafficByteCount(body.bodyLength)}`, 'value'],
      ['Artifact ID', body.artifactId, 'value']);
  }
  for (const [label, value, kind] of rows) {
    const row = trafficNode('div', 'traffic-general-row');
    const valueNode = trafficNode('span', 'traffic-general-value', String(value));
    valueNode.dataset.kind = kind;
    row.append(trafficNode('span', '', label), valueNode);
    details.append(row);
  }
  return details;
}

// Find, Copy value and Copy as JSON act on every section of the tab.
function trafficPayloadTools(panel, shown) {
  const tools = trafficNode('div', 'traffic-payload-tools');
  const find = trafficNode('input', 'traffic-payload-find');
  find.setAttribute('type', 'search');
  find.setAttribute('placeholder', 'Find in payload');
  find.setAttribute('aria-label', 'Find in payload');
  find.value = shown.find.query;
  const previous = trafficPayloadButton('↑', 'secondary-button traffic-payload-step');
  previous.setAttribute('aria-label', 'Previous match');
  previous.title = 'Previous match (Shift+Enter)';
  const next = trafficPayloadButton('↓', 'secondary-button traffic-payload-step');
  next.setAttribute('aria-label', 'Next match');
  next.title = 'Next match (Enter)';
  const count = trafficNode('span', 'traffic-payload-matches');
  count.setAttribute('aria-live', 'polite');
  const copyValue = trafficPayloadButton('Copy value'), copyJson = trafficPayloadButton('Copy as JSON');
  const status = trafficNode('span', 'traffic-payload-status');
  status.setAttribute('role', 'status');
  // Until a running count is done, its total ends in + and its progress is shown.
  panel.count = () => {
    const {query, rank, parts} = shown.find, total = trafficPayloadFindTotal(shown.find), running = trafficPayloadFindRunning(shown.find);
    const error = parts.find(part => part.search?.error)?.search.error;
    const progress = running ? ` · finding ${Math.floor(100 * running.scanned / running.document.chunks)}%` : '';
    count.textContent = !query ? '' : error && !total ? error : !total ? (running ? `No matches yet${progress}` : 'No matches')
      : `${(rank + 1).toLocaleString('en-US')} of ${total.toLocaleString('en-US')}${running ? '+' : ''}${progress}`;
    previous.disabled = next.disabled = total < 2;
  };
  find.addEventListener('input', () => {
    shown.find.query = find.value;
    panel.search();
    panel.go(0);
  });
  find.addEventListener('keydown', event => {
    if (event.key === 'Enter') {
      event.preventDefault();
      panel.go(event.shiftKey ? -1 : 1);
    } else if (event.key === 'Escape' && find.value) {
      event.preventDefault();
      find.value = shown.find.query = '';
      panel.search();
      panel.refresh();
    }
  });
  previous.addEventListener('click', () => panel.go(-1));
  next.addEventListener('click', () => panel.go(1));
  const copy = async asJson => {
    const result = panel.copy(asJson);
    if (!result) {
      status.textContent = 'Binary payloads have no JSON form.';
      return;
    }
    try {
      if (!globalThis.navigator?.clipboard?.writeText) throw new Error('unavailable');
      await navigator.clipboard.writeText(result.text);
      status.textContent = `Copied ${result.what}${asJson ? ' as JSON' : ''}.`;
    } catch {
      status.textContent = 'Clipboard access is unavailable.';
    }
  };
  copyValue.addEventListener('click', () => copy(false));
  copyJson.addEventListener('click', () => copy(true));
  tools.append(find, previous, next, count, copyValue, copyJson, status);
  return tools;
}

function renderTrafficPayload(container, request, view, targetView = null) {
  const body = request && (request.origin === 'live' || request.origin === 'demo') ? request.body ?? null : undefined;
  const identity = JSON.stringify([request?.origin ?? null, request?.id ?? null, body?.sessionId, body?.artifactId, body?.sequenceNumber]);
  const sameRequest = trafficPayloadShown?.identity === identity;
  if (!sameRequest) {
    trafficPayloadShown?.dispose();
    trafficPayloadShown = {identity, source: null, model: null, expanded: new Set(['$']), selected: null, hexOffset: 0,
      find: trafficPayloadNoFind(), dispose() {}};
  }
  const shown = trafficPayloadShown;
  if (!['captured', 'captured_truncated'].includes(body?.state)) shown.model = null;
  else if (view?.status === 'ready' && shown.source !== (view.bytes ?? view.text)) {
    shown.source = view.bytes ?? view.text;
    shown.model = trafficPayloadModel(body, view);
    shown.hexOffset = 0;
  } else if (view?.status === 'error' && !view.retryable) {
    // An integrity failure discards the last read; any other failure keeps it.
    shown.model = shown.source = null;
  }
  const key = JSON.stringify([identity, body, request?.path, request?.target, request?.urlTruncated, request?.hostOnly,
    targetView?.status ?? null, targetView?.loaded ?? null, targetView?.unknown ?? null, targetView?.error ?? targetView?.reason ?? '',
    view?.status ?? null, view?.error ?? view?.reason ?? '', view?.verified ?? null, view?.received ?? null, view?.verifying ?? null,
    Boolean(shown.model)]);
  if (container.dataset.renderKey === key) return;
  container.dataset.renderKey = key;
  shown.dispose();
  const query = trafficPayloadQuery(request, targetView);
  const panel = {
    search() {
      trafficPayloadStopFind(shown.find);
      const raw = shown.find.query, needle = raw.toLowerCase();
      shown.find = {...trafficPayloadNoFind(), query: raw, needle, parts: raw ? panel.sections.flatMap(section => section.search(raw, needle)) : []};
    },
    // A running count repaints its marks and count about every 200 ms and
    // once at the end; a Find typed before its first match moves to it.
    progress(search) {
      if (!shown.find.parts.some(part => part.search === search)) return;
      if (search.status === 'running' && Date.now() - (shown.find.painted ?? 0) < 200) return;
      shown.find.painted = Date.now();
      if (shown.find.reveal && trafficPayloadFindTotal(shown.find)) {
        panel.go(0);
        return;
      }
      for (const section of panel.sections) section.progress?.();
      panel.count?.();
    },
    refresh() {
      if (shown.find.query) {
        panel.search();
        panel.go(0);
        return;
      }
      for (const section of panel.sections) section.render();
      panel.count?.();
    },
    // Until a running count is done, Next stops at the last match counted.
    go(step) {
      const find = shown.find, total = trafficPayloadFindTotal(find), running = trafficPayloadFindRunning(find);
      if (total) {
        const moved = find.rank + step;
        find.rank = running ? Math.max(0, Math.min(total - 1, moved)) : (moved + total) % total;
      }
      const match = total ? trafficPayloadFindCurrent(find) : null;
      find.reveal = !match && Boolean(running);
      for (const section of panel.sections) if (section.name !== match?.section) section.render();
      const row = match ? panel.sections.find(section => section.name === match.section).reveal(match) : null;
      (row?.querySelector('.is-current') ?? row)?.scrollIntoView?.({block: 'center'});
      panel.count?.();
    },
    copy: asJson => {
      const selected = panel.sections.find(section => section.name === shown.selected?.section)?.copy(asJson);
      const fallback = panel.sections.find(section => section.name === (shown.model ? 'payload' : 'query'));
      return selected ?? fallback?.copyAll(asJson) ?? null;
    }
  };
  panel.sections = [query ? trafficPayloadQuerySection(query, shown, panel) : null, trafficPayloadBodySection(body, view, shown, panel)].filter(Boolean);
  const notices = [body?.state === 'captured_truncated' ? trafficBodyCapture(body) : '', query?.cut ?? ''].filter(Boolean);
  const nodes = [];
  if (notices.length) {
    const box = trafficNode('div', 'traffic-payload-notices');
    for (const text of notices) box.append(trafficNode('p', 'traffic-payload-notice', text));
    nodes.push(box);
  }
  if (query?.pairs?.length || shown.model) nodes.push(trafficPayloadTools(panel, shown));
  nodes.push(...panel.sections.map(section => section.element), trafficPayloadDetails(body, view));
  // Keyboard focus stays on Cancel or Read the body as one replaces the other, then moves to the body.
  const reading = container.querySelector('.traffic-body-read');
  const refocus = Boolean(reading) && reading === globalThis.document?.activeElement;
  // The same request keeps its place when the view redraws.
  const scrolls = sameRequest && !shown.find.query ? new Map([...container.querySelectorAll('.traffic-payload-section')].map(section =>
    [section.dataset.section, section.querySelector('.traffic-payload-view')?.scrollTop ?? 0])) : null;
  container.replaceChildren(...nodes);
  panel.refresh();
  for (const section of container.querySelectorAll('.traffic-payload-section')) {
    const view = section.querySelector('.traffic-payload-view'), top = scrolls?.get(section.dataset.section);
    if (view && top) view.scrollTop = top;
  }
  if (refocus) (container.querySelector('.traffic-body-read') ?? container.querySelector('.traffic-payload-view'))?.focus?.();
  shown.dispose = () => {
    trafficPayloadStopFind(shown.find);
    panel.sections.forEach(section => section.dispose());
  };
  shown.relayout = () => {
    if (container.isConnected === false || !shown.model) return;
    const body = panel.sections.find(section => section.name === 'payload');
    if (shown.find.query) {panel.search(); panel.go(0);} else body?.render({keepScroll: true});
  };
}
