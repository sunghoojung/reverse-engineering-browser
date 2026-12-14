// Token kinds, the shared lexer patterns, a source's language, the lexer
// state, and the JavaScript and JSON line lexer. Part of the source display;
// loads after source_syntax_pretty.js. No DOM, network, or application state.

      const SOURCE_HIGHLIGHT_TOKEN_LIMIT = 50000;
      // Token kinds are VS Code TextMate scopes, as the Rosé Pine theme colors them (sources_view.css).
      const SOURCE_KEYWORDS = new Set([
        'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue', 'debugger',
        'default', 'delete', 'do', 'else', 'enum', 'export', 'extends', 'finally', 'for',
        'function', 'if', 'implements', 'import', 'in', 'instanceof', 'interface', 'let', 'new',
        'of', 'package', 'private', 'protected', 'public', 'return', 'static', 'switch', 'this',
        'throw', 'try', 'typeof', 'var', 'void', 'while', 'with', 'yield'
      ]);
      const SOURCE_REGEX_KEYWORDS = new Set([
        'await', 'case', 'delete', 'do', 'else', 'in', 'instanceof', 'new', 'of', 'return',
        'throw', 'typeof', 'void', 'yield'
      ]);
      const SOURCE_LITERALS = new Set(['false', 'Infinity', 'NaN', 'null', 'true', 'undefined']);
      // The grammar scopes only these names; window, JSON, Math and the like render as ordinary variables.
      const SOURCE_SUPPORT_NAMES = new Set(['Promise', 'exports', 'module']);
      const SOURCE_BINDINGS = new Set(['const', 'let', 'var']);
      const SOURCE_BUILTIN_PROPERTIES = new Set(['__proto__', 'constructor', 'length', 'prototype']);
      const SOURCE_NUMBER_PATTERN = /(?:0[xX][\da-fA-F](?:_?[\da-fA-F])*n?|0[bB][01](?:_?[01])*n?|0[oO][0-7](?:_?[0-7])*n?|(?:\d(?:_?\d)*(?:\.(?:\d(?:_?\d)*)?)?|\.\d(?:_?\d)*)(?:[eE][+-]?\d(?:_?\d)*)?n?)/y;
      const SOURCE_IDENTIFIER_PATTERN = /[\p{ID_Start}$_][\p{ID_Continue}$‌‍]*/uy;
      const SOURCE_SPACE_PATTERN = /[\s﻿]+/y;
      const SOURCE_OPERATOR_PATTERN = /(?:>>>=|\.\.\.|===|!==|\*\*=|<<=|>>=|>>>|&&=|\|\|=|\?\?=|=>|==|!=|<=|>=|\+\+|--|&&|\|\||\?\?|\?\.(?!\d)|\*\*|\+=|-=|\*=|\/=|%=|&=|\|=|\^=|<<|>>|[=+\-*/%<>!~&|^?.])/y;
      const SOURCE_ESCAPE_PATTERN = /\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F]+\}|u[\da-fA-F]{4}|[0-7]{1,3}|[\s\S])/g;
      const SOURCE_FOLLOWED_CALL = /\s*(?:\?\.\s*)?[(`]/y;
      const SOURCE_FOLLOWED_ARROW = /\s*=>/y;
      const SOURCE_FOLLOWED_KEY = /\s*:(?!:)/y;
      const SOURCE_FUNCTION_VALUE = /\s*(?::|=(?![=>]))\s*(?:async\s*)?(?:function\b|\([^()]*\)\s*=>|[\p{ID_Start}$_][\p{ID_Continue}$]*\s*=>)/uy;
      const SOURCE_ACCESSOR_NAME = /\s+[#\p{ID_Start}$_][\p{ID_Continue}$]*\s*\(/uy;
      const SOURCE_FROM_STRING = /\s*['"]/y;
      const SOURCE_ASYNC_TARGET = /\s*(?:function\b|[(*#[]|[\p{ID_Start}$_])/uy;
      const SOURCE_AS_TARGET = /\s+[\p{ID_Start}$_]/uy;
      const SOURCE_FOLLOWED_PROTOTYPE = /\s*\.\s*prototype\b/y;
      const SOURCE_FOLLOWED_DOT = /\s*\??\./y;
      const SOURCE_DOTTED_CALL = /(?:\s*\.\s*[\p{ID_Start}$_][\p{ID_Continue}$]*)+\s*\(/uy;
      const SOURCE_REGEXP_ESCAPE = /\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F]+\}|u[\da-fA-F]{4}|c[A-Za-z]|[1-9]\d*|[\s\S])/y;
      const SOURCE_REGEXP_QUANTIFIER = /\{(?:\d+(?:,\d*)?|,\d+)\}/y;
      const SOURCE_REGEXP_GROUP = /\(\?(?:[:=!]|<[=!])/y;
      const SOURCE_REGEXP_NAME = /\(\?<([\p{ID_Start}$_][\p{ID_Continue}$]*)>/uy;
      const SOURCE_REGEXP_BACKREFERENCE = /\\k<([\p{ID_Start}$_][\p{ID_Continue}$]*)>/uy;
      // Bounded so a long run of colons in a selector cannot make the lexer quadratic.
      const SOURCE_CSS_NESTED = /[^;{}]{0,4096}\{/y;
      const SOURCE_CSS_KEYFRAME_OFFSET = /[^\s{},;/]+/y;
      const SOURCE_CSS_URL_ARGUMENT = /[^)"']+/y;
      const SOURCE_CSS_ATTRIBUTE_OPERATOR = /[~|^$*]?=/y;
      const SOURCE_CSS_NTH_ARGUMENT = /\s*[+-]?\d*n?(?:\s*[+-]\s*\d+)?\s*(?=\))/y;
      const SOURCE_CSS_COLOR_PATTERN = /#[\da-fA-F]{3,8}\b/y;
      const SOURCE_CSS_NUMBER_PATTERN = /[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?/y;
      const SOURCE_CSS_UNIT_PATTERN = /%|[a-zA-Z]+/y;
      const SOURCE_CSS_IDENTIFIER_PATTERN = /-{0,2}[A-Za-z_ -￿][\w -￿-]*/y;
      const SOURCE_MARKUP_IDENTIFIER_PATTERN = /[A-Za-z_:][\w:.-]*/y;
      const SOURCE_WASM_VALUE_PATTERN = /(?:[\da-fA-F]{8}|[\da-fA-F]{2})(?=\s|$)/y;
      const SOURCE_WASM_IDENTIFIER_PATTERN = /\$?[A-Za-z_][\w.$-]*/y;

      function sourceMatchAt(pattern, value, index) {
        pattern.lastIndex = index;
        return pattern.exec(value)?.[0] ?? null;
      }

      function sourceFollowedBy(pattern, value, index) {
        pattern.lastIndex = index;
        return pattern.test(value);
      }

      function sourceNextSignificant(value, index) {
        while (/\s/.test(value[index] ?? '')) index += 1;
        return value[index] ?? '';
      }

      function sourceSyntaxLanguage(source) {
        if (!source) return 'text';
        const mime = String(source.mime_type ?? '').toLowerCase().split(';', 1)[0];
        const name = sourceName(source).toLowerCase();
        if (source.kind === 'bytecode_buffer') return 'bytes';
        if (source.kind === 'wasm' || mime === 'application/wasm') return 'wasm';
        if (source.kind === 'javascript' || /(?:java|ecma)script/.test(mime) || /\.[cm]?jsx?$/.test(name)) return 'javascript';
        if (source.kind === 'source_map' || /json/.test(mime) || /\.(?:json|map)$/.test(name)) return 'json';
        if (/css/.test(mime) || /\.css$/.test(name)) return 'css';
        if (/(?:html|xml|svg)/.test(mime) || /\.(?:html?|xml|svg)$/.test(name)) return 'markup';
        return 'text';
      }

      function sourceSyntaxLabel(language) {
        return {javascript: 'JavaScript', json: 'JSON', css: 'CSS', markup: 'HTML', wasm: 'WebAssembly hex', bytes: 'Guest bytecode hex', text: 'Plain text'}[language];
      }

      function createSourceTokenizer(source) {
        return {
          language: sourceSyntaxLanguage(source),
          state: 'code',
          depth: 0,
          templates: [],
          ternaries: [],
          previous: '',
          previousKind: '',
          member: '',
          declaration: '',
          // The depth a `class` head started at and the depths of open class bodies.
          classHead: -1,
          classBodies: [],
          // The current const/let/var statement, its depth, and a destructuring pattern's depth.
          varKind: '',
          varDepth: 0,
          binding: 0,
          // An `instanceof` operand continues as a type across its dots.
          typeChain: false,
          pendingParams: false,
          params: null,
          cssValue: false,
          cssBlocks: [],
          cssAtRule: '',
          cssParens: 0,
          // 'name' or 'value' inside an [attribute] selector.
          cssAttribute: '',
          coloredTokens: 0,
          truncated: false,
          // Line position of the next token; only tokens inside the clip are emitted.
          cursor: 0,
          clipStart: 0,
          clipEnd: Infinity
        };
      }

      // Lexer stacks stay bounded so checkpoints copy a fixed amount of state.
      function pushSourceState(stack, value) {
        if (stack.length === 64) stack.shift();
        stack.push(value);
      }

      function sourceTokenizerSnapshot(tokenizer) {
        return {...tokenizer, templates: tokenizer.templates.slice(), ternaries: tokenizer.ternaries.slice(),
          classBodies: tokenizer.classBodies.slice(), cssBlocks: tokenizer.cssBlocks.slice(), params: tokenizer.params && {...tokenizer.params}};
      }

      function pushSourceToken(tokens, tokenizer, type, text) {
        if (!text) return;
        const start = tokenizer.cursor;
        tokenizer.cursor += text.length;
        if (!tokens) return;
        const from = Math.max(start, tokenizer.clipStart), to = Math.min(tokenizer.cursor, tokenizer.clipEnd);
        if (to <= from) return;
        if (from > start || to < tokenizer.cursor) text = text.slice(from - start, to - start);
        let boundedType = type;
        // Plain and text cost nothing to paint; text only makes visible characters clickable.
        if (type !== 'plain' && type !== 'text') {
          if (tokenizer.coloredTokens >= SOURCE_HIGHLIGHT_TOKEN_LIMIT) {
            boundedType = 'plain';
            tokenizer.truncated = true;
          } else {
            tokenizer.coloredTokens += 1;
          }
        }
        const previous = tokens.at(-1);
        if (previous?.type === boundedType) previous.text += text;
        else tokens.push({type: boundedType, text});
      }

      function quotedSourceEnd(line, start, quote) {
        let escaped = false;
        for (let index = start + 1; index < line.length; index += 1) {
          const character = line[index];
          if (escaped) escaped = false;
          else if (character === '\\') escaped = true;
          else if (character === quote) return index + 1;
        }
        return line.length;
      }

      function regexpSourceEnd(line, start) {
        let escaped = false;
        let characterClass = false;
        for (let index = start + 1; index < line.length; index += 1) {
          const character = line[index];
          if (escaped) { escaped = false; continue; }
          if (character === '\\') { escaped = true; continue; }
          if (character === '[') { characterClass = true; continue; }
          if (character === ']') { characterClass = false; continue; }
          if (character === '/' && !characterClass) {
            let end = index + 1;
            while (/[a-z]/i.test(line[end] ?? '')) end += 1;
            return end;
          }
        }
        return start + 1;
      }

      function pushSourceString(tokens, tokenizer, text, type = 'string') {
        if (!tokens) { tokenizer.cursor += text.length; return; }
        let last = 0;
        SOURCE_ESCAPE_PATTERN.lastIndex = 0;
        for (let match; (match = SOURCE_ESCAPE_PATTERN.exec(text));) {
          pushSourceToken(tokens, tokenizer, type, text.slice(last, match.index));
          pushSourceToken(tokens, tokenizer, 'escape', match[0]);
          last = match.index + match[0].length;
        }
        pushSourceToken(tokens, tokenizer, type, text.slice(last));
      }

      function pushSourceBracket(tokens, tokenizer, text, opening) {
        if (!opening) tokenizer.depth = Math.max(0, tokenizer.depth - 1);
        pushSourceToken(tokens, tokenizer, `bracket-${tokenizer.depth % 6}`, text);
        if (opening) tokenizer.depth += 1;
      }

      // The grammar's same-line lookahead: `(...) =>`, or a method's `(...) {`.
      function sourceParameterList(line, open, tokenizer) {
        const before = tokenizer.previous;
        if (tokenizer.pendingParams) return true;
        if (['if', 'for', 'while', 'switch', 'with', 'catch', 'extends'].includes(before)) return false;
        let depth = 0;
        const limit = Math.min(line.length, open + 512);
        for (let index = open; index < limit; index += 1) {
          const character = line[index];
          if (character === '"' || character === "'" || character === '`') { index = quotedSourceEnd(line, index, character) - 1; continue; }
          if (character === '(') depth += 1;
          else if (character === ')' && --depth === 0) {
            const rest = line.slice(index + 1, index + 8).trimStart();
            return rest.startsWith('=>') || (tokenizer.previousKind === 'word' && rest.startsWith('{'));
          }
        }
        return false;
      }

      // One regular expression, in the grammar's parts: bytes stay strings, syntax takes the keyword color.
      function pushSourceRegexp(tokens, tokenizer, text) {
        if (!tokens) { tokenizer.cursor += text.length; return; }
        const push = (type, value) => pushSourceToken(tokens, tokenizer, type, value);
        const close = text.lastIndexOf('/');
        let index = 1, plainFrom = 1;
        const flush = () => { push('regexp', text.slice(plainFrom, index)); };
        const take = (type, length) => { flush(); push(type, text.slice(index, index + length)); index += length; plainFrom = index; };
        push('regexp', '/');
        while (index < close) {
          const character = text[index];
          if (character === '\\') {
            const reference = sourceMatchAt(SOURCE_REGEXP_BACKREFERENCE, text, index);
            if (reference) {
              take('keyword', 3);
              take('variable-other', reference.length - 4);
              take('keyword', 1);
            } else {
              take('keyword', sourceMatchAt(SOURCE_REGEXP_ESCAPE, text, index)?.length ?? 2);
            }
          } else if ('|^$.'.includes(character)) {
            take('keyword', 1);
          } else if ('*+?'.includes(character)) {
            take('keyword', 1);
          } else if (character === '{') {
            const quantifier = sourceMatchAt(SOURCE_REGEXP_QUANTIFIER, text, index);
            if (quantifier) take('keyword', quantifier.length); else index += 1;
          } else if (character === '(') {
            const named = sourceMatchAt(SOURCE_REGEXP_NAME, text, index);
            if (named) {
              take('punctuation', 3);
              take('variable-other', named.length - 4);
              take('punctuation', 1);
            } else {
              take('punctuation', sourceMatchAt(SOURCE_REGEXP_GROUP, text, index)?.length ?? 1);
            }
          } else if (character === ')') {
            take('punctuation', 1);
          } else if (character === '[') {
            take('punctuation', 1);
            while (index < close && text[index] !== ']') {
              if (text[index] === '\\') take('keyword', sourceMatchAt(SOURCE_REGEXP_ESCAPE, text, index)?.length ?? 2);
              else {
                const start = index;
                while (index < close && text[index] !== ']' && text[index] !== '\\') index += 1;
                push('keyword', text.slice(start, index));
                plainFrom = index;
              }
            }
            if (index < close) take('punctuation', 1);
          } else {
            index += 1;
          }
        }
        flush();
        push('regexp', '/');
        push('keyword', text.slice(close + 1));
      }

      // A class member begins after these, or first on its own line when a field omits the semicolon.
      function sourceClassMemberStart(line, start, tokenizer) {
        if (['{', ';', '}', 'static', 'async', 'get', 'set', '*'].includes(tokenizer.previous)) return true;
        // Walks only the whitespace before this name, so a minified class body stays linear.
        let at = start - 1;
        while (at >= 0 && sourceFormatSpace(line.charCodeAt(at))) at -= 1;
        return at < 0;
      }

      // Kinds follow what the grammar and the theme render, not what a name means: `JSON` is a
      // variable and `JSON.stringify(` an ordinary function call, as in VS Code.
      function sourceIdentifierType(line, end, name, tokenizer, start) {
        const {previous} = tokenizer;
        const afterDot = previous === '.' || previous === '?.';
        const key = (previous === '{' || previous === ',') && sourceFollowedBy(SOURCE_FOLLOWED_KEY, line, end);
        const member = !afterDot && tokenizer.classBodies.at(-1) === tokenizer.depth && sourceClassMemberStart(line, start, tokenizer);
        const call = sourceFollowedBy(SOURCE_FOLLOWED_CALL, line, end);
        if (!afterDot && !key) {
          if (SOURCE_LITERALS.has(name)) return 'number';
          if (name === 'this') return 'this';
          if (name === 'super') return 'variable-other';
          if (name === 'constructor' && member && call) return 'keyword';
          if (name === 'async') return sourceFollowedBy(SOURCE_ASYNC_TARGET, line, end) ? 'keyword' : 'variable-other';
          if (name === 'static') return member ? 'keyword' : 'variable-other';
          if ((name === 'get' || name === 'set') && sourceFollowedBy(SOURCE_ACCESSOR_NAME, line, end)) return 'keyword';
          if (name === 'from' && sourceFollowedBy(SOURCE_FROM_STRING, line, end)) return 'keyword';
          if (name === 'as' && (tokenizer.previousKind === 'word' || previous === '*') && sourceFollowedBy(SOURCE_AS_TARGET, line, end)) return 'keyword';
          if (SOURCE_KEYWORDS.has(name)) return 'keyword';
        }
        if (tokenizer.declaration === 'class') return 'type';
        if (tokenizer.declaration === 'extends') {
          if (sourceFollowedBy(SOURCE_DOTTED_CALL, line, end)) { tokenizer.declaration = ''; return 'variable-other'; }
          return sourceFollowedBy(SOURCE_FOLLOWED_DOT, line, end) ? 'type' : 'inherited';
        }
        if (tokenizer.declaration === 'function') return 'function';
        if (tokenizer.params && !tokenizer.params.defaults) return key ? 'variable' : 'parameter';
        const functionValue = sourceFollowedBy(SOURCE_FUNCTION_VALUE, line, end);
        if (afterDot) {
          if (tokenizer.typeChain) return 'type';
          if (call) return 'function';
          if (SOURCE_BUILTIN_PROPERTIES.has(name)) return 'builtin';
          if ((tokenizer.member === 'module' && name === 'exports') || (tokenizer.member === 'import' && name === 'meta') || (tokenizer.member === 'new' && name === 'target')) return 'builtin';
          return functionValue ? 'function' : 'variable-other';
        }
        if (previous === 'instanceof') return 'type';
        // entity.name.label: `break x`, and a name opening its statement before a colon.
        if (previous === 'break' || previous === 'continue' || (['', ';', '}'].includes(previous) && !tokenizer.ternaries.length && sourceFollowedBy(SOURCE_FOLLOWED_KEY, line, end))) return 'function';
        if (sourceFollowedBy(SOURCE_FOLLOWED_ARROW, line, end)) return 'parameter';
        if (SOURCE_SUPPORT_NAMES.has(name) || sourceFollowedBy(SOURCE_FOLLOWED_PROTOTYPE, line, end)) return 'builtin';
        if (call) return 'function';
        if (key) return functionValue ? 'function' : tokenizer.binding ? 'variable' : 'property';
        if (member) return functionValue ? 'function' : 'variable';
        if (functionValue) return tokenizer.varKind === 'const' && tokenizer.varDepth === tokenizer.depth && (previous === 'const' || previous === ',') ? 'variable' : 'function';
        return 'variable-other';
      }

      function sourceRegexAllowed(tokenizer) {
        const {previous, previousKind} = tokenizer;
        if (!previousKind) return true;
        if (previousKind === 'word') return SOURCE_REGEX_KEYWORDS.has(previous);
        if (previousKind === 'close' || previousKind === 'value') return false;
        return !['++', '--'].includes(previous);
      }

      function tokenizeTemplateText(line, from, tokens, tokenizer, scan = from) {
        const index = from;
        let cursor = scan;
        while (cursor < line.length) {
          const character = line[cursor];
          if (character === '\\') { cursor += 2; continue; }
          if (character === '`') {
            pushSourceString(tokens, tokenizer, line.slice(index, cursor + 1));
            tokenizer.state = 'code';
            tokenizer.previous = '`';
            tokenizer.previousKind = 'value';
            return cursor + 1;
          }
          if (character === '$' && line[cursor + 1] === '{') {
            pushSourceString(tokens, tokenizer, line.slice(index, cursor));
            pushSourceBracket(tokens, tokenizer, '${', true);
            pushSourceState(tokenizer.templates, tokenizer.depth);
            tokenizer.state = 'code';
            tokenizer.previous = '${';
            tokenizer.previousKind = 'open';
            return cursor + 2;
          }
          cursor += 1;
        }
        pushSourceString(tokens, tokenizer, line.slice(index, Math.min(cursor, line.length)));
        return line.length;
      }

      // Tokenizes from `from` until a token ends at or after `stop`; tokenizer.cursor is where it stopped.
      function tokenizeCodeSourceLine(line, tokenizer, from = 0, stop = line.length, tokens = []) {
        const json = tokenizer.language === 'json';
        const push = (type, text) => pushSourceToken(tokens, tokenizer, type, text);
        const significant = (text, kind) => { tokenizer.previous = text; tokenizer.previousKind = kind; };
        let index = from;
        tokenizer.cursor = from;
        // Without a trailing comma, a new line ends a statement that omitted its semicolon.
        if (from === 0 && tokenizer.previous !== ',') tokenizer.varKind = '';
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
          if (tokenizer.state === 'template') { index = tokenizeTemplateText(line, index, tokens, tokenizer); continue; }
          const space = sourceMatchAt(SOURCE_SPACE_PATTERN, line, index);
          if (space) { push('plain', space); index += space.length; continue; }
          const character = line[index];
          const next = line[index + 1] ?? '';
          if (character === '/' && next === '/') {
            push('comment-mark', '//'); push('comment', line.slice(index + 2)); break;
          }
          if (character === '/' && next === '*') {
            push('comment-mark', '/*');
            const end = line.indexOf('*/', index + 2);
            if (end === -1) { push('comment', line.slice(index + 2)); tokenizer.state = 'block-comment'; break; }
            push('comment', line.slice(index + 2, end)); push('comment-mark', '*/');
            index = end + 2; continue;
          }
          if (character === '"' || character === "'") {
            const end = quotedSourceEnd(line, index, character);
            const text = line.slice(index, end);
            if (json && sourceNextSignificant(line, end) === ':') {
              const closed = text.length > 1 && text.endsWith(character);
              push('punctuation', character);
              pushSourceString(tokens, tokenizer, text.slice(1, closed ? -1 : undefined), 'key');
              if (closed) push('punctuation', character);
            } else {
              pushSourceString(tokens, tokenizer, text);
            }
            significant(text, 'value'); index = end; continue;
          }
          if (!json && character === '`') {
            tokenizer.state = 'template';
            index = tokenizeTemplateText(line, index, tokens, tokenizer, index + 1);
            continue;
          }
          const sign = json && character === '-' && /\d/.test(next) ? 1 : 0;
          const number = sourceMatchAt(SOURCE_NUMBER_PATTERN, line, index + sign);
          if (number && (sign || /\d/.test(character) || (character === '.' && /\d/.test(next)))) {
            const text = line.slice(index, index + sign + number.length);
            const bigint = !json && text.endsWith('n');
            push('number', bigint ? text.slice(0, -1) : text);
            if (bigint) push('keyword', 'n');
            significant(text, 'value'); index += text.length; continue;
          }
          if (!json && character === '#') {
            const name = sourceMatchAt(SOURCE_IDENTIFIER_PATTERN, line, index + 1);
            if (name) {
              const end = index + 1 + name.length, afterDot = tokenizer.previous === '.' || tokenizer.previous === '?.';
              const call = sourceFollowedBy(SOURCE_FOLLOWED_CALL, line, end);
              const member = !afterDot && tokenizer.classBodies.at(-1) === tokenizer.depth && sourceClassMemberStart(line, index, tokenizer);
              if (afterDot) push(call ? 'function' : 'variable-other', `#${name}`);
              else if (member && !call) push('variable', `#${name}`);
              else { push('text', '#'); push(call ? 'function' : 'variable-other', name); }
              significant(name, 'word'); index = end; continue;
            }
          }
          const identifier = sourceMatchAt(SOURCE_IDENTIFIER_PATTERN, line, index);
          if (identifier) {
            const end = index + identifier.length;
            const type = json ? (SOURCE_LITERALS.has(identifier) ? 'number' : 'text') : sourceIdentifierType(line, end, identifier, tokenizer, index);
            push(type, identifier);
            tokenizer.typeChain = type === 'type' && sourceFollowedBy(SOURCE_FOLLOWED_DOT, line, end);
            if (type === 'keyword') {
              if (identifier === 'function') { tokenizer.declaration = 'function'; tokenizer.pendingParams = true; }
              else if (identifier === 'class') { tokenizer.declaration = 'class'; tokenizer.classHead = tokenizer.depth; }
              else if (identifier === 'extends') tokenizer.declaration = 'extends';
              else if (SOURCE_BINDINGS.has(identifier)) { tokenizer.varKind = identifier; tokenizer.varDepth = tokenizer.depth; }
            } else if (tokenizer.declaration === 'function' || tokenizer.declaration === 'class') {
              tokenizer.declaration = '';
            }
            significant(identifier, type === 'number' || type === 'string' ? 'value' : 'word');
            index = end; continue;
          }
          if (!json && character === '/' && sourceRegexAllowed(tokenizer)) {
            const end = regexpSourceEnd(line, index);
            if (end > index + 1) {
              pushSourceRegexp(tokens, tokenizer, line.slice(index, end)); significant('/', 'value'); index = end; continue;
            }
          }
          if ('([{'.includes(character)) {
            const params = character === '(' && !json && sourceParameterList(line, index, tokenizer);
            if (tokenizer.declaration === 'extends' || (character === '{' && tokenizer.declaration === 'class')) tokenizer.declaration = '';
            const classBody = character === '{' && tokenizer.classHead === tokenizer.depth;
            const binding = character === '{' && SOURCE_BINDINGS.has(tokenizer.previous);
            pushSourceBracket(tokens, tokenizer, character, true);
            if (classBody) { pushSourceState(tokenizer.classBodies, tokenizer.depth); tokenizer.classHead = -1; }
            if (binding) tokenizer.binding = tokenizer.depth;
            if (params) tokenizer.params = {depth: tokenizer.depth, defaults: false};
            tokenizer.pendingParams = false;
            if (tokenizer.declaration === 'function') tokenizer.declaration = '';
            significant(character, 'open'); index += 1; continue;
          }
          if (')]}'.includes(character)) {
            if (character === '}' && tokenizer.templates.at(-1) === tokenizer.depth) {
              tokenizer.templates.pop();
              pushSourceBracket(tokens, tokenizer, '}', false);
              tokenizer.state = 'template';
              index += 1; continue;
            }
            if (tokenizer.params?.depth === tokenizer.depth && character === ')') tokenizer.params = null;
            if (character === '}' && tokenizer.classBodies.at(-1) === tokenizer.depth) tokenizer.classBodies.pop();
            pushSourceBracket(tokens, tokenizer, character, false);
            if (tokenizer.binding > tokenizer.depth) tokenizer.binding = 0;
            while (tokenizer.ternaries.length && tokenizer.ternaries.at(-1) > tokenizer.depth) tokenizer.ternaries.pop();
            significant(character, 'close'); index += 1; continue;
          }
          if (character === ',' || character === ';') {
            if (tokenizer.params?.depth === tokenizer.depth) tokenizer.params.defaults = false;
            if (tokenizer.declaration !== 'extends') tokenizer.declaration = '';
            tokenizer.pendingParams = false;
            if (character === ';') {
              tokenizer.classHead = -1;
              if (tokenizer.varDepth === tokenizer.depth) tokenizer.varKind = '';
            }
            push('punctuation', character); significant(character, 'punctuation'); index += 1; continue;
          }
          if (character === ':') {
            const ternary = !json && tokenizer.ternaries.at(-1) === tokenizer.depth;
            if (ternary) tokenizer.ternaries.pop();
            tokenizer.declaration = '';
            tokenizer.pendingParams = false;
            push(ternary ? 'operator' : 'punctuation', ':'); significant(':', 'punctuation'); index += 1; continue;
          }
          const operator = json ? null : sourceMatchAt(SOURCE_OPERATOR_PATTERN, line, index);
          if (operator) {
            if (operator === '?') pushSourceState(tokenizer.ternaries, tokenizer.depth);
            if (operator === '=' && tokenizer.params?.depth === tokenizer.depth) tokenizer.params.defaults = true;
            if (operator === '.' || operator === '?.') tokenizer.member = tokenizer.previousKind === 'word' ? tokenizer.previous : '';
            else if (operator !== '=>' && tokenizer.declaration === 'extends') tokenizer.declaration = '';
            // The namespace star of an import or export is the grammar's constant.language.
            push(operator === '*' && (tokenizer.previous === 'import' || tokenizer.previous === 'export') ? 'number' : 'operator', operator);
            significant(operator, 'operator'); index += operator.length; continue;
          }
          push('text', character); index += 1;
        }
        return tokens;
      }
