// The in-page pretty printer for JavaScript, JSON, CSS and markup, which
// changes only whitespace. Part of the source display; loads after
// source_syntax_mapping.js, whose whitespace map checks each layout. No DOM,
// network, or application state.

      // The in-page layout streams its tokens and keeps no per-token mapping,
      // so it lays out text of any length in memory proportional to it.
      const SOURCE_PRETTY_LANGUAGES = new Set(['javascript', 'json', 'css', 'markup']);
      const SOURCE_PRETTY_CONTROL_WORDS = new Set(['catch', 'for', 'if', 'switch', 'while', 'with']);
      const SOURCE_PRETTY_REGEX_PREFIXES = new Set([
        'await', 'case', 'delete', 'do', 'else', 'in', 'instanceof', 'new', 'of',
        'return', 'throw', 'typeof', 'void', 'yield'
      ]);
      const SOURCE_PRETTY_NUMBER_PATTERN = /(?:0[xX][\da-fA-F](?:_?[\da-fA-F])*n?|0[bB][01](?:_?[01])*n?|0[oO][0-7](?:_?[0-7])*n?|(?:\d(?:_?\d)*(?:\.(?:\d(?:_?\d)*)?)?|\.\d(?:_?\d)*)(?:[eE][+-]?\d(?:_?\d)*)?n?)/y;
      const SOURCE_PRETTY_OPERATORS = [
        '>>>=', '**=', '===', '!==', '>>>', '<<=', '>>=', '&&=', '||=', '??=',
        '...', '=>', '==', '!=', '<=', '>=', '++', '--', '&&', '||', '??', '?.', '**',
        '+=', '-=', '*=', '/=', '%=', '&=', '|=', '^=', '<<', '>>',
        '{', '}', '(', ')', '[', ']', ';', ',', ':', '.', '?', '+', '-', '*',
        '/', '%', '=', '<', '>', '!', '~', '&', '|', '^'
      ];
      const SOURCE_PRETTY_OPERATOR_PATTERN = new RegExp(SOURCE_PRETTY_OPERATORS.map(value => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|'), 'y');

      function sourcePrettySupported(source) {
        return SOURCE_PRETTY_LANGUAGES.has(sourceSyntaxLanguage(source));
      }

      // Minified JavaScript, CSS and JSON open pretty-printed (#433).
      const SOURCE_LONG_LINE_UNITS = 16 * 1024;
      function sourcePrettyByDefault(source) {
        return ['javascript', 'css', 'json'].includes(sourceSyntaxLanguage(source));
      }

      function sourceHasLongLine(text, limit = SOURCE_LONG_LINE_UNITS) {
        for (let start = 0; start < text.length;) {
          const end = text.indexOf('\n', start);
          if ((end < 0 ? text.length : end) - start > limit) return true;
          if (end < 0) break;
          start = end + 1;
        }
        return false;
      }

      function sourcePrettyQuotedEnd(value, start, quote) {
        let escaped = false;
        for (let index = start + 1; index < value.length; index += 1) {
          const character = value[index];
          if (escaped) escaped = false;
          else if (character === '\\') escaped = true;
          else if (character === quote) return index + 1;
        }
        return value.length;
      }

      function sourcePrettyRegexEnd(value, start) {
        let escaped = false;
        let characterClass = false;
        for (let index = start + 1; index < value.length; index += 1) {
          const character = value[index];
          if (escaped) { escaped = false; continue; }
          if (character === '\\') { escaped = true; continue; }
          if (character === '[') { characterClass = true; continue; }
          if (character === ']') { characterClass = false; continue; }
          if (character === '/' && !characterClass) {
            let end = index + 1;
            while (/[a-z]/i.test(value[end] ?? '')) end += 1;
            return end;
          }
          if (character === '\n' || character === '\r') return start + 1;
        }
        return start + 1;
      }

      function sourcePrettyMayStartRegex(previous) {
        if (!previous) return true;
        if (previous.kind === 'word') return SOURCE_PRETTY_REGEX_PREFIXES.has(previous.text);
        return previous.kind === 'operator' && ![')', ']', '}', '++', '--'].includes(previous.text);
      }

      // Returns the next token, whitespace included, or null; nothing is retained.
      // A lexer can resume at a token boundary of an earlier pass over the same
      // text, given the last token that pass returned other than whitespace or
      // a block comment: that is all the state it carries between tokens.
      function createSourcePrettyLexer(value, language, start = 0, last = null) {
        let index = start;
        let previous = last;
        const token = (kind, start, end) => {
          const result = {kind, start, end, text: value.slice(start, end)};
          if (kind !== 'whitespace' && kind !== 'comment') previous = result;
          return result;
        };
        return () => {
          if (index >= value.length) return null;
          const start = index;
          const character = value[index];
          const next = value[index + 1] ?? '';
          if (/\s/.test(character)) {
            while (index < value.length && /\s/.test(value[index])) index += 1;
            return token('whitespace', start, index);
          }
          if ((language === 'javascript' || language === 'css') && character === '/' && next === '*') {
            const close = value.indexOf('*/', index + 2);
            index = close === -1 ? value.length : close + 2;
            return token('comment', start, index);
          }
          if (language === 'javascript' && character === '/' && next === '/') {
            const close = value.indexOf('\n', index + 2);
            index = close === -1 ? value.length : close;
            return token('line-comment', start, index);
          }
          if (character === '"' || character === "'" || (language === 'javascript' && character === '`')) {
            index = sourcePrettyQuotedEnd(value, index, character);
            return token('literal', start, index);
          }
          if (language === 'javascript' && character === '/' && next !== '/' && next !== '*' && sourcePrettyMayStartRegex(previous)) {
            const end = sourcePrettyRegexEnd(value, index);
            if (end > index + 1) {
              index = end;
              return token('literal', start, index);
            }
          }
          if (/[A-Za-z_$]/.test(character)) {
            index += 1;
            while (/[\w$]/.test(value[index] ?? '')) index += 1;
            return token('word', start, index);
          }
          if (/\d/.test(character) || (character === '.' && /\d/.test(next))) {
            SOURCE_PRETTY_NUMBER_PATTERN.lastIndex = index;
            index = SOURCE_PRETTY_NUMBER_PATTERN.exec(value)?.index === start
              ? SOURCE_PRETTY_NUMBER_PATTERN.lastIndex
              : index + 1;
            return token('number', start, index);
          }
          SOURCE_PRETTY_OPERATOR_PATTERN.lastIndex = index;
          index += SOURCE_PRETTY_OPERATOR_PATTERN.exec(value)?.[0].length ?? 1;
          return token('operator', start, index);
        };
      }

      function sourcePrettyTokens(value, language) {
        const next = createSourcePrettyLexer(value, language);
        const tokens = [];
        for (let token = next(); token; token = next()) tokens.push(token);
        return tokens;
      }

      function sourcePrettySignificant(next) {
        return () => {
          for (let token = next(); token; token = next()) if (token.kind !== 'whitespace') return token;
          return null;
        };
      }

      // The output is the input's tokens in order with synthetic whitespace
      // between them, so sourceWhitespaceMap can map it back exactly.
      function createSourcePrettyWriter() {
        const blocks = [];
        let parts = [];
        let length = 0;
        let last = 0;
        let syntheticTail = 0;
        let indent = 0;
        let lineStart = true;
        const append = (chunk, synthetic) => {
          if (!chunk) return;
          parts.push(chunk);
          if (parts.length === 8192) { blocks.push(parts.join('')); parts = []; }
          length += chunk.length;
          last = chunk.charCodeAt(chunk.length - 1);
          syntheticTail = synthetic ? syntheticTail + chunk.length : 0;
          lineStart = last === 10;
        };
        return {
          original: token => {
            if (lineStart) append('  '.repeat(Math.min(indent, 32)), true);
            append(token.text, false);
          },
          space: () => { if (!lineStart && length && !sourceFormatSpace(last)) append(' ', true); },
          newline: () => { if (length && last !== 10) append('\n', true); },
          indent: () => { indent += 1; },
          outdent: () => { indent = Math.max(0, indent - 1); },
          isLineStart: () => lineStart,
          finish: () => {
            blocks.push(parts.join(''));
            const text = blocks.join('');
            return syntheticTail ? text.slice(0, text.length - syntheticTail) : text;
          }
        };
      }

      function prettyPrintStructuredSource(value, language) {
        const read = sourcePrettySignificant(createSourcePrettyLexer(value, language));
        const writer = createSourcePrettyWriter();
        let parens = 0;
        let brackets = 0;
        let braces = 0;
        const multilineBrackets = [];
        let forDepth = null;
        let previous = null;
        let pendingFor = false;
        for (let token = read(), next = token && read(); token; token = next, next = token && read()) {
          if (token.kind === 'line-comment') {
            writer.space(); writer.original(token); writer.newline(); previous = token; continue;
          }
          if (token.kind === 'comment') {
            writer.space(); writer.original(token);
            if (token.text.includes('\n') || next) writer.newline();
            previous = token; continue;
          }
          if (token.kind === 'word') {
            if (token.text === 'for') pendingFor = true;
            if (previous && ['word', 'number', 'literal'].includes(previous.kind)) writer.space();
            if (previous?.text === ')' || previous?.text === ']') writer.space();
            writer.original(token);
            previous = token;
            continue;
          }
          if (token.kind === 'number' || token.kind === 'literal') {
            if (previous && ['word', 'number', 'literal'].includes(previous.kind)) writer.space();
            writer.original(token);
            previous = token;
            continue;
          }
          const operator = token.text;
          if (operator === '{') {
            writer.space(); writer.original(token); braces += 1;
            if (next?.text !== '}') { writer.indent(); writer.newline(); }
          } else if (operator === '}') {
            if (previous?.text !== '{') writer.outdent();
            if (!writer.isLineStart() && previous?.text !== '{') writer.newline();
            writer.original(token); braces = Math.max(0, braces - 1);
            if (next && ![';', ',', ')', ']', '.', '?.'].includes(next.text) && !['else', 'catch', 'finally', 'while'].includes(next.text)) writer.newline();
            else if (next && ['else', 'catch', 'finally'].includes(next.text)) writer.space();
          } else if (operator === '(') {
            if (previous?.kind === 'word' && SOURCE_PRETTY_CONTROL_WORDS.has(previous.text)) writer.space();
            writer.original(token); parens += 1;
            if (pendingFor) { forDepth = parens; pendingFor = false; }
          } else if (operator === ')') {
            writer.original(token);
            if (forDepth === parens) forDepth = null;
            parens = Math.max(0, parens - 1);
          } else if (operator === '[') {
            writer.original(token); brackets += 1;
            const multiline = language === 'json' || !previous ||
              (previous.kind === 'operator' && ![')', ']'].includes(previous.text));
            multilineBrackets.push(multiline);
            if (multiline && next?.text !== ']') { writer.indent(); writer.newline(); }
          } else if (operator === ']') {
            const multiline = multilineBrackets.pop() ?? false;
            if (multiline && previous?.text !== '[') { writer.outdent(); writer.newline(); }
            writer.original(token); brackets = Math.max(0, brackets - 1);
          } else if (operator === ';') {
            writer.original(token);
            if (forDepth === null) writer.newline(); else writer.space();
          } else if (operator === ',') {
            writer.original(token);
            if (language === 'json' || (language === 'javascript' && parens === 0 && (braces > 0 || brackets > 0))) writer.newline();
            else writer.space();
          } else if (operator === ':') {
            writer.original(token); writer.space();
          } else if (operator === '.' || operator === '?.' || ['++', '--', '!', '~'].includes(operator)) {
            writer.original(token);
          } else if (operator === '?') {
            writer.space(); writer.original(token); writer.space();
          } else if ((operator === '-' || operator === '+') && (!previous || (previous.kind === 'operator' && ![')', ']', '}'].includes(previous.text)) ||
              (previous.kind === 'word' && SOURCE_PRETTY_REGEX_PREFIXES.has(previous.text)))) {
            // Unary sign: `-2.5`, `x = -y`, `return +n`.
            if (previous && previous.text !== '(' && previous.text !== '[') writer.space();
            writer.original(token);
          } else {
            writer.space(); writer.original(token); writer.space();
          }
          previous = token;
        }
        return writer.finish();
      }

      // One statement is laid out at a time. A statement past this many tokens is written as it came.
      const SOURCE_PRETTY_CSS_STATEMENT_TOKENS = 65536;
      // The layout only adds line breaks and the space after a declaration's colon or before `{`.
      // Between two other tokens it writes a space exactly where the input had whitespace, so
      // `600px`, `a:hover`, `#main::before`, `!important` and `100% - var(--gap)` keep their spacing.
      function prettyPrintCssSource(value) {
        const read = createSourcePrettyLexer(value, 'css');
        const writer = createSourcePrettyWriter();
        let statement = [], open = false, spaced = false, parens = 0;
        // A block's first line break waits so that `a {}` stays on one line.
        const enter = () => { if (open) { writer.indent(); writer.newline(); open = false; } };
        const write = entry => { if (entry.spaced) writer.space(); writer.original(entry.token); };
        // Declarations and preludes differ only in where they may break or gain a space.
        const flush = kind => {
          if (statement.length) enter();
          const atRule = statement[0]?.token.text === '@';
          const colon = kind === 'declaration' && !atRule ? statement.findIndex(entry => entry.colon) : -1;
          statement.forEach((entry, at) => {
            if (at === colon) { writer.original(entry.token); writer.space(); return; }
            if (at === colon + 1 && colon >= 0) { writer.original(entry.token); return; }
            write(entry);
            if (kind === 'prelude' && !atRule && entry.depth === 0 && entry.token.text === ',') writer.newline();
          });
          statement = [];
        };
        for (let token = read(); token; token = read()) {
          if (token.kind === 'whitespace') { spaced = true; continue; }
          if (token.kind === 'comment' && !statement.length) {
            enter(); writer.original(token); writer.newline(); spaced = false; continue;
          }
          if (token.text === '{' && parens === 0 && token.kind === 'operator') {
            flush('prelude');
            enter();
            writer.space(); writer.original(token); open = true;
          } else if (token.text === '}' && token.kind === 'operator') {
            flush('declaration');
            parens = 0;
            if (open) open = false;
            else { writer.newline(); writer.outdent(); }
            writer.original(token); writer.newline();
          } else if (token.text === ';' && parens === 0 && token.kind === 'operator') {
            flush('declaration');
            enter(); writer.original(token); writer.newline();
          } else {
            if (token.kind === 'operator' && '([{'.includes(token.text)) parens += 1;
            statement.push({token, spaced, colon: token.kind === 'operator' && token.text === ':' && parens === 0, depth: parens});
            if (token.kind === 'operator' && ')]}'.includes(token.text)) parens = Math.max(0, parens - 1);
            if (statement.length === SOURCE_PRETTY_CSS_STATEMENT_TOKENS) flush('');
          }
          spaced = false;
        }
        flush('declaration');
        return writer.finish();
      }

      function createSourcePrettyMarkupLexer(value) {
        let index = 0;
        const queue = [];
        const trimmed = (kind, start, end) => {
          while (start < end && /\s/.test(value[start])) start += 1;
          while (end > start && /\s/.test(value[end - 1])) end -= 1;
          if (start < end) queue.push({kind, start, end, text: value.slice(start, end)});
        };
        return () => {
          while (!queue.length && index < value.length) {
            if (value[index] !== '<') {
              const end = value.indexOf('<', index);
              const boundary = end === -1 ? value.length : end;
              trimmed('text', index, boundary);
              index = boundary;
              continue;
            }
            const start = index;
            if (value.startsWith('<!--', index)) {
              const close = value.indexOf('-->', index + 4);
              index = close === -1 ? value.length : close + 3;
            } else {
              let quote = '';
              index += 1;
              for (; index < value.length; index += 1) {
                const character = value[index];
                if (quote) {
                  if (character === '\\') index += 1;
                  else if (character === quote) quote = '';
                } else if (character === '"' || character === "'") quote = character;
                else if (character === '>') { index += 1; break; }
              }
            }
            const text = value.slice(start, index);
            queue.push({kind: 'tag', start, end: index, text});
            const rawTag = text.match(/^<\s*(script|style)\b/i)?.[1]?.toLowerCase();
            if (rawTag && !/\/\s*>$/.test(text)) {
              const closing = new RegExp(`</${rawTag}`, 'gi');
              closing.lastIndex = index;
              const close = closing.exec(value)?.index;
              if (close !== undefined) {
                trimmed('raw', index, close);
                index = close;
              }
            }
          }
          return queue.shift() ?? null;
        };
      }

      function prettyPrintMarkupSource(value) {
        const read = createSourcePrettyMarkupLexer(value);
        const writer = createSourcePrettyWriter();
        const voidTag = /^<\s*(?:area|base|br|col|embed|hr|img|input|link|meta|param|source|track|wbr)\b/i;
        for (let token = read(); token; token = read()) {
          if (token.kind !== 'tag') {
            writer.original(token); writer.newline(); continue;
          }
          const closing = /^<\s*\//.test(token.text);
          const declaration = /^<\s*[!?]/.test(token.text);
          const selfClosing = /\/\s*>$/.test(token.text) || voidTag.test(token.text) || declaration;
          if (closing) writer.outdent();
          writer.original(token);
          writer.newline();
          if (!closing && !selfClosing) writer.indent();
        }
        return writer.finish();
      }

      // {text, map} where map is the whitespace-only mapping back to `value`.
      function prettyPrintSource(source, value) {
        const language = sourceSyntaxLanguage(source);
        if (!SOURCE_PRETTY_LANGUAGES.has(language)) return {error: `Pretty print does not support ${sourceSyntaxLabel(language)}.`};
        try {
          const text = language === 'markup' ? prettyPrintMarkupSource(value)
            : language === 'css' ? prettyPrintCssSource(value)
              : prettyPrintStructuredSource(value, language);
          const map = sourceWhitespaceMap(value, text);
          if (!map) return {error: 'Pretty print changed more than whitespace.'};
          return {text, map, offset_unit: 'utf-16-code-unit', language, changed: text !== value, engine: 'in-page'};
        } catch (error) {
          return {error: error instanceof Error ? error.message : 'Pretty print failed.'};
        }
      }
