// Source documents for the code view: the sparse line index, windows, Find
// and its chunked counts, source names and the inert hex view. No DOM,
// network, or application state. The rest of the source display loads after
// this file, in this order: source_syntax_mapping.js (offsets between an
// original and its derived or formatted text), source_syntax_pretty.js (the
// in-page pretty printer), source_syntax_tokens.js (token kinds and the
// JavaScript and JSON lexer) and source_syntax_highlight.js (the CSS, markup
// and Wasm lexers and the windowed highlighter). The layout Worker
// (source_format.js) imports all five.

      function findSourceOccurrences(lines, query, limit = 1000) {
        const matches = [];
        if (!query) return {matches, truncated: false};
        const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        // RegExp indexes preserve source UTF-16 offsets even when case folding
        // would change the length of an earlier character (for example U+0130).
        const pattern = new RegExp(escaped, 'giu');
        for (let line = 0; line < lines.length; line += 1) {
          pattern.lastIndex = 0;
          let match;
          while ((match = pattern.exec(lines[line])) !== null) {
            if (matches.length === limit) return {matches, truncated: true};
            matches.push({line, column: match.index, length: match[0].length});
          }
        }
        return {matches, truncated: false};
      }

      // One selected document owns this sparse index: one anchor per 128 lines
      // of a document of any length. No array is allocated per newline, and
      // excerpts never normalize CRLF, BOMs or UTF-16 positions.
      const SOURCE_WINDOW_LINES = 1000;
      const SOURCE_WINDOW_COLUMN_LIMIT = 16384;
      const SOURCE_WINDOW_OTHER_COLUMNS = 512;
      function sourceDocumentIndex(text) {
        const anchors = [0];
        let lineCount = 1;
        for (let offset = text.indexOf('\n'); offset >= 0; offset = text.indexOf('\n', offset + 1)) {
          if (lineCount % 128 === 0) anchors.push(offset + 1);
          lineCount++;
        }
        return {text, length: text.length, anchors, lineCount};
      }
      // One page of a longer document: absolute lines from lineBase, offsets within the page text.
      function sourcePageIndex(text, lineBase, lineCount) {
        const index = sourceDocumentIndex(text);
        return Object.assign(index, {lineBase, pageLines: index.lineCount, lineCount});
      }
      function sourceDocumentOffset(index, line) {
        line -= index.lineBase ?? 0;
        if (!Number.isSafeInteger(line) || line < 0 || line >= (index.pageLines ?? index.lineCount)) return null;
        let current = Math.floor(line / 128) * 128;
        let offset = index.anchors[Math.floor(line / 128)];
        while (current++ < line) offset = index.text.indexOf('\n', offset) + 1;
        return offset;
      }
      // Ascending lookups continue from the previous line instead of rescanning
      // from its anchor, which matters inside one very long line.
      function sourceDocumentPosition(index, offset) {
        if (!Number.isSafeInteger(offset) || offset < 0 || offset > index.length) return null;
        let cursor = index.cursor;
        if (!cursor || offset < cursor.start) {
          let low = 0, high = index.anchors.length - 1;
          while (low < high) {
            const middle = Math.ceil((low + high) / 2);
            if (index.anchors[middle] <= offset) low = middle; else high = middle - 1;
          }
          const start = index.anchors[low];
          cursor = index.cursor = {start, line: low * 128, newline: index.text.indexOf('\n', start)};
        }
        while (cursor.newline >= 0 && cursor.newline < offset) {
          cursor.start = cursor.newline + 1; cursor.line++;
          cursor.newline = index.text.indexOf('\n', cursor.start);
        }
        return {line: (index.lineBase ?? 0) + cursor.line, column: offset - cursor.start};
      }
      function sourceDocumentLine(index, line) {
        const start = sourceDocumentOffset(index, line);
        if (start === null) return null;
        const newline = index.text.indexOf('\n', start);
        const end = newline < 0 ? index.length : Math.min(newline, index.length);
        return {start, end, length: end - start};
      }
      // The Find pattern for a query: a single-line literal whose syntax
      // characters are all escaped, so it has no quantifier to backtrack and
      // every scan is linear. Unicode case folding applies unless the caller
      // asks to match case.
      function sourceFindPattern(query, matchCase = false) {
        if (!query) return {pattern: null, error: ''};
        if (query.length > 512) return {pattern: null, error: 'Find accepts at most 512 UTF-16 code units.'};
        if (/[\r\n\u2028\u2029]/u.test(query)) return {pattern: null, error: 'Find uses a single-line literal; line separators are not supported.'};
        return {pattern: new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), matchCase ? 'gu' : 'giu'), error: ''};
      }
      function sourceDocumentMatches(index, query, limit = 1000, acceptLine = null, matchCase = false) {
        const matches = [];
        const {pattern, error} = sourceFindPattern(query, matchCase);
        if (!pattern) return {matches, truncated: false, error};
        const text = index.text;
        let match, line = index.lineBase ?? 0, lineStart = 0, newline = text.indexOf('\n');
        while ((match = pattern.exec(text)) !== null) {
          while (newline >= 0 && newline < match.index) {line++; lineStart = newline + 1; newline = text.indexOf('\n', lineStart);}
          if (acceptLine && !acceptLine(line)) continue;
          if (matches.length === limit) return {matches, truncated: true, error: ''};
          matches.push({line, column: match.index - lineStart, offset: match.index, length: match[0].length});
        }
        return {matches, truncated: false, error: ''};
      }

      // Find in a document of any size. A search counts its matches chunk by
      // chunk in short slices between tasks, so typing stays responsive, and it
      // keeps one count per chunk: memory follows the document, not the number
      // of matches, and match n is found again by rescanning its one chunk.
      // Offsets are the document's: UTF-16 units of a text, or the units of a
      // hex view's rows laid end to end.
      const SOURCE_FIND_CHUNK_UNITS = 64 * 1024;
      const SOURCE_FIND_SLICE_MS = 12;
      // A text: chunk c holds the matches that start in its 64 Ki units. A
      // match may run into the next chunk, whose rescan then starts after it.
      function sourceFindTextDocument(text) {
        const units = SOURCE_FIND_CHUNK_UNITS;
        return {kind: 'text', source: text, chunkUnits: units, chunks: Math.max(1, Math.ceil(text.length / units)),
          span: chunk => ({text, start: chunk * units, end: Math.min(text.length, (chunk + 1) * units), base: 0})};
      }
      // A hex view: one chunk per page of rows, formatted when it is scanned. A
      // row ends in a newline, which no text query holds, so its matches never
      // leave their page. A byte string can run into the next rows, so a search
      // for one asks for `tail` rows past the page.
      function sourceFindHexDocument(bytes) {
        const layout = sourceHexLayout(bytes.length), units = SOURCE_HEX_PAGE_ROWS * layout.rowUnits;
        let cached = null;
        return {kind: 'hex', source: bytes, chunkUnits: units, rowUnits: layout.rowUnits,
          chunks: Math.max(1, Math.ceil(sourceHexRows(bytes) / SOURCE_HEX_PAGE_ROWS)),
          span: (chunk, tail = 0) => {
            if (cached?.chunk !== chunk || cached.tail !== tail) {
              const text = sourceHexText(bytes, chunk * SOURCE_HEX_PAGE_ROWS, SOURCE_HEX_PAGE_ROWS + tail, layout);
              cached = {chunk, tail, span: {text, start: 0, end: Math.min(text.length, units), base: chunk * units}};
            }
            return cached.span;
          }};
      }
      // Two or more bytes typed with or without spaces between them. One pair
      // of digits stays text: it is as likely part of an address.
      function sourceFindHexBytes(query) {
        return /^\s*(?:[0-9a-f]{2}\s*){2,}$/i.test(query) ? query.match(/[0-9a-f]{2}/gi) : null;
      }
      // Finds the bytes in a hex view's cells, also where they continue on the
      // next row (past the printable column and the address), or the query as
      // printed. Every part has one fixed width, so a scan stays linear.
      function sourceFindHexPattern(document, bytes, literal) {
        const next = `(?: |  \\|[^\\n]{16}\\|\\n[0-9a-f]{${document.rowUnits - 70}}  )`;
        return new RegExp(`${bytes.join(next)}|${literal.source}`, literal.flags);
      }
      // The cells a match covers, one part per row it runs over.
      function sourceFindHexParts(document, match) {
        const {rowUnits} = document, cells = rowUnits - 68, end = match.offset + match.length;
        const first = Math.floor(match.offset / rowUnits), last = Math.floor((end - 1) / rowUnits);
        return Array.from({length: last - first + 1}, (_, index) => {
          const line = first + index, column = index ? cells : match.offset % rowUnits;
          return {line, column, length: (line === last ? end - line * rowUnits : cells + 47) - column};
        });
      }
      // Calls visit(offset, length) for each match that starts in the span,
      // from `from`, until visit returns false. The scanned text ends one
      // longest match past the span, so each exec stays within one chunk.
      function sourceFindSpan(search, chunk, visit) {
        const span = search.document.span(chunk, search.tail), {text} = span;
        const from = Math.max(span.start, (search.resume.get(chunk) ?? 0) - span.base);
        const stop = Math.min(text.length, span.end + search.margin);
        const window = from === 0 && stop === text.length ? text : text.slice(from, stop);
        const {pattern} = search;
        pattern.lastIndex = 0;
        for (let match = pattern.exec(window); match !== null; match = pattern.exec(window)) {
          const index = from + match.index;
          if (index >= span.end) break;
          if (index + match[0].length > span.end) search.resume.set(chunk + 1, span.base + index + match[0].length);
          if (visit(span.base + index, match[0].length) === false) return;
        }
      }
      // Starts a search; the first slice runs now. `onProgress` follows each
      // later slice until the last chunk is counted.
      function startSourceFind(document, query, {matchCase = false, onProgress = () => {}, schedule = step => setTimeout(step, 0),
        now = () => (globalThis.performance ?? Date).now(), sliceMs = SOURCE_FIND_SLICE_MS} = {}) {
        const {pattern: literal, error} = sourceFindPattern(query, matchCase);
        const bytes = literal && document.kind === 'hex' ? sourceFindHexBytes(query) : null;
        const pattern = bytes ? sourceFindHexPattern(document, bytes, literal) : literal;
        // The rows a byte string can run into past its first one.
        const tail = bytes ? Math.ceil((bytes.length - 1) / 16) : 0;
        const search = {document, query, matchCase, pattern, error, status: pattern ? 'running' : error ? 'error' : 'done',
          counts: new Uint32Array(document.chunks), resume: new Map(), scanned: 0, total: 0, tail,
          // The longest match: case folding keeps a code point's count but may pair a BMP unit with a surrogate pair.
          margin: 2 * query.length + (bytes ? 3 * bytes.length + tail * document.rowUnits : 0), cancelled: false};
        if (!pattern) return search;
        const step = scheduled => {
          if (search.cancelled) return;
          const until = now() + sliceMs;
          do {
            let count = 0;
            sourceFindSpan(search, search.scanned, () => {count++;});
            search.counts[search.scanned++] = count;
            search.total += count;
          } while (search.scanned < document.chunks && now() < until);
          if (search.scanned === document.chunks) search.status = 'done';
          else schedule(() => step(true));
          if (scheduled) onProgress(search);
        };
        step(false);
        return search;
      }
      function cancelSourceFind(search) {
        if (search) search.cancelled = true;
      }
      // Match `rank` among those counted so far, as {offset, length}, or null.
      function sourceFindMatch(search, rank) {
        if (!Number.isSafeInteger(rank) || rank < 0 || rank >= search.total) return null;
        let chunk = 0;
        while (rank >= search.counts[chunk]) rank -= search.counts[chunk++];
        let found = null;
        sourceFindSpan(search, chunk, (offset, length) => {
          if (rank-- > 0) return true;
          found = {offset, length};
          return false;
        });
        return found;
      }
      // Matches that start in [from, to), rescanning only the chunks that hold one.
      function sourceFindBetween(search, from, to) {
        const found = [], units = search.document.chunkUnits;
        for (let chunk = Math.max(0, Math.floor(from / units)), last = Math.min(search.scanned, Math.ceil(to / units)) - 1; chunk <= last; chunk++) {
          if (!search.counts[chunk]) continue;
          sourceFindSpan(search, chunk, (offset, length) => {
            if (offset >= to) return false;
            if (offset >= from) found.push({offset, length});
            return true;
          });
        }
        return found;
      }
      // For ascending ranges [start, end): whether each holds the start of a match.
      // A chunk with matches that lies inside a range answers without a rescan.
      function sourceFindMarks(search, ranges) {
        const units = search.document.chunkUnits;
        let cached = -1, starts = [];
        return ranges.map(([start, end]) => {
          for (let chunk = Math.max(0, Math.floor(start / units)), last = Math.min(search.scanned, Math.ceil(end / units)) - 1; chunk <= last; chunk++) {
            if (!search.counts[chunk]) continue;
            if (chunk * units >= start && (chunk + 1) * units <= end) return true;
            if (cached !== chunk) {
              starts = [];
              sourceFindSpan(search, chunk, offset => {starts.push(offset);});
              cached = chunk;
            }
            let low = 0, high = starts.length;
            while (low < high) {const middle = (low + high) >> 1; if (starts[middle] < start) low = middle + 1; else high = middle;}
            if (low < starts.length && starts[low] < end) return true;
          }
          return false;
        });
      }
      function sourceDocumentExcerpt(index, line, column = 0, maximum = SOURCE_WINDOW_OTHER_COLUMNS) {
        const bounds = sourceDocumentLine(index, line);
        if (!bounds) return null;
        const requested = Math.max(0, Math.min(bounds.length, Number.isSafeInteger(column) ? column : 0));
        let start = Math.max(0, Math.min(bounds.length - maximum, requested - Math.floor(maximum / 4)));
        let end = Math.min(bounds.length, start + maximum);
        // Never split a scalar at a visual-window boundary. Absolute positions
        // stay in UTF-16; exact evidence byte ranges remain separately verified.
        const low = at => {const code = index.text.charCodeAt(bounds.start + at); return code >= 0xdc00 && code <= 0xdfff;};
        if (start && low(start)) start--;
        if (end < bounds.length && low(end)) end--;
        return {line, offset: bounds.start, columnStart: start, columnEnd: end, fullLength: bounds.length,
          text: index.text.slice(bounds.start + start, bounds.start + end)};
      }
      function sourceDocumentWindow(index, line = 0, column = 0) {
        const base = index.lineBase ?? 0, last = base + (index.pageLines ?? index.lineCount) - 1;
        const target = Math.max(base, Math.min(last, Number.isSafeInteger(line) ? line : 0));
        column = Math.max(0, Math.min(sourceDocumentLine(index, target).length, Number.isSafeInteger(column) ? column : 0));
        const start = base + Math.floor((target - base) / SOURCE_WINDOW_LINES) * SOURCE_WINDOW_LINES;
        const end = Math.min(last + 1, start + SOURCE_WINDOW_LINES);
        const rows = [];
        for (let at = start; at < end; at++) rows.push(sourceDocumentExcerpt(index, at, at === target ? column : 0,
          at === target ? SOURCE_WINDOW_COLUMN_LIMIT : SOURCE_WINDOW_OTHER_COLUMNS));
        return {start, end, line: target, column, rows};
      }

      function sourceName(source) {
        // Kept inside sourceName: the navigator check extracts this function
        // through the following formatByteSize declaration.
        const fileName = () => {
          if (!source?.url) return '';
          try {
            const url = new URL(source.url);
            // A page at the root has no file name: it goes by its host, as in Traffic.
            return url.pathname.split('/').filter(Boolean).at(-1) || (/^https?:$/.test(url.protocol) ? `${url.host}/` : '');
          } catch {
            return String(source.url).split('/').filter(Boolean).at(-1) || '';
          }
        };
        const wasm = source?.kind === 'wasm' || String(source?.mime_type ?? '').split(';', 1)[0].toLowerCase() === 'application/wasm' || source?.language === 'WebAssembly';
        const file = fileName();
        if (wasm) {
          if (file.toLowerCase().endsWith('.wasm')) return file;
          const origin = String(source?.capture_origin || 'module').replaceAll('_', ' ');
          return `wasm ${origin}`;
        }
        if (!source?.url) return `artifact-${source?.artifact_id}`;
        return file || source.url;
      }

      function formatByteSize(bytes) {
        if (bytes < 1024) return `${bytes} ${bytes === 1 ? 'byte' : 'bytes'}`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
        return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
      }

      // Binary artifacts render as an inert hex view of their retained bytes,
      // never as decoded text. Guest bytecode has no text representation.
      function sourceHexArtifact(source) {
        return source?.kind === 'wasm' || source?.kind === 'bytecode_buffer';
      }

      // Whether a source's retained bytes are loaded: as decoded text, or as
      // the bytes its hex view formats.
      function sourcePreviewLoaded(source) {
        return source?.content !== undefined || source?.hexBytes !== undefined;
      }

      // A hex row is an address of at least 8 digits, 16 bytes and their
      // printable column, then a newline: 78 UTF-16 units below 4 GiB. Every row
      // of one view has the same width, so row r starts at r * rowUnits.
      const SOURCE_HEX_PAGE_ROWS = 1000;
      const SOURCE_HEX_DIGITS = '0123456789abcdef';
      // A byte's two digits and its printable column character, as character codes.
      const SOURCE_HEX_CODES = (() => {
        const codes = new Uint8Array(768);
        for (let byte = 0; byte < 256; byte++) {
          codes[byte * 3] = SOURCE_HEX_DIGITS.charCodeAt(byte >> 4);
          codes[byte * 3 + 1] = SOURCE_HEX_DIGITS.charCodeAt(byte & 15);
          codes[byte * 3 + 2] = byte >= 32 && byte < 127 ? byte : 46;
        }
        return codes;
      })();
      let sourceHexDecoder;
      function sourceHexLayout(byteLength, base = 0) {
        const digits = Math.max(8, Math.max(0, base + byteLength - 1).toString(16).length);
        return {base, digits, rowUnits: digits + 70};
      }
      function sourceHexRows(bytes) {
        return Math.max(1, Math.ceil(bytes.length / 16));
      }
      // Rows first..first+count of `bytes` without a trailing newline. Each
      // character is written once into one buffer, so a page costs about as much
      // as copying its text.
      function sourceHexText(bytes, first = 0, count = Infinity, layout = sourceHexLayout(bytes.length)) {
        const start = Math.min(bytes.length, first * 16), end = Math.min(bytes.length, start + Math.min(count, Number.MAX_SAFE_INTEGER / 16) * 16);
        if (end <= start) return '';
        const {base, digits, rowUnits} = layout, rows = Math.ceil((end - start) / 16), hexAt = digits + 2, textAt = digits + 52;
        const units = new Uint8Array(rows * rowUnits - 1 - (16 - (end - start - (rows - 1) * 16)));
        let at = 0;
        for (let offset = start; offset < end; offset += 16) {
          const row = at, length = Math.min(16, end - offset);
          let address = base + offset;
          for (let digit = digits - 1; digit >= 0; digit--) {units[row + digit] = SOURCE_HEX_DIGITS.charCodeAt(address % 16); address = Math.floor(address / 16);}
          units.fill(32, row + digits, row + textAt);
          units[row + textAt - 1] = 124;
          for (let index = 0; index < length; index++) {
            const code = bytes[offset + index] * 3, cell = row + hexAt + index * 3;
            units[cell] = SOURCE_HEX_CODES[code];
            units[cell + 1] = SOURCE_HEX_CODES[code + 1];
            units[row + textAt + index] = SOURCE_HEX_CODES[code + 2];
          }
          units[row + textAt + length] = 124;
          at = row + textAt + length + 1;
          if (at < units.length) units[at++] = 10;
        }
        // Every unit is ASCII, which Latin-1 decodes as itself.
        sourceHexDecoder ??= typeof TextDecoder === 'function' ? new TextDecoder('latin1') : null;
        if (sourceHexDecoder) return sourceHexDecoder.decode(units);
        let text = '';
        for (let from = 0; from < units.length; from += 8192) text += String.fromCharCode.apply(null, units.subarray(from, from + 8192));
        return text;
      }
      // `base` is the offset of the first byte, for a window into a longer body.
      function formatWasmHex(buffer, base = 0) {
        const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
        return sourceHexText(bytes, 0, Infinity, sourceHexLayout(bytes.length, base));
      }
      // The byte under `column` of hex row `line`: one of its two digits or its
      // printable character; null on an address, a separator or past the end.
      function sourceHexColumnByte(page, line, column) {
        const digits = page.rowUnits - 70, first = line * 16, length = Math.min(16, page.bytes.length - first);
        const hex = column - digits - 2, text = column - digits - 52;
        const index = hex >= 0 && hex < 47 && hex % 3 !== 2 ? Math.floor(hex / 3) : text >= 0 ? text : -1;
        return index >= 0 && index < length ? first + index : null;
      }
      // The page of a hex view that holds row `line`, read by the editor as a
      // page of a longer document; `row(line)` is that row's first byte.
      function sourceHexPage(bytes, line = 0) {
        const lineCount = sourceHexRows(bytes), pages = Math.ceil(lineCount / SOURCE_HEX_PAGE_ROWS);
        const block = Math.max(0, Math.min(pages - 1, Math.floor((Number.isSafeInteger(line) ? line : 0) / SOURCE_HEX_PAGE_ROWS)));
        const layout = sourceHexLayout(bytes.length), lineBase = block * SOURCE_HEX_PAGE_ROWS;
        return {hex: true, bytes, block, lineBase, lineCount, rowUnits: layout.rowUnits,
          text: sourceHexText(bytes, lineBase, SOURCE_HEX_PAGE_ROWS, layout),
          row: row => row >= lineBase && row < Math.min(lineCount, lineBase + SOURCE_HEX_PAGE_ROWS) ? row * 16 : null};
      }
