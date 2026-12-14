/* The Payload tab's shared state and body model: query pairs, multipart parts,
 * binary detection, source rows and their layout, the JSON tree with its
 * ranged groups, and Find over every section. traffic_payload.js draws them. */
const TRAFFIC_PAYLOAD_BLOCK_ROWS = 200;
const TRAFFIC_PAYLOAD_GROUP = 100;
const TRAFFIC_PAYLOAD_LEAF_UNITS = 1000;
const TRAFFIC_PAYLOAD_FIELD_BYTES = 64 * 1024;
const TRAFFIC_PAYLOAD_BINARY_TYPES = /^(?:image\/(?!svg\+xml$)|audio\/|video\/|font\/)|^application\/(?:octet-stream|wasm|zip|gzip|pdf|cbor|msgpack|x-msgpack|protobuf|x-protobuf|vnd\.google\.protobuf|grpc(?:-web)?(?:\+proto)?)$/;

// Toggles carry across requests, as in DevTools; the rest belongs to the shown body.
const trafficPayloadPrefs = {source: false, encoded: false, wrap: true};
let trafficPayloadShown = null;
let trafficPayloadLayouts = null;
const trafficPayloadLayout = () => trafficPayloadLayouts ??= createCodeLayouts({onChange: () => trafficPayloadShown?.relayout?.()});

function trafficPayloadDecode(part) {
  try {
    return decodeURIComponent(part.replaceAll('+', ' '));
  } catch {
    return null;
  }
}

function trafficPayloadPairs(text) {
  return text.split('&').filter(Boolean).map(segment => {
    const at = segment.indexOf('=');
    const name = at < 0 ? segment : segment.slice(0, at), value = at < 0 ? '' : segment.slice(at + 1);
    return {name, value, decodedName: trafficPayloadDecode(name), decodedValue: trafficPayloadDecode(value)};
  });
}

function trafficPayloadPair(pair, encoded = trafficPayloadPrefs.encoded) {
  return encoded ? {name: pair.name, value: pair.value} : {name: pair.decodedName ?? pair.name, value: pair.decodedValue ?? pair.value};
}

// The query of the captured target, never of a reconstructed URL. A retained full
// target replaces the 116-byte row prefix; the prefix's notice stays only until it does.
function trafficPayloadQuery(request, targetView = null) {
  if (!request) return null;
  if (request.hostOnly) return {pairs: null, note: 'Path and query are recorded only in content capture sessions.'};
  let target = typeof request.target === 'string' ? request.target : '';
  if (typeof request.target !== 'string') {
    try {
      target = new URL(request.path).search;
    } catch {
      target = '';
    }
  }
  const whole = request.urlTruncated && targetView?.status === 'ready' && targetView.complete;
  if (whole) target = targetView.text;
  const retained = request.fullTarget?.retention === 'retained';
  const reading = !targetView || targetView.status === 'loading';
  const unread = targetView?.status === 'missing' ? (targetView.unknown ? 'is not in the scanned range of the artifact manifest' : 'is not in the artifact manifest')
    : targetView?.status === 'refused' ? 'was not retained by the artifact receiver'
      : targetView?.status === 'error' ? `could not be read: ${targetView.error}` : 'is not readable here';
  const cut = !request.urlTruncated || whole ? ''
    : retained && reading ? `Showing the captured start of the ${request.targetLength}-byte path and query; reading the retained full target.`
      : retained ? `Showing the captured start of the ${request.targetLength}-byte path and query; the retained full target ${unread}.`
        : `Only the first part of the ${request.targetLength}-byte path and query was captured; later parameters are missing and the last one shown may be cut.`;
  const at = target.indexOf('?');
  return at < 0 ? (cut ? {pairs: null, cut} : null) : {pairs: trafficPayloadPairs(target.slice(at + 1)), raw: target.slice(at + 1), cut};
}

function trafficPayloadIndexOf(bytes, pattern, from) {
  for (let at = bytes.indexOf(pattern[0], Math.max(0, from)); at >= 0; at = bytes.indexOf(pattern[0], at + 1)) {
    if (at + pattern.length > bytes.length) return -1;
    let index = 1;
    while (index < pattern.length && bytes[at + index] === pattern[index]) index += 1;
    if (index === pattern.length) return at;
  }
  return -1;
}

