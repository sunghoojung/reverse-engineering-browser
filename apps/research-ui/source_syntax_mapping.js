// Offsets between an original text and the text shown for it: a window's
// rows mapped back to original lines, the whitespace-only mapping of a
// pretty-printed layout, and a derived view's segments in UTF-16 units. Part
// of the source display; loads after source_syntax.js. No DOM, network, or
// application state.

      // Map only mounted lines. Normalized segment arrays and sparse source
      // indices belong to the one editor owner, not every refresh or Find step.
      // A pretty-printed row maps through its first non-whitespace character.
      function sourceWindowMapping(original, active, derived, formatted) {
        if (!derived && !formatted) return null;
        const originalIndex = sourceDocumentIndex(original);
        const activeIndex = sourceDocumentIndex(active);
        const derivedSegments = derived ? sourceSegmentsUTF16(original, active, derived.segments ?? [], derived.offset_unit) : null;
        // A page of a layout maps against its slice of the original, from `base`.
        const walk = formatted?.map ? sourceWhitespaceWalker(formatted.map, formatted.sourceInput ?? active, formatted.text) : null;
        const layout = walk && (target => {const at = walk(target); return at === null ? null : at + (formatted.base ?? 0);});
        const firstMapped = (segments, start, end) => {
          let low = 0, high = segments.length;
          while (low < high) {const middle = (low + high) >> 1; if (segments[middle].derived_end <= start) low = middle + 1; else high = middle;}
          for (let at = low; at < segments.length && segments[at].derived_start <= end; at++) {
            const value = derivedOriginalOffset(segments, Math.max(start, segments[at].derived_start));
            if (value !== null) return value;
          }
          return null;
        };
        const position = offset => {
          if (offset !== null && layout && derivedSegments) offset = derivedOriginalOffset(derivedSegments, offset);
          return offset === null ? null : sourceDocumentPosition(derived ? originalIndex : activeIndex, offset);
        };
        const mapping = rows => rows.map(row => {
          const visible = layout ? sourceFirstNonSpace(formatted.text, row.offset, row.offset + row.fullLength) : null;
          const at = position(layout ? (visible === null ? null : layout(visible))
            : formatted ? null : firstMapped(derivedSegments, row.offset, row.offset + row.fullLength));
          return {originalLine: at?.line ?? null, originalColumn: at?.column ?? null};
        });
        // The original location of one displayed offset, or of the next visible character on its line.
        mapping.position = (offset, lineEnd = offset + 1) => {
          if (!layout) return derivedSegments && !formatted ? position(derivedOriginalOffset(derivedSegments, offset)) : null;
          const visible = sourceFirstNonSpace(formatted.text, offset, lineEnd);
          return visible === null ? null : position(layout(visible));
        };
        return mapping;
      }

      function sourceFirstNonSpace(text, start, end) {
        for (let at = start; at < end && at < text.length; at++) if (!sourceFormatSpace(text.charCodeAt(at))) return at;
        return null;
      }

      // ECMAScript WhiteSpace and LineTerminator, the separators a layout may change.
      function sourceFormatSpace(code) {
        return code === 32 || (code >= 9 && code <= 13) || code === 0xa0 || code === 0x1680 ||
          (code >= 0x2000 && code <= 0x200a) || code === 0x2028 || code === 0x2029 ||
          code === 0x202f || code === 0x205f || code === 0x3000 || code === 0xfeff;
      }

      // A layout that changes only whitespace maps by walking both texts in step.
      // Instead of a segment per change, it keeps one sync point per 4 Ki
      // formatted units; null means a non-whitespace character differs.
      const SOURCE_LAYOUT_ANCHOR_UNITS = 4096;
      function sourceWhitespaceMap(original, formatted) {
        const anchors = [0, 0];
        const originalLength = original.length, formattedLength = formatted.length;
        let from = 0, to = 0, next = SOURCE_LAYOUT_ANCHOR_UNITS;
        for (;;) {
          while (from < originalLength && to < formattedLength && original.charCodeAt(from) === formatted.charCodeAt(to)) {
            from++; to++;
            if (to === next) {anchors.push(to, from); next += SOURCE_LAYOUT_ANCHOR_UNITS;}
          }
          if (from === originalLength && to === formattedLength) break;
          const skippedFrom = from, skippedTo = to;
          while (from < originalLength && sourceFormatSpace(original.charCodeAt(from))) from++;
          while (to < formattedLength && sourceFormatSpace(formatted.charCodeAt(to))) to++;
          if (from === skippedFrom && to === skippedTo) return null;
          if (to >= next) {anchors.push(to, from); next = (Math.floor(to / SOURCE_LAYOUT_ANCHOR_UNITS) + 1) * SOURCE_LAYOUT_ANCHOR_UNITS;}
        }
        return {anchors: Uint32Array.from(anchors), originalLength, formattedLength};
      }

      // Original offset of a non-whitespace formatted offset. Ascending lookups continue the walk.
      function sourceWhitespaceWalker(map, original, formatted) {
        const anchors = map.anchors;
        let from = 0, to = 0;
        return target => {
          if (!Number.isSafeInteger(target) || target < 0 || target >= formatted.length || sourceFormatSpace(formatted.charCodeAt(target))) return null;
          let low = 0, high = anchors.length / 2 - 1;
          while (low < high) {const middle = (low + high + 1) >> 1; if (anchors[middle * 2] <= target) low = middle; else high = middle - 1;}
          if (target < to || anchors[low * 2] > to) {to = anchors[low * 2]; from = anchors[low * 2 + 1];}
          for (;;) {
            while (to < target && from < original.length && original.charCodeAt(from) === formatted.charCodeAt(to)) {from++; to++;}
            if (to === target) break;
            const skippedFrom = from, skippedTo = to;
            while (from < original.length && sourceFormatSpace(original.charCodeAt(from))) from++;
            while (to < target && sourceFormatSpace(formatted.charCodeAt(to))) to++;
            if (from === skippedFrom && to === skippedTo) {from = 0; to = 0; return null;}
          }
          while (from < original.length && original.charCodeAt(from) !== formatted.charCodeAt(to) && sourceFormatSpace(original.charCodeAt(from))) from++;
          if (original.charCodeAt(from) === formatted.charCodeAt(to)) return from;
          from = 0; to = 0;
          return null;
        };
      }

      // Formatted offset of an original offset, or of the next character past changed whitespace.
      function sourceWhitespaceInverse(original, formatted) {
        let from = 0, to = 0;
        return target => {
          if (!Number.isSafeInteger(target) || target < 0 || target > original.length) return null;
          if (target < from) {from = 0; to = 0;}
          while (from < target) {
            if (to < formatted.length && original.charCodeAt(from) === formatted.charCodeAt(to)) {from++; to++; continue;}
            const skippedFrom = from, skippedTo = to;
            while (from < original.length && sourceFormatSpace(original.charCodeAt(from))) from++;
            while (to < formatted.length && sourceFormatSpace(formatted.charCodeAt(to))) to++;
            if (from === skippedFrom && to === skippedTo) {from = 0; to = 0; return null;}
          }
          let at = to;
          while (at < formatted.length && sourceFormatSpace(formatted.charCodeAt(at)) && formatted.charCodeAt(at) !== original.charCodeAt(from)) at++;
          return at;
        };
      }

      // The page holding an original offset, from each page's first original offset.
      function sourceFormatBlock(anchors, offset) {
        let low = 0, high = anchors.length - 1;
        while (low < high) {const middle = (low + high + 1) >> 1; if (anchors[middle] <= offset) low = middle; else high = middle - 1;}
        return low;
      }

      // Original offsets of a formatted token. A token's edge whitespace (the space opening a comment
      // body) counts only where the evidence holds those same characters; a range of only whitespace has none.
      function sourceWhitespaceRange(map, original, formatted, start, end) {
        if (!(end > start)) return null;
        const firstVisible = sourceFirstNonSpace(formatted, start, end);
        if (firstVisible === null) return null;
        let lastVisible = end - 1;
        while (sourceFormatSpace(formatted.charCodeAt(lastVisible))) lastVisible -= 1;
        const walk = sourceWhitespaceWalker(map, original, formatted);
        const first = walk(firstVisible), last = walk(lastVisible);
        if (first === null || last === null) return null;
        const leading = firstVisible - start, trailing = end - 1 - lastVisible;
        return {
          start: original.slice(first - leading, first) === formatted.slice(start, firstVisible) ? first - leading : first,
          end: original.slice(last + 1, last + 1 + trailing) === formatted.slice(lastVisible + 1, end) ? last + 1 + trailing : last + 1
        };
      }

      function derivedSegmentAt(segments, derivedOffset) {
        let low = 0;
        let high = segments.length - 1;
        while (low <= high) {
          const middle = (low + high) >> 1;
          const segment = segments[middle];
          if (derivedOffset < segment.derived_start) high = middle - 1;
          else if (derivedOffset >= segment.derived_end) low = middle + 1;
          else return segment;
        }
        return null;
      }

      function derivedOriginalOffset(segments, derivedOffset) {
        const segment = derivedSegmentAt(segments, derivedOffset);
        if (!segment || segment.original_start === null || segment.original_start === undefined) return null;
        if (segment.kind === 'synthetic' || segment.kind === 'replacement') return segment.original_start;
        return segment.original_start + (derivedOffset - segment.derived_start);
      }

      // The derived offset that shows an original one, or that of the next
      // original character the derived text keeps. The segments follow the
      // derived text, so the original's order is not assumed.
      function originalDerivedOffset(segments, originalOffset) {
        let next = null, end = 0;
        for (const segment of segments) {
          end = Math.max(end, segment.derived_end);
          if (segment.original_start === null || segment.original_start === undefined) continue;
          if (segment.original_start <= originalOffset && originalOffset < segment.original_end) {
            return ['synthetic', 'replacement'].includes(segment.kind) ? segment.derived_start : segment.derived_start + (originalOffset - segment.original_start);
          }
          if (segment.original_start > originalOffset && (!next || segment.original_start < next.original_start)) next = segment;
        }
        return next ? next.derived_start : end;
      }

      // Wire offsets name their encoding. JavaScript and CDP use UTF-16 units.
      // Build maps only for segment boundaries, in one scan of each source.
      function sourceOffsetBoundaries(text, offsets, unit) {
        const wanted = new Set(offsets);
        const result = new Map();
        let wire = 0;
        let utf16 = 0;
        for (const character of text) {
          if (wanted.has(wire)) result.set(wire, utf16);
          const point = character.codePointAt(0);
          wire += unit === 'unicode-code-point' ? 1 : point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4;
          utf16 += character.length;
        }
        if (wanted.has(wire)) result.set(wire, utf16);
        return result;
      }

      function sourceSegmentsUTF16(original, derived, segments, unit) {
        if (unit === 'utf-16-code-unit') return segments;
        // Legacy Python documents used code-point offsets without a unit tag.
        unit = unit ?? 'unicode-code-point';
        if (!['unicode-code-point', 'utf-8-byte'].includes(unit)) return [];
        const originals = sourceOffsetBoundaries(original, segments.flatMap(s => [s.original_start, s.original_end]), unit);
        const deriveds = sourceOffsetBoundaries(derived, segments.flatMap(s => [s.derived_start, s.derived_end]), unit);
        return segments.map(segment => ({...segment,
          original_start: originals.get(segment.original_start), original_end: originals.get(segment.original_end),
          derived_start: deriveds.get(segment.derived_start), derived_end: deriveds.get(segment.derived_end)
        }));
      }
