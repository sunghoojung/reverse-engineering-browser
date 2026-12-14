// The CSS, markup and Wasm line lexers, the lexer for each language, and the
// highlighter that colors a window of a document of any size from saved lexer
// states. Part of the source display; loads after source_syntax_tokens.js.
// No DOM, network, or application state.

      // In a declaration block, a `{` before the next `;` or `}` makes this a nested selector, not `name: value`.
      function sourceCssNestedSelector(line, index) {
        SOURCE_CSS_NESTED.lastIndex = index;
        return SOURCE_CSS_NESTED.test(line);
      }

      function tokenizeCssSourceLine(line, tokenizer, from = 0, stop = line.length, tokens = []) {
        const push = (type, text) => pushSourceToken(tokens, tokenizer, type, text);
        let index = from;
        tokenizer.cursor = from;
        while (index < stop) {
          if (tokenizer.coloredTokens >= SOURCE_HIGHLIGHT_TOKEN_LIMIT) {
            tokenizer.truncated = true;
            push('plain', line.slice(index));
            break;
          }
          if (tokenizer.state === 'block-comment') {
            const end = line.indexOf('*/', index);
            if (end === -1) { push('comment', line.slice(index)); break; }
            push('comment', line.slice(index, end)); push('comment-mark', '*/');
            tokenizer.state = 'code'; index = end + 2; continue;
          }
          const space = sourceMatchAt(SOURCE_SPACE_PATTERN, line, index);
          if (space) { push('plain', space); index += space.length; continue; }
          if (line.startsWith('/*', index)) {
            push('comment-mark', '/*');
            const end = line.indexOf('*/', index + 2);
            if (end === -1) { push('comment', line.slice(index + 2)); tokenizer.state = 'block-comment'; break; }
            push('comment', line.slice(index + 2, end)); push('comment-mark', '*/');
            index = end + 2; continue;
          }
          const character = line[index];
          const value = tokenizer.cssValue;
          if (character === '"' || character === "'") {
            const end = quotedSourceEnd(line, index, character);
            pushSourceString(tokens, tokenizer, line.slice(index, end)); index = end; continue;
          }
          // @media-like blocks hold rules; style blocks and preludes hold declarations.
          const declarations = tokenizer.cssBlocks.at(-1) === 'declarations' || Boolean(tokenizer.cssAtRule);
          if ('{[('.includes(character)) {
            if (character === '{') {
              pushSourceState(tokenizer.cssBlocks, /^(?:-\w+-)?keyframes$/.test(tokenizer.cssAtRule) ? 'keyframes'
                : /^(?:media|supports|document|layer|container|scope|starting-style)$/.test(tokenizer.cssAtRule) ? 'rules' : 'declarations');
              tokenizer.cssAtRule = ''; tokenizer.cssValue = false; tokenizer.cssParens = 0;
            } else if (character === '(') {
              tokenizer.cssParens += 1;
            } else if (!value) {
              tokenizer.cssAttribute = 'name';
            }
            pushSourceBracket(tokens, tokenizer, character, true); index += 1; continue;
          }
          if ('}])'.includes(character)) {
            if (character === '}') { tokenizer.cssBlocks.pop(); tokenizer.cssValue = false; tokenizer.cssParens = 0; }
            if (character === ')') {
              tokenizer.cssParens = Math.max(0, tokenizer.cssParens - 1);
              if (tokenizer.cssAtRule) tokenizer.cssValue = false;
            }
            if (character === ']') tokenizer.cssAttribute = '';
            pushSourceBracket(tokens, tokenizer, character, false); index += 1; continue;
          }
          if (character === ';' || character === ',') {
            if (character === ';') { tokenizer.cssValue = false; tokenizer.cssAtRule = ''; tokenizer.cssParens = 0; }
            push('punctuation', character); index += 1; continue;
          }
          if (tokenizer.cssBlocks.at(-1) === 'keyframes') {
            const offset = sourceMatchAt(SOURCE_CSS_KEYFRAME_OFFSET, line, index);
            if (offset) { push('text', offset); index += offset.length; continue; }
          }
          if (tokenizer.cssAttribute) {
            const comparison = sourceMatchAt(SOURCE_CSS_ATTRIBUTE_OPERATOR, line, index);
            if (comparison) { tokenizer.cssAttribute = 'value'; push('keyword', comparison); index += comparison.length; continue; }
            const word = sourceMatchAt(SOURCE_CSS_IDENTIFIER_PATTERN, line, index);
            if (word) {
              push(tokenizer.cssAttribute === 'name' ? 'attribute' : /^[is]$/i.test(word) ? 'keyword' : 'string', word);
              index += word.length; continue;
            }
          }
          if (character === ':' && declarations && !value && (tokenizer.cssAtRule || !sourceCssNestedSelector(line, index))) {
            tokenizer.cssValue = true; push('punctuation', ':'); index += 1; continue;
          }
          if (value) {
            if (line.startsWith('--', index)) {
              const custom = sourceMatchAt(SOURCE_CSS_IDENTIFIER_PATTERN, line, index);
              if (custom) { push('variable-other', custom); index += custom.length; continue; }
            }
            const color = sourceMatchAt(SOURCE_CSS_COLOR_PATTERN, line, index);
            if (color) { push('punctuation', '#'); push('keyword', color.slice(1)); index += color.length; continue; }
            const number = /[\d.+-]/.test(character) ? sourceMatchAt(SOURCE_CSS_NUMBER_PATTERN, line, index) : null;
            if (number && /\d/.test(number)) {
              push('number', number); index += number.length;
              const unit = sourceMatchAt(SOURCE_CSS_UNIT_PATTERN, line, index);
              if (unit) { push('unit', unit); index += unit.length; }
              continue;
            }
            if (line.startsWith('!important', index)) { push('keyword', '!important'); index += 10; continue; }
            // A slash is arithmetic only inside a function; `font: 12px/1.5` keeps the value color.
            if ('+-*/'.includes(character)) { push(character === '/' && !tokenizer.cssParens ? 'constant' : 'operator', character); index += 1; continue; }
            if (character === '!') { push('constant', character); index += 1; continue; }
          }
          if (character === '@') {
            const name = sourceMatchAt(SOURCE_CSS_IDENTIFIER_PATTERN, line, index + 1) ?? '';
            tokenizer.cssAtRule = name.toLowerCase();
            push('punctuation', '@'); push('keyword', name); index += name.length + 1; continue;
          }
          const identifier = sourceMatchAt(SOURCE_CSS_IDENTIFIER_PATTERN, line, index);
          if (identifier) {
            const following = line[index + identifier.length] ?? '';
            const custom = identifier.startsWith('--');
            const atRule = !value && tokenizer.cssAtRule;
            const type = following === '(' ? 'builtin-function'
              : atRule && /keyframes$/.test(atRule) ? 'parameter'
                : atRule && /^(?:and|not|only|or)$/i.test(identifier) ? 'keyword'
                  : value ? 'constant'
                    : declarations && sourceNextSignificant(line, index + identifier.length) === ':' && (atRule || !sourceCssNestedSelector(line, index)) ? (custom ? 'variable' : 'key')
                      : atRule ? 'constant' : 'tag';
            push(type, identifier); index += identifier.length;
            if (following === '(' && /^url$/i.test(identifier)) {
              // An unquoted url is one token up to its closing parenthesis.
              pushSourceBracket(tokens, tokenizer, '(', true); tokenizer.cssParens += 1; index += 1;
              const argument = sourceMatchAt(SOURCE_CSS_URL_ARGUMENT, line, index);
              if (argument) { push('parameter', argument); index += argument.length; }
            }
            continue;
          }
          if ((character === '.' || character === '#' || character === ':') && !value) {
            const colons = line.startsWith('::', index) ? '::' : character;
            const name = sourceMatchAt(SOURCE_CSS_IDENTIFIER_PATTERN, line, index + colons.length);
            if (name) {
              push('attribute-mark', colons); push('attribute', name); index += colons.length + name.length;
              if (/^nth-/i.test(name) && line[index] === '(') {
                const argument = sourceMatchAt(SOURCE_CSS_NTH_ARGUMENT, line, index + 1);
                pushSourceBracket(tokens, tokenizer, '(', true); tokenizer.cssParens += 1; index += 1;
                if (argument) { push('number', argument); index += argument.length; }
              }
              continue;
            }
          }
          if (character === '&' && !value) { push('tag', '&'); index += 1; continue; }
          if (character === '*' && !value) { push('tag', '*'); index += 1; continue; }
          if ('>+~'.includes(character) && !value) { push('operator', character); index += 1; continue; }
          push('text', character); index += 1;
        }
        return tokens;
      }

      function tokenizeMarkupTag(text, tokenizer, tokens) {
        const push = (type, value) => pushSourceToken(tokens, tokenizer, type, value);
        const opener = text.match(/^<[/!?]?/)?.[0] ?? '';
        push('tag-mark', opener);
        let index = opener.length;
        let tagSeen = false;
        while (index < text.length) {
          if (tokenizer.coloredTokens >= SOURCE_HIGHLIGHT_TOKEN_LIMIT) {
            tokenizer.truncated = true;
            push('plain', text.slice(index));
            break;
          }
          const character = text[index];
          if (character === '"' || character === "'") {
            const end = quotedSourceEnd(text, index, character);
            tokenizeMarkupEntities(text.slice(index, end), tokens, tokenizer, 'string'); index = end; continue;
          }
          if (character === '>' || (character === '/' && text[index + 1] === '>')) {
            const mark = character === '>' ? '>' : '/>';
            push('tag-mark', mark); index += mark.length; continue;
          }
          if (character === '=') {
            push('punctuation', '=');
            const unquoted = text.slice(index + 1).match(/^[^\s"'=<>`/]+/)?.[0];
            if (unquoted) push('string', unquoted);
            index += 1 + (unquoted?.length ?? 0); continue;
          }
          const identifier = sourceMatchAt(SOURCE_MARKUP_IDENTIFIER_PATTERN, text, index);
          if (identifier) {
            push(tagSeen ? 'attribute' : 'tag', identifier);
            tagSeen = true; index += identifier.length; continue;
          }
          push(/\s/.test(character) ? 'plain' : 'text', character); index += 1;
        }
      }

      function tokenizeMarkupSourceLine(line, tokenizer, from = 0, stop = line.length, tokens = []) {
        const push = (type, text) => pushSourceToken(tokens, tokenizer, type, text);
        let index = from;
        tokenizer.cursor = from;
        while (index < stop) {
          if (tokenizer.coloredTokens >= SOURCE_HIGHLIGHT_TOKEN_LIMIT) {
            tokenizer.truncated = true;
            push('plain', line.slice(index));
            break;
          }
          if (tokenizer.state === 'markup-comment') {
            const end = line.indexOf('-->', index);
            if (end === -1) { push('comment', line.slice(index)); break; }
            push('comment', line.slice(index, end)); push('comment-mark', '-->');
            tokenizer.state = 'code'; index = end + 3; continue;
          }
          const tag = line.indexOf('<', index);
          if (tag === -1) {
            tokenizeMarkupText(line.slice(index), tokens, tokenizer); break;
          }
          tokenizeMarkupText(line.slice(index, tag), tokens, tokenizer);
          if (line.startsWith('<!--', tag)) {
            push('comment-mark', '<!--');
            const end = line.indexOf('-->', tag + 4);
            if (end === -1) { push('comment', line.slice(tag + 4)); tokenizer.state = 'markup-comment'; break; }
            push('comment', line.slice(tag + 4, end)); push('comment-mark', '-->');
            index = end + 3; continue;
          }
          const end = line.indexOf('>', tag + 1);
          if (end === -1) {
            tokenizeMarkupTag(line.slice(tag), tokenizer, tokens); break;
          }
          tokenizeMarkupTag(line.slice(tag, end + 1), tokenizer, tokens);
          index = end + 1;
        }
        return tokens;
      }

      function tokenizeMarkupText(text, tokens, tokenizer) {
        tokenizeMarkupEntities(text, tokens, tokenizer, 'text');
      }

      // `&` and the closing `;` of a named reference are punctuation; a numeric reference keeps its `#` and `;` in the keyword color.
      function tokenizeMarkupEntities(text, tokens, tokenizer, type) {
        const run = value => {
          if (type !== 'text') { pushSourceToken(tokens, tokenizer, type, value); return; }
          const lead = value.match(/^\s*/)[0].length, trail = value.slice(lead).match(/\s*$/)[0].length;
          pushSourceToken(tokens, tokenizer, 'plain', value.slice(0, lead));
          pushSourceToken(tokens, tokenizer, 'text', value.slice(lead, value.length - trail));
          pushSourceToken(tokens, tokenizer, 'plain', value.slice(value.length - trail));
        };
        let last = 0;
        for (const match of text.matchAll(/&(#\d+;|#x[\da-fA-F]+;|[A-Za-z][\w]*(;))/g)) {
          run(text.slice(last, match.index));
          pushSourceToken(tokens, tokenizer, 'punctuation', '&');
          if (match[2]) {
            pushSourceToken(tokens, tokenizer, 'escape', match[1].slice(0, -1));
            pushSourceToken(tokens, tokenizer, 'punctuation', ';');
          } else {
            pushSourceToken(tokens, tokenizer, 'escape', match[1]);
          }
          last = match.index + match[0].length;
        }
        run(text.slice(last));
      }

      function tokenizeWasmSourceLine(line, tokenizer, from = 0, stop = line.length, tokens = []) {
        let index = from;
        tokenizer.cursor = from;
        while (index < stop) {
          if (tokenizer.coloredTokens >= SOURCE_HIGHLIGHT_TOKEN_LIMIT) {
            tokenizer.truncated = true;
            pushSourceToken(tokens, tokenizer, 'plain', line.slice(index));
            break;
          }
          if (line.startsWith(';;', index)) {
            pushSourceToken(tokens, tokenizer, 'comment', line.slice(index)); break;
          }
          if (line[index] === '|') {
            pushSourceToken(tokens, tokenizer, 'string', line.slice(index)); break;
          }
          const value = sourceMatchAt(SOURCE_WASM_VALUE_PATTERN, line, index);
          const identifier = sourceMatchAt(SOURCE_WASM_IDENTIFIER_PATTERN, line, index);
          if (value) {
            pushSourceToken(tokens, tokenizer, 'number', value); index += value.length; continue;
          }
          if (identifier) {
            pushSourceToken(tokens, tokenizer, /^(?:i32|i64|f32|f64|v128|funcref|externref)$/.test(identifier) ? 'type' : 'keyword', identifier);
            index += identifier.length; continue;
          }
          pushSourceToken(tokens, tokenizer, 'plain', line[index]); index += 1;
        }
        return tokens;
      }

      function sourceSyntaxTokens(line, tokenizer) {
        if (!line) return [{type: 'plain', text: ' '}];
        if (tokenizer.truncated) return [{type: 'plain', text: line}];
        if (tokenizer.language === 'javascript' || tokenizer.language === 'json') return tokenizeCodeSourceLine(line, tokenizer);
        if (tokenizer.language === 'css') return tokenizeCssSourceLine(line, tokenizer);
        if (tokenizer.language === 'markup') return tokenizeMarkupSourceLine(line, tokenizer);
        if (tokenizer.language === 'wasm' || tokenizer.language === 'bytes') return tokenizeWasmSourceLine(line, tokenizer);
        return [{type: 'plain', text: line}];
      }

      function sourceLineTokenizer(language) {
        if (language === 'javascript' || language === 'json') return tokenizeCodeSourceLine;
        if (language === 'css') return tokenizeCssSourceLine;
        if (language === 'markup') return tokenizeMarkupSourceLine;
        if (language === 'wasm' || language === 'bytes') return tokenizeWasmSourceLine;
        return null;
      }

      // Lexer state saved every 4 Ki units of one document lets a window start
      // tokenizing near its first row, so later and column-clipped windows keep
      // their colors. advance() extends the checkpoints in bounded steps.
      const SOURCE_CHECKPOINT_UNITS = 4096;
      // About 10 ms of lexing per background step; a render lexes at most 256 Ki ahead.
      const SOURCE_COLOR_SLICE_UNITS = 64 * 1024;
      const SOURCE_COLOR_SYNC_UNITS = 256 * 1024;
      // `prefix` ({highlighter, offset}) seeds a layout page with the original's lexer state where it begins.
      function createSourceHighlighter(source, index, prefix = null) {
        const language = sourceSyntaxLanguage(source);
        const tokenize = sourceLineTokenizer(language);
        const {text, length} = index;
        const checkpoints = [{offset: 0, lineStart: 0, state: createSourceTokenizer(source)}];
        let builder = createSourceTokenizer(source), seeded = !tokenize || !prefix;
        let lineStart = 0, lineText = null, column = 0, frontier = 0, done = !tokenize || length === 0;
        const lineEnd = start => {const end = text.indexOf('\n', start); return end < 0 || end > length ? length : end;};
        const checkpointAt = offset => {
          let low = 0, high = checkpoints.length - 1;
          while (low < high) {const middle = (low + high + 1) >> 1; if (checkpoints[middle].offset <= offset) low = middle; else high = middle - 1;}
          return checkpoints[low];
        };
        const ready = rows => {
          const first = rows.find(row => row.fullLength);
          return seeded && (done || !first || first.offset + first.columnStart <= frontier);
        };
        return {
          language,
          done: () => seeded && done,
          ready,
          // null while the checkpoints are behind `offset`.
          stateAt(offset) {
            if (!tokenize) return createSourceTokenizer(source);
            if (!seeded || (!done && frontier < offset)) return null;
            const checkpoint = checkpointAt(offset);
            const current = sourceTokenizerSnapshot(checkpoint.state);
            let at = checkpoint.lineStart, position = checkpoint.offset;
            while (position < offset) {
              const end = lineEnd(at), stop = Math.min(end, offset);
              if (position < stop) tokenize(text.slice(at, end), current, position - at, stop - at, null);
              if (stop < end || end >= length) break;
              at = end + 1; position = at;
            }
            return Object.assign(current, {cursor: 0, clipStart: 0, clipEnd: Infinity, coloredTokens: 0});
          },
          // Tokenizes about `units` more of the document; true once it reached the end.
          advance(units) {
            if (!seeded) {
              const state = prefix.highlighter.stateAt(prefix.offset);
              if (!state) {prefix.highlighter.advance(units); return false;}
              checkpoints[0].state = state;
              builder = sourceTokenizerSnapshot(state);
              seeded = true;
            }
            let spent = 0;
            while (!done && spent < units) {
              lineText ??= text.slice(lineStart, lineEnd(lineStart));
              const boundary = (Math.floor(frontier / SOURCE_CHECKPOINT_UNITS) + 1) * SOURCE_CHECKPOINT_UNITS;
              if (column < lineText.length) {
                tokenize(lineText, builder, column, Math.min(lineText.length, boundary - lineStart), null);
                spent += builder.cursor - column;
                column = builder.cursor;
                frontier = lineStart + column;
              }
              if (column >= lineText.length) {
                if (lineStart + lineText.length >= length) {done = true; frontier = length; break;}
                lineStart += lineText.length + 1; lineText = null; column = 0; frontier = lineStart; spent += 1;
              }
              if (frontier >= boundary) checkpoints.push({offset: frontier, lineStart, state: sourceTokenizerSnapshot(builder)});
            }
            return done;
          },
          // Tokens for each mounted excerpt, or null while the checkpoints are behind the window.
          rows(windowRows) {
            if (!tokenize) return {rows: windowRows.map(row => row.text ? [{type: 'plain', text: row.text}] : []), truncated: false};
            if (!ready(windowRows)) return null;
            let current = null, position = 0, lineAt = 0, colored = 0, truncated = false;
            const rows = windowRows.map(row => {
              if (!row.text) return [];
              if (truncated) return [{type: 'plain', text: row.text}];
              const start = row.offset + row.columnStart;
              const checkpoint = checkpointAt(start);
              if (!current || position > start || checkpoint.offset > position) {
                current = sourceTokenizerSnapshot(checkpoint.state); position = checkpoint.offset; lineAt = checkpoint.lineStart;
              }
              while (lineAt < row.offset) {
                const end = lineEnd(lineAt);
                if (position < end) tokenize(text.slice(lineAt, end), current, position - lineAt, end - lineAt, null);
                lineAt = end + 1; position = lineAt;
              }
              Object.assign(current, {clipStart: row.columnStart, clipEnd: row.columnEnd, coloredTokens: colored});
              const tokens = tokenize(text.slice(row.offset, row.offset + row.fullLength), current, position - row.offset, row.columnEnd, []);
              colored = current.coloredTokens; truncated = current.truncated;
              position = row.offset + current.cursor;
              Object.assign(current, {clipStart: 0, clipEnd: Infinity});
              return tokens;
            });
            return {rows, truncated};
          }
        };
      }