function trafficPayloadPartHeaders(head) {
  const fields = {name: null, filename: null, type: null};
  for (const line of head.split('\r\n')) {
    const colon = line.indexOf(':');
    if (colon < 0) continue;
    const field = line.slice(0, colon).trim().toLowerCase(), value = line.slice(colon + 1).trim();
    if (field === 'content-type') fields.type = value;
    if (field !== 'content-disposition') continue;
    for (const match of value.matchAll(/;\s*(name|filename)\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^;\s]*))/gi)) {
      fields[match[1].toLowerCase()] = match[2] === undefined ? match[3] : match[2].replace(/\\(.)/g, '$1');
    }
  }
  return fields;
}

// The record keeps only type/subtype, so the boundary is read from the first line.
function trafficPayloadMultipart(bytes) {
  const lineEnd = trafficPayloadIndexOf(bytes, [13, 10], 0);
  if (lineEnd < 3 || lineEnd > 80) return null;
  const decoder = new TextDecoder();
  const boundary = /^--([\x21-\x7e][\x20-\x7e]{0,69})$/.exec(decoder.decode(bytes.subarray(0, lineEnd)).trimEnd())?.[1];
  if (!boundary) return null;
  const delimiter = new TextEncoder().encode(`\r\n--${boundary}`);
  const parts = [];
  let at = lineEnd + 2, closed = false;
  while (at < bytes.length) {
    const headerEnd = trafficPayloadIndexOf(bytes, [13, 10, 13, 10], at - 2);
    if (headerEnd < 0) {
      parts.push({name: null, filename: null, type: null, size: 0, value: null, cut: true});
      break;
    }
    const start = headerEnd + 4, end = trafficPayloadIndexOf(bytes, delimiter, start);
    const stop = end < 0 ? bytes.length : end;
    const fields = trafficPayloadPartHeaders(decoder.decode(bytes.subarray(at, Math.max(at, headerEnd))));
    let value = null;
    if (fields.filename === null && stop - start <= TRAFFIC_PAYLOAD_FIELD_BYTES) {
      try {
        value = new TextDecoder('utf-8', {fatal: true}).decode(bytes.subarray(start, stop));
      } catch {
        value = null;
      }
    }
    parts.push({...fields, size: stop - start, value, cut: end < 0});
    if (end < 0) break;
    at = end + delimiter.length;
    if (bytes[at] === 45 && bytes[at + 1] === 45) {
      closed = true;
      break;
    }
    const next = trafficPayloadIndexOf(bytes, [13, 10], at);
    if (next < 0) break;
    at = next + 2;
  }
  return {boundary, parts, closed};
}

function trafficPayloadBinary(bytes, type, lossy) {
  if (lossy || TRAFFIC_PAYLOAD_BINARY_TYPES.test(type)) return true;
  for (let index = 0; index < bytes.length; index += 1) {
    const byte = bytes[index];
    if ((byte < 32 && byte !== 9 && byte !== 10 && byte !== 12 && byte !== 13) || byte === 127) return true;
  }
  return false;
}

