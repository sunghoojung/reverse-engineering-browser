/* The agent dock's pure models, a part of the dock (agent_panel.js makes it
 * first, with createAgentPanelModel): the safe markdown subset, citation
 * tokens and their check against retained evidence, pins cut on a character
 * boundary, the web view's transcript byte budget, and the four permission
 * levels with the words consent shows. No DOM and no dock state. It also
 * publishes RebAgentModel, which tools/check-agent-panel.mjs exercises. This
 * file loads before agent_panel.js. */
function createAgentPanelModel() {
  'use strict';

  // One tool result is at most the projection's 128 KiB inline limit, so 6 MiB
  // keeps about 46 full-size results in the web view, or a far longer chat.
  // Older rows leave the view with a visible label and stay in the local file.
  const WEB_BUDGET_BYTES = 6 * 1024 * 1024;

  // A pin holds what a selection realistically is: a function, a request body.
  // A pin matches the projection's inline limit; a turn holds a few of them.
  const PIN_BYTES = 128 * 1024;
  const PIN_TOTAL_BYTES = 512 * 1024;
  const CITE_KEYS = new Set(['session', 'process', 'sequence', 'artifact', 'offset']);

  const encoder = new TextEncoder();
  const utf8Bytes = text => encoder.encode(String(text ?? '')).length;
  function formatBytes(bytes) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10240 ? 1 : 0)} KiB`;
    return `${(bytes / 1048576).toFixed(1)} MiB`;
  }

  /* ---- Pure models: exercised directly by tools/check-agent-panel.mjs ---- */

  // Tokens the model was asked to emit. Any other shape stays ordinary text.
  function parseCitation(body) {
    const fields = {};
    for (const part of String(body).trim().split(/\s+/)) {
      const match = /^([a-z]+)=([0-9]{1,20})$/.exec(part);
      if (!match || !CITE_KEYS.has(match[1]) || Object.hasOwn(fields, match[1])) return null;
      fields[match[1]] = match[2];
    }
    if (!fields.session) return null;
    if (fields.artifact) return Object.hasOwn(fields, 'process') || Object.hasOwn(fields, 'sequence') ? null : fields;
    return fields.process && fields.sequence && !fields.offset ? fields : null;
  }
  const citeKey = fields => ['session', 'process', 'sequence', 'artifact', 'offset'].map(key => fields[key] ?? '').join(':');
  function citeLabel(fields) {
    if (fields.artifact) return `S${fields.session} · A${fields.artifact}${fields.offset === undefined ? '' : ` · +${fields.offset}`}`;
    return `S${fields.session} · P${fields.process} · E${fields.sequence}`;
  }

  // Inline tokens: **bold**, `code`, *em* and [cite ...]. Nothing else is special.
  function parseInline(text) {
    const tokens = [];
    const pattern = /`([^`\n]{1,4096})`|\*\*([^*\n]{1,4096})\*\*|(?<![*\w])\*([^*\n]{1,4096})\*(?![*\w])|\[cite\s+([^\]\n]{1,200})\]/g;
    let last = 0;
    for (const match of String(text).matchAll(pattern)) {
      const citation = match[4] !== undefined ? parseCitation(match[4]) : undefined;
      if (citation === null) continue;
      if (match.index > last) tokens.push({type: 'text', text: text.slice(last, match.index)});
      if (match[1] !== undefined) tokens.push({type: 'code', text: match[1]});
      else if (match[2] !== undefined) tokens.push({type: 'strong', text: match[2]});
      else if (match[3] !== undefined) tokens.push({type: 'em', text: match[3]});
      else tokens.push({type: 'cite', fields: citation, raw: match[0]});
      last = match.index + match[0].length;
    }
    if (last < text.length) tokens.push({type: 'text', text: text.slice(last)});
    return tokens;
  }

  // The safe subset: paragraphs, headings, lists and fenced code. Raw HTML is
  // not a block type, so `<script>` reaches the DOM only as literal text.
  function parseMarkdown(source) {
    const blocks = [];
    const lines = String(source ?? '').split('\n');
    let paragraph = [], list = null, code = null;
    const flushParagraph = () => {
      if (paragraph.length) blocks.push({type: 'paragraph', inline: parseInline(paragraph.join(' '))});
      paragraph = [];
    };
    const flushList = () => { if (list) blocks.push(list); list = null; };
    for (const line of lines) {
      if (code) {
        if (/^\s*```\s*$/.test(line)) { blocks.push({type: 'code', lang: code.lang, text: code.lines.join('\n')}); code = null; }
        else code.lines.push(line);
        continue;
      }
      const fence = /^\s*```\s*([\w.+#-]{0,32})\s*$/.exec(line);
      if (fence) { flushParagraph(); flushList(); code = {lang: fence[1], lines: []}; continue; }
      if (!line.trim()) { flushParagraph(); flushList(); continue; }
      const heading = /^(#{1,4})\s+(.+?)\s*#*\s*$/.exec(line);
      if (heading) { flushParagraph(); flushList(); blocks.push({type: 'heading', level: heading[1].length, inline: parseInline(heading[2])}); continue; }
      const item = /^\s*(?:([-*+])|(\d{1,9})\.)\s+(.+)$/.exec(line);
      if (item) {
        flushParagraph();
        const ordered = Boolean(item[2]);
        if (!list || list.ordered !== ordered) { flushList(); list = {type: 'list', ordered, items: []}; }
        list.items.push(parseInline(item[3]));
        continue;
      }
      flushList();
      paragraph.push(line.trim());
    }
    if (code) blocks.push({type: 'code', lang: code.lang, text: code.lines.join('\n'), open: true});
    flushParagraph(); flushList();
    return blocks;
  }

  // At most `end` code units, never stopping on half a character: a surrogate
  // left without its pair, split by the cut or already alone, stays out.
  function clipUnits(text, end) {
    if (end >= text.length) return text;
    const half = at => text.charCodeAt(at) & 0xfc00;
    while (end > 0 && (half(end - 1) === 0xd800 || (half(end - 1) === 0xdc00 && half(end - 2) !== 0xd800))) end -= 1;
    return text.slice(0, end);
  }

  function clipPin(text, limit = PIN_BYTES) {
    const totalBytes = utf8Bytes(text);
    if (totalBytes <= limit) return {text, totalBytes, truncated: false};
    let low = 0, high = text.length;
    while (low < high) {
      const middle = Math.ceil((low + high) / 2);
      if (utf8Bytes(text.slice(0, middle)) <= limit) low = middle; else high = middle - 1;
    }
    return {text: clipUnits(text, low), totalBytes, truncated: true};
  }

  function rowBytes(row) {
    // JavaScript strings are UTF-16, so this counts what the view actually holds.
    const strings = [row.text, row.result, row.arguments, row.context];
    return strings.reduce((total, value) => total + 2 * (value?.length ?? 0), 256);
  }

  function createTranscriptModel(budget = WEB_BUDGET_BYTES) {
    let rows = [], bytes = 0, droppedRows = 0, droppedBytes = 0;
    const size = new Map();
    const measure = row => {
      const next = rowBytes(row);
      bytes += next - (size.get(row.id) ?? 0);
      size.set(row.id, next);
    };
    const enforce = keep => {
      while (bytes > budget && rows.length > 1) {
        const index = rows.findIndex(row => row.id !== keep);
        if (index < 0) break;
        const [removed] = rows.splice(index, 1);
        bytes -= size.get(removed.id) ?? 0;
        droppedBytes += size.get(removed.id) ?? 0;
        size.delete(removed.id);
        droppedRows += 1;
      }
    };
    return {
      rows: () => rows,
      get: id => rows.find(row => row.id === id),
      add(row) { rows.push(row); measure(row); enforce(row.id); return row; },
      prepend(older) {
        rows = [...older, ...rows];
        older.forEach(measure);
        // A loaded page is a deliberate request, so it may use spare budget only.
        enforce(rows.at(-1)?.id);
      },
      update(id, patch) {
        const row = rows.find(candidate => candidate.id === id);
        if (!row) return null;
        Object.assign(row, patch);
        measure(row);
        enforce(row.id);
        return row;
      },
      appendText(id, delta) {
        const row = rows.find(candidate => candidate.id === id);
        if (!row) return null;
        row.text += delta;
        measure(row);
        enforce(row.id);
        return row;
      },
      clear() { rows = []; size.clear(); bytes = 0; droppedRows = 0; droppedBytes = 0; },
      stats: () => ({bytes, droppedRows, droppedBytes, count: rows.length, budget}),
    };
  }

  // Only exact, retained identities become links. A model cannot create one by
  // naming an identifier the store does not have.
  async function verifyCitation(fields, {artifacts, events, fetchArtifact, fetchEvents}) {
    if (fields.artifact) {
      let match = artifacts.filter(item => String(item.session_id) === fields.session && String(item.artifact_id) === fields.artifact);
      if (!match.length) match = (await fetchArtifact(fields.session, fields.artifact).catch(() => []));
      if (match.length !== 1) return {status: 'unverified', reason: match.length ? 'ambiguous' : 'not found'};
      const artifact = match[0];
      if (fields.offset !== undefined && !(Number.isSafeInteger(Number(fields.offset)) && Number(fields.offset) <= artifact.byte_size)) {
        return {status: 'unverified', reason: 'offset out of range'};
      }
      return {status: 'verified', kind: 'artifact', artifact};
    }
    const matches = list => list.filter(event => String(event.session_id) === fields.session &&
      String(event.process_id) === fields.process && String(event.sequence_number) === fields.sequence);
    let match = matches(events);
    if (!match.length) match = matches(await fetchEvents(fields.session, fields.process).catch(() => []));
    if (match.length !== 1) return {status: 'unverified', reason: match.length ? 'ambiguous' : 'not retained'};
    return {status: 'verified', kind: 'event', event: match[0]};
  }

  // The four permission levels, lowest first, named as native and
  // `reb-api mcp --permission` name them. Native holds the level and decides
  // each call; this page only asks for one and shows it.
  const PERMISSIONS = Object.freeze([
    {id: 'read-only', label: 'Read only', short: 'Read only',
      text: 'Reads structural results and changes nothing.'},
    {id: 'ask', label: 'Ask for actions', short: 'Ask',
      text: 'Each action needs Allow once.'},
    {id: 'auto', label: 'Auto-approve actions', short: 'Auto-approve',
      text: 'Actions run without asking.'},
    {id: 'full', label: 'Full access', short: 'Full access',
      text: 'Also reads content and runs its own sessions.'},
  ]);
  const permissionRank = id => PERMISSIONS.findIndex(level => level.id === id);
  const permissionInfo = id => PERMISSIONS[Math.max(0, permissionRank(id))];
  // Consent is the only confirmation, so these say plainly what changes.
  const AUTO_WARNING = 'Actions run without asking you first: capture controls such as Stop and Clear, the Console in a connected document, saved local state (Collection, notebook, Analyst scripts, invocation sites) and the owned VM fixture.';
  const STAYS_VISIBLE = 'Every call and its result stays in the transcript, and Stop or Turn off ends it at once.';
  // Exactly what Full access adds to what leaves this Mac.
  const FULL_LEAVES = Object.freeze(['JavaScript and other source text', 'Wasm bytes and disassembly', 'VM bytecode',
    'Request and response bodies', 'Cookie values and credential headers such as Authorization',
    'Every content field of tool results']);
  const FULL_SESSIONS = 'Actions run without asking, and it runs its own live capture sessions, with real clicks and keys. They capture what yours do, request content and Canvas images included, and it can start a complete recording, which slows the page and can use many gigabytes of disk.';

  globalThis.RebAgentModel = {parseMarkdown, parseInline, parseCitation, clipPin, createTranscriptModel, verifyCitation, formatBytes,
    WEB_BUDGET_BYTES, PIN_BYTES, PIN_TOTAL_BYTES, PERMISSIONS, AUTO_WARNING, FULL_LEAVES};

  return {PIN_BYTES, PIN_TOTAL_BYTES, utf8Bytes, formatBytes, citeKey, citeLabel, parseMarkdown, clipUnits, clipPin, createTranscriptModel, verifyCitation,
    PERMISSIONS, permissionRank, permissionInfo, AUTO_WARNING, STAYS_VISIBLE, FULL_LEAVES, FULL_SESSIONS};
}