function trafficPayloadModel(body, view) {
  const bytes = view.bytes ?? new TextEncoder().encode(view.text ?? '');
  const text = view.text ?? new TextDecoder().decode(bytes);
  const type = body.contentType ?? '';
  const model = {bytes, text, type, binary: trafficPayloadBinary(bytes, type, view.lossy), keys: new WeakMap(),
    artifact: view.lossy ? null : view.artifact ?? null};
  if (type.startsWith('multipart/')) {
    model.parts = trafficPayloadMultipart(bytes);
    if (!model.parts) model.parsedNote = 'The multipart boundary could not be read from the first line.';
  } else if (model.binary) {
    return model;
  } else if (type === 'application/x-www-form-urlencoded') {
    model.pairs = trafficPayloadPairs(text);
  } else if (/[/+]json$/.test(type) || /^\s*[[{]/.test(text)) {
    try {
      model.json = {value: JSON.parse(text)};
    } catch {
      if (/json$/.test(type)) {
        model.parsedNote = body.state === 'captured_truncated' ? 'The retained prefix ends before the JSON does, so it is shown as sent.'
          : 'This body is not valid JSON, so it is shown as sent.';
      }
    }
  }
  model.syntax = {mime_type: model.json || /json$/.test(type) ? 'application/json' : type};
  return model;
}

// Source rows of the body: its text, its layout, or one hex window (`hexOffset`) of every byte.
function trafficPayloadSourceRows(model, hexOffset = 0) {
  if (model.binary) {
    if (model.sourceRows?.hexOffset === hexOffset) return model.sourceRows;
    const hex = codeViewHexWindow(model.bytes, hexOffset);
    const range = `bytes ${hex.start.toLocaleString('en-US')} to ${(hex.end - 1).toLocaleString('en-US')} of ${trafficByteCount(hex.total)}`;
    const paged = hex.total > CODE_VIEW_HEX_BYTES;
    return model.sourceRows = {text: hex.text, rows: codeViewRows(hex.text), syntax: {kind: 'bytecode_buffer'}, hex, hexOffset, layout: null,
      note: paged ? `Hex shows ${range}.` : '', what: paged ? `the hex of ${range}` : 'the payload hex'};
  }
  const layout = model.json ? trafficPayloadLayout().layout(model.artifact, model.text, model.syntax, 'json') : null;
  if (model.sourceRows && model.sourceRows.layout === layout && model.sourceRows.status === layout?.status) return model.sourceRows;
  // A pending layout shows only its note: drawing the body as sent until the
  // layout arrived froze the page for over half a second on a 5 MiB body.
  if (layout?.status === 'pending') {
    return model.sourceRows = {text: null, rows: [], syntax: model.syntax, hex: false, layout, status: 'pending', note: codeLayoutNote(layout)};
  }
  const text = layout?.status === 'ready' ? layout.text : model.text;
  return model.sourceRows = {text, rows: codeViewRows(text), syntax: model.syntax, hex: false, layout, status: layout?.status,
    note: codeLayoutNote(layout) ?? ''};
}

// JSON tree. Containers with more than 100 children show ranges of them, so
// one expansion adds at most 100 rows and a large body needs no node cap.
function trafficPayloadKeys(model, value) {
  if (Array.isArray(value)) return null;
  let keys = model.keys.get(value);
  if (!keys) model.keys.set(value, keys = Object.keys(value));
  return keys;
}

function trafficPayloadContainer(value) {
  return value !== null && typeof value === 'object';
}

function trafficPayloadChildren(model, node) {
  const keys = trafficPayloadKeys(model, node.value);
  const count = keys ? keys.length : node.value.length;
  const start = node.group ? node.start : 0, end = node.group ? node.end : count;
  const container = node.group ? node.container : node.id;
  const children = [];
  if (end - start <= TRAFFIC_PAYLOAD_GROUP) {
    for (let index = start; index < end; index += 1) {
      const key = keys ? keys[index] : index;
      children.push({id: `${container}/${JSON.stringify(key)}`, key, value: node.value[key], depth: node.depth + 1, parent: node.id});
    }
    return children;
  }
  let step = TRAFFIC_PAYLOAD_GROUP;
  while ((end - start) / step > TRAFFIC_PAYLOAD_GROUP) step *= TRAFFIC_PAYLOAD_GROUP;
  for (let from = start; from < end; from += step) {
    const to = Math.min(end, from + step);
    children.push({id: `${container}#${from}-${to}`, group: true, start: from, end: to, container, value: node.value,
      depth: node.depth + 1, parent: node.id});
  }
  return children;
}

function trafficPayloadVisible(model, expanded) {
  const rows = [], stack = [{id: '$', key: null, value: model.json.value, depth: 0, parent: null}];
  while (stack.length) {
    const node = stack.pop();
    rows.push(node);
    if ((node.group || trafficPayloadContainer(node.value)) && expanded.has(node.id)) {
      stack.push(...trafficPayloadChildren(model, node).reverse());
    }
  }
  return rows;
}

// Expands the containers and ranges from the root down to one match.
function trafficPayloadExpand(model, expanded, steps) {
  for (const {container, index, count} of steps) {
    expanded.add(container);
    let start = 0, end = count;
    while (end - start > TRAFFIC_PAYLOAD_GROUP) {
      let step = TRAFFIC_PAYLOAD_GROUP;
      while ((end - start) / step > TRAFFIC_PAYLOAD_GROUP) step *= TRAFFIC_PAYLOAD_GROUP;
      const from = start + Math.floor((index - start) / step) * step, to = Math.min(end, from + step);
      expanded.add(`${container}#${from}-${to}`);
      start = from; end = to;
    }
  }
}

// Whether a tree node is a Find match: its own key or, for a leaf, its value.
function trafficPayloadNodeMatches(key, value, needle) {
  return (typeof key === 'string' && key.toLowerCase().includes(needle)) ||
    (!trafficPayloadContainer(value) && String(value).toLowerCase().includes(needle));
}

// Every match in walk order, as its walk frame. The id and expansion steps
// of a match are built when it is shown, so a search costs one walk and a
// frame per match.
function trafficPayloadTreeSearch(model, needle) {
  const matches = [];
  const stack = [{key: null, value: model.json.value, up: null}];
  while (stack.length) {
    const frame = stack.pop(), value = frame.value;
    if (trafficPayloadNodeMatches(frame.key, value, needle)) matches.push(frame);
    if (!trafficPayloadContainer(value)) continue;
    const keys = trafficPayloadKeys(model, value), count = keys ? keys.length : value.length;
    for (let index = count - 1; index >= 0; index -= 1) {
      const key = keys ? keys[index] : index;
      stack.push({key, value: value[key], up: frame, index, count});
    }
  }
  return matches;
}

function trafficPayloadTreeMatch(frame) {
  if (frame.match) return frame.match;
  const path = [];
  for (let at = frame; at.up; at = at.up) path.unshift(at);
  let id = '$';
  const steps = path.map(at => {
    const step = {container: id, index: at.index, count: at.count};
    id = `${id}/${JSON.stringify(at.key)}`;
    return step;
  });
  return frame.match = {id, steps};
}

// Find over every section of the tab, with an exact count. Each section adds
// parts: a list of tree frames or row indices, or a count of the source text
// or hex kept in the background over the whole document (source_syntax.js),
// whose memory follows the document, not its matches. Only the body, the last
// section, can hold a running count, so earlier ranks never move.
function trafficPayloadNoFind() {
  return {query: '', needle: '', parts: [], rank: 0, reveal: false, memo: null};
}

function trafficPayloadStopFind(find) {
  for (const part of find.parts) cancelSourceFind(part.search);
}

function trafficPayloadFindTotal(find) {
  return find.parts.reduce((sum, part) => sum + (part.search ? part.search.total : part.list.length), 0);
}

function trafficPayloadFindRunning(find) {
  return find.parts.find(part => part.search?.status === 'running')?.search ?? null;
}

// The current match: its section and part with the row, tree id and steps,
// or document offset that shows it; null without one.
function trafficPayloadFindCurrent(find) {
  const total = trafficPayloadFindTotal(find);
  if (find.memo?.rank === find.rank && find.memo.parts === find.parts && find.memo.total === total) return find.memo.current;
  let rank = find.rank, current = null;
  for (const part of find.parts) {
    const count = part.search ? part.search.total : part.list.length;
    if (rank >= count) {
      rank -= count;
      continue;
    }
    current = part.search ? {section: part.section, part, offset: sourceFindMatch(part.search, rank)?.offset ?? -1}
      : part.tree ? {section: part.section, part, ...trafficPayloadTreeMatch(part.list[rank])} : {section: part.section, part, row: part.list[rank]};
    break;
  }
  find.memo = {rank: find.rank, parts: find.parts, total, current};
  return current;
}

function trafficPayloadNodeValue(model, node) {
  if (!node.group) return node.value;
  const keys = trafficPayloadKeys(model, node.value);
  return keys ? Object.fromEntries(keys.slice(node.start, node.end).map(key => [key, node.value[key]])) : node.value.slice(node.start, node.end);
}

function trafficPayloadLeaf(model, value) {
  if (Array.isArray(value)) return [`Array(${value.length})`, 'meta'];
  if (trafficPayloadContainer(value)) {
    const count = trafficPayloadKeys(model, value).length;
    return [`{…} ${count} ${count === 1 ? 'key' : 'keys'}`, 'meta'];
  }
  if (typeof value === 'string') {
    const shown = JSON.stringify(value.slice(0, TRAFFIC_PAYLOAD_LEAF_UNITS));
    return [value.length > TRAFFIC_PAYLOAD_LEAF_UNITS ? `${shown.slice(0, -1)}…"` : shown, 'string'];
  }
  return [String(value), typeof value === 'number' ? 'number' : 'literal'];
}
