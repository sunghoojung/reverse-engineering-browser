// The Tools screen: the native Decoder's operations, encodings and chain, JWT
// inspection and creation, and keeping the Float32 tab current. Declarations
// only: loading it uses nothing that app.js or a later script defines.

      const decoderNativeOperations = new Set([
        'base64-encode', 'base64-decode', 'base64url-encode', 'base64url-decode',
        'hex-encode', 'hex-decode', 'url-encode', 'url-decode', 'base36-encode',
        'base36-decode', 'gzip-compress', 'gzip-decompress', 'zlib-compress',
        'zlib-decompress', 'deflate-compress', 'deflate-decompress', 'json-pretty',
        'json-minify', 'protobuf-inspect', 'grpc-web-inspect', 'grpc-web-text-inspect',
        'magic-inspect', 'sha256', 'sha384', 'sha512'
      ]);
      const decoderAlgorithms = new Set(['HS256', 'HS384', 'HS512', 'none']);

      function decoderHasExactKeys(value, keys) {
        return isPlainObject(value) && Object.keys(value).length === keys.length &&
          keys.every(key => Object.hasOwn(value, key));
      }

      // Version 2 has no limits: inputs, outputs, chains, tokens and secrets
      // have no fixed size.
      function isDecoderEngine(value) {
        if (!decoderHasExactKeys(value, ['protocol_version', 'available', 'busy', 'operations', 'jwt_algorithms']) ||
            value.protocol_version !== 2 || typeof value.available !== 'boolean' || typeof value.busy !== 'boolean') return false;
        return Array.isArray(value.operations) && value.operations.length === decoderNativeOperations.size &&
          value.operations.every(operation => decoderNativeOperations.has(operation)) &&
          new Set(value.operations).size === decoderNativeOperations.size &&
          Array.isArray(value.jwt_algorithms) && value.jwt_algorithms.length === decoderAlgorithms.size &&
          value.jwt_algorithms.every(algorithm => decoderAlgorithms.has(algorithm)) &&
          new Set(value.jwt_algorithms).size === decoderAlgorithms.size;
      }

      function isDecoderTransform(value, request) {
        if (!decoderHasExactKeys(value, ['protocol_version', 'ok', 'operation_id', 'operation', 'input_bytes',
          'output_bytes', 'output_base64', 'utf8_text', 'hex_preview', 'preview_truncated', 'duration_us'])) return false;
        if (value.protocol_version !== 1 || value.ok !== true || value.operation_id !== request.operation_id ||
            value.operation !== request.operation || !isSafeIntegerInRange(value.input_bytes, 0, Number.MAX_SAFE_INTEGER) ||
            !isSafeIntegerInRange(value.output_bytes, 0, Number.MAX_SAFE_INTEGER) ||
            !isSafeIntegerInRange(value.duration_us, 1, Number.MAX_SAFE_INTEGER) ||
            (value.utf8_text !== null && typeof value.utf8_text !== 'string') || typeof value.hex_preview !== 'string' ||
            !/^(?:[0-9a-f]{2})*$/u.test(value.hex_preview) || typeof value.preview_truncated !== 'boolean') return false;
        try {
          const output = decoderBase64ToBytes(value.output_base64);
          return output.byteLength === value.output_bytes && value.hex_preview === decoderBytesToHex(output.slice(0, 256)) &&
            value.preview_truncated === (output.byteLength > 256);
        } catch {
          return false;
        }
      }

      function isJwtInspection(value) {
        return resultHasOptionalReason(value, ['protocol_version', 'ok', 'algorithm', 'signature_status', 'header_json',
          'payload_json', 'token_bytes', 'signature_bytes', 'error', 'duration_us'], 'application_failed') && value.protocol_version === 1 &&
          typeof value.ok === 'boolean' && typeof value.algorithm === 'string' &&
          ['not_checked', 'verified', 'invalid', 'unsigned', 'unsupported'].includes(value.signature_status) &&
          typeof value.header_json === 'string' && typeof value.payload_json === 'string' &&
          isSafeIntegerInRange(value.token_bytes, 0, Number.MAX_SAFE_INTEGER) &&
          isSafeIntegerInRange(value.signature_bytes, 0, Number.MAX_SAFE_INTEGER) &&
          (value.error === null || (typeof value.error === 'string' && utf8ByteLength(value.error) <= 4096)) &&
          isSafeIntegerInRange(value.duration_us, 1, Number.MAX_SAFE_INTEGER);
      }

      function isJwtCreation(value) {
        return resultHasOptionalReason(value, ['protocol_version', 'ok', 'token', 'error', 'duration_us'], 'application_failed') &&
          value.protocol_version === 1 && typeof value.ok === 'boolean' && typeof value.token === 'string' &&
          (value.error === null || (typeof value.error === 'string' && utf8ByteLength(value.error) <= 4096)) &&
          isSafeIntegerInRange(value.duration_us, 1, Number.MAX_SAFE_INTEGER);
      }

      function decoderBytesToBase64(bytes) {
        let binary = '';
        for (let offset = 0; offset < bytes.byteLength; offset += 32768) {
          binary += String.fromCharCode(...bytes.subarray(offset, Math.min(bytes.byteLength, offset + 32768)));
        }
        return btoa(binary);
      }

      // JavaScriptCore stops matching a repeated group past a few million
      // characters, which refused any step with more than about 4 MiB of
      // output, so the shape is one character class and the round trip below
      // proves the padding canonical.
      function decoderBase64ToBytes(value) {
        if (typeof value !== 'string' || value.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/u.test(value)) {
          throw new TypeError('Base64 input must be canonical and contain no whitespace.');
        }
        let binary;
        try { binary = atob(value); } catch { throw new TypeError('Base64 input is malformed.'); }
        const bytes = Uint8Array.from(binary, character => character.charCodeAt(0));
        if (decoderBytesToBase64(bytes) !== value) throw new TypeError('Base64 input must use canonical padding.');
        return bytes;
      }

      function decoderBytesToHex(bytes) {
        return [...bytes].map(byte => byte.toString(16).padStart(2, '0')).join('');
      }

      function decoderHexToBytes(value) {
        let normalized = value.trim().replaceAll(/(?:\s|:|-)+/gu, '');
        if (normalized.startsWith('0x') || normalized.startsWith('0X')) normalized = normalized.slice(2);
        if (normalized.length % 2 !== 0 || !/^[0-9a-f]*$/iu.test(normalized)) {
          throw new TypeError('Hex input must contain complete byte pairs.');
        }
        return Uint8Array.from(normalized.match(/.{2}/gu) ?? [], pair => Number.parseInt(pair, 16));
      }

      function decoderParseInput() {
        let bytes;
        if (toolsElements.inputEncoding.value === 'text') bytes = new TextEncoder().encode(toolsElements.input.value);
        else if (toolsElements.inputEncoding.value === 'base64') bytes = decoderBase64ToBytes(toolsElements.input.value.trim());
        else bytes = decoderHexToBytes(toolsElements.input.value);
        return bytes;
      }

      function decoderCurrentInputKey() {
        return `${toolsElements.inputEncoding.value}\u0000${toolsElements.input.value}`;
      }

      // A chain stays rooted in the bytes it ran on. Once the form holds other
      // input, the next run starts a new chain from it.
      function decoderInputChanged() {
        return state.decoderInputSnapshot !== null && state.decoderInputSnapshot.key !== decoderCurrentInputKey();
      }

      // The step whose output the next run reads, or -1 for the input. A run
      // leaves this choice alone, so running again reads the same bytes and
      // gives the same answer; only the Apply to choice makes a run go on from
      // an earlier result. Steps of an earlier input cannot be gone on from.
      function decoderSourceIndex() {
        return decoderInputChanged() ? -1 : state.decoderSteps.findIndex(step => step.id === state.decoderSourceStepId);
      }

      function decoderSelectedBytes() {
        if (state.decoderSelectedStepId !== null) {
          const step = state.decoderSteps.find(candidate => candidate.id === state.decoderSelectedStepId);
          if (step) return decoderBase64ToBytes(step.output_base64);
        }
        if (state.decoderInputSnapshot) return decoderBase64ToBytes(state.decoderInputSnapshot.base64);
        return decoderParseInput();
      }

      function decoderRetainedBytes() {
        return (state.decoderInputSnapshot?.bytes ?? 0) + state.decoderSteps.reduce((sum, step) => sum + step.output_bytes, 0);
      }

      // The notice reports the last operation or probe. Engine availability
      // is decoderEngineStatus ('unknown', 'ready' or 'unavailable').
      function setToolsNotice(kind, message) {
        state.decoderStatus = kind;
        state.decoderMessage = message;
        state.decoderNoticeRevision += 1;
      }

      function toolsIdleNotice() {
        if (!state.decoderEngine.available) return state.decoderEngineNotice;
        return ['ready', state.toolsTab === 'jwt'
          ? 'Paste a JWT to inspect its claims. Verify its signature separately before trusting them.'
          : 'Enter a value, choose a transformation, then inspect the result.'];
      }

      // An edit makes the last operation's notice old: it described other input.
      function renewToolsNotice() {
        if (state.decoderPending || state.jwtPending) return;
        if (state.toolsTab === 'decoder' && decoderInputChanged()) {
          setToolsNotice('ready', 'Input changed. The next run starts a new chain; until then the result is from the earlier input.');
        } else setToolsNotice(...toolsIdleNotice());
      }

      // Probes only an engine not yet known to work. A probe's result never
      // replaces a newer operation notice or claims ready while one runs, and
      // a failed re-check keeps an engine that already worked.
      async function refreshDecoderEngine(force = false) {
        if (state.decoderRefreshing || location.protocol === 'file:' || (!force && state.decoderEngineStatus === 'ready')) return;
        state.decoderRefreshing = true;
        if (state.decoderEngineStatus === 'unknown' && !state.decoderPending && !state.jwtPending) {
          setToolsNotice('loading', 'Checking the native decoder engine…');
        }
        const noticeRevision = state.decoderNoticeRevision;
        let notice = null;
        renderTools();
        try {
          const response = await fetch('/api/decoder', {cache: 'no-store'});
          if (!response.ok) throw new Error(`Decoder service returned ${response.status}`);
          const body = await response.json();
          if (!isDecoderEngine(body)) throw new TypeError('Decoder service returned a malformed capability contract.');
          state.decoderEngine = body;
          state.decoderEngineStatus = body.available ? 'ready' : 'unavailable';
          notice = body.available
            ? ['ready', 'Native C++ decoder ready. Every transform runs only when requested.']
            : ['error', 'The decoder helper is missing from this copy of Origin Trace. Install Origin Trace again to use these tools. Captured evidence can be read without it.'];
        } catch (error) {
          if (state.decoderEngineStatus !== 'ready') {
            state.decoderEngine = emptyDecoderEngine();
            state.decoderEngineStatus = 'unavailable';
            notice = ['error', `Decoder service unavailable: ${error.message}`];
          }
        } finally {
          state.decoderRefreshing = false;
          if (notice) state.decoderEngineNotice = notice;
          if (notice && noticeRevision === state.decoderNoticeRevision && !state.decoderPending && !state.jwtPending) {
            setToolsNotice(...notice);
          }
          renderTools();
        }
      }

      function decoderHtmlTransform(operation, input) {
        const started = performance.now();
        const text = new TextDecoder('utf-8', {fatal: true}).decode(input);
        const transformed = operation === 'html-encode'
          ? text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
            .replaceAll('"', '&quot;').replaceAll("'", '&#39;')
          : new DOMParser().parseFromString(
            `<textarea>${text.replaceAll('<', '&#60;').replaceAll('>', '&#62;')}</textarea>`, 'text/html'
          ).body.firstElementChild.textContent;
        const output = new TextEncoder().encode(transformed);
        return {
          protocol_version: 1, ok: true, operation_id: state.decoderNextOperationId,
          operation, input_bytes: input.byteLength, output_bytes: output.byteLength,
          output_base64: decoderBytesToBase64(output), utf8_text: new TextDecoder().decode(output),
          hex_preview: decoderBytesToHex(output.slice(0, 256)), preview_truncated: output.byteLength > 256,
          duration_us: Math.max(1, Math.round((performance.now() - started) * 1000))
        };
      }

      // A decoder or JWT request runs until it finishes or Cancel aborts it,
      // which stops the native decoder. Only the notice changes each second,
      // so focus stays on Cancel.
      function startToolsOperation(label) {
        const controller = new AbortController();
        const started = Date.now();
        const show = () => {
          setToolsNotice('running', `${label}… ${Math.floor((Date.now() - started) / 1000)} s. Cancel stops the native decoder.`);
          toolsElements.notice.dataset.kind = state.decoderStatus;
          toolsElements.notice.textContent = state.decoderMessage;
        };
        show();
        const ticker = setInterval(show, 1000);
        return {controller, finish: () => clearInterval(ticker)};
      }

      async function appendDecoderTransform() {
        if (state.decoderPending) return;
        const operation = toolsElements.operation.value;
        // Run is off while it runs, which drops the focus it holds.
        const focused = document.activeElement === toolsElements.append;
        let run = null;
        try {
          let root = state.decoderInputSnapshot;
          let input;
          let branchIndex = -1;
          if (!root || decoderInputChanged()) {
            input = decoderParseInput();
            root = {key: decoderCurrentInputKey(), base64: decoderBytesToBase64(input), bytes: input.byteLength};
          } else {
            branchIndex = decoderSourceIndex();
            input = decoderBase64ToBytes(branchIndex >= 0 ? state.decoderSteps[branchIndex].output_base64 : root.base64);
          }
          const operationId = state.decoderNextOperationId;
          state.decoderPending = true;
          run = startToolsOperation(`${operation.replaceAll('-', ' ')} is running locally`);
          state.decoderController = run.controller;
          renderTools();
          const request = {protocol_version: 1, action: 'transform', operation_id: operationId,
            operation, input_base64: decoderBytesToBase64(input)};
          let result;
          if (operation === 'html-encode' || operation === 'html-decode') result = decoderHtmlTransform(operation, input);
          else {
            if (!state.decoderEngine.available) throw new TypeError('The native decoder engine is unavailable.');
            const response = await fetch('/api/decoder/actions', {method: 'POST', cache: 'no-store',
              headers: {'Content-Type': 'application/json'}, body: JSON.stringify(request), signal: run.controller.signal});
            const body = await response.json();
            if (!response.ok) throw new Error(body.error || `Decoder service returned ${response.status}`);
            if (!isDecoderTransform(body, request)) throw new TypeError('Decoder service returned a malformed or mismatched result.');
            result = body;
          }
          const prefix = state.decoderSteps.slice(0, branchIndex + 1);
          const step = {...result, id: operationId};
          // Only a finished step replaces the chain, so a first step that
          // fails or is cancelled leaves the earlier chain and its result.
          state.decoderInputSnapshot = root;
          state.decoderSteps = [...prefix, step];
          state.decoderNextOperationId += 1;
          state.decoderSelectedStepId = step.id;
          setToolsNotice('ready', `${operation.replaceAll('-', ' ')} completed: ${formatByteSize(result.input_bytes)} to ${formatByteSize(result.output_bytes)}.`);
        } catch (error) {
          if (error?.name === 'AbortError') setToolsNotice('ready', `${operation.replaceAll('-', ' ')} was cancelled. The chain is unchanged.`);
          else setToolsNotice('error', error.message);
        } finally {
          run?.finish();
          state.decoderController = null;
          state.decoderPending = false;
          renderTools();
          if (focused && document.activeElement === document.body) toolsElements.append.focus({preventScroll: true});
        }
      }

      function decoderHexDump(bytes, maximum = 4096) {
        const rows = [];
        const visible = bytes.slice(0, maximum);
        for (let offset = 0; offset < visible.length; offset += 16) {
          const chunk = visible.slice(offset, offset + 16);
          const hex = [...chunk].map(byte => byte.toString(16).padStart(2, '0')).join(' ').padEnd(47, ' ');
          const ascii = [...chunk].map(byte => byte >= 32 && byte < 127 ? String.fromCharCode(byte) : '.').join('');
          rows.push(`${offset.toString(16).padStart(8, '0')}  ${hex}  |${ascii}|`);
        }
        if (bytes.byteLength > maximum) rows.push(`\n… ${formatByteSize(bytes.byteLength - maximum)} omitted from this preview`);
        return rows.join('\n');
      }

      function decoderVisibleOutput(bytes) {
        if (state.decoderView === 'hex') return decoderHexDump(bytes);
        if (state.decoderView === 'base64') {
          const visible = bytes.slice(0, 262144);
          const encoded = decoderBytesToBase64(visible);
          return bytes.byteLength > visible.byteLength ? `${encoded}\n\n… ${formatByteSize(bytes.byteLength - visible.byteLength)} omitted from this preview` : encoded;
        }
        try {
          const text = new TextDecoder('utf-8', {fatal: true}).decode(bytes.slice(0, 262144));
          return bytes.byteLength > 262144 ? `${text}\n\n… ${formatByteSize(bytes.byteLength - 262144)} omitted from this preview` : text;
        } catch {
          return 'These bytes are not valid UTF-8. Select Hex dump or Base64 to inspect them safely.';
        }
      }

      // What the next run reads, and what it does to the steps that are there.
      function renderDecoderSource() {
        const steps = decoderInputChanged() ? [] : state.decoderSteps, source = decoderSourceIndex();
        const choices = [['', 'The input'], ...steps.map((step, index) =>
          [String(step.id), `Step ${index + 1}: ${step.operation.replaceAll('-', ' ')}`])];
        toolsElements.sourceRow.hidden = toolsElements.sourceEffect.hidden = steps.length === 0;
        // An open menu keeps its options until the steps themselves change.
        const key = choices.map(choice => choice.join(' ')).join('|');
        if (toolsElements.source.dataset.key !== key) {
          toolsElements.source.dataset.key = key;
          toolsElements.source.replaceChildren(...choices.map(([value, text]) => {
            const option = textElement('option', '', text); option.value = value;
            return option;
          }));
        }
        toolsElements.source.value = source < 0 ? '' : String(steps[source].id);
        toolsElements.source.disabled = state.decoderPending;
        const next = source + 2, last = steps.length;
        toolsElements.sourceEffect.textContent = next > last ? `Adds step ${next}.`
          : next === last ? `Replaces step ${next}.` : `Replaces steps ${next} to ${last}.`;
      }

      function renderDecoder() {
        // The probe's busy flag is as old as the probe; this page's own
        // running request keeps the engine busy until it ends.
        const engineBusy = state.decoderEngine.busy || state.decoderPending || state.jwtPending;
        toolsElements.engineBadge.textContent = state.decoderEngine.available ? (engineBusy ? 'Engine busy' : 'Native engine ready') : 'Engine unavailable';
        toolsElements.engineBadge.dataset.kind = state.decoderEngine.available ? engineBusy ? 'busy' : '' : 'offline';
        const changed = decoderInputChanged();
        let parsedInput = null;
        let inputError = null;
        try { parsedInput = state.decoderInputSnapshot && !changed ? decoderBase64ToBytes(state.decoderInputSnapshot.base64) : decoderParseInput(); }
        catch (error) { inputError = error.message; }
        toolsElements.inputBadge.textContent = inputError ? 'Invalid input' : formatByteSize(parsedInput.byteLength);
        toolsElements.inputBadge.dataset.kind = inputError ? 'error' : '';
        toolsElements.pipelineBadge.textContent = `${state.decoderSteps.length.toLocaleString()} ${state.decoderSteps.length === 1 ? 'step' : 'steps'}`;
        toolsElements.append.disabled = state.decoderPending || Boolean(inputError) ||
          (!state.decoderEngine.available && !toolsElements.operation.value.startsWith('html-'));
        toolsElements.cancel.disabled = !state.decoderController;
        renderDecoderSource();
        toolsElements.useField.disabled = !state.selectedField || state.decoderPending;
        toolsElements.reset.disabled = state.decoderPending || (!state.decoderInputSnapshot && !state.decoderSteps.length);
        toolsElements.removeAfter.disabled = state.decoderPending || state.decoderSelectedStepId === null;
        const rows = [];
        const root = document.createElement('button'); root.type = 'button'; root.className = 'decoder-step'; root.setAttribute('role', 'option');
        root.setAttribute('aria-selected', String(state.decoderSelectedStepId === null)); root.tabIndex = state.decoderSelectedStepId === null ? 0 : -1;
        root.append(textElement('strong', '', 'Input bytes'), textElement('span', '', state.decoderInputSnapshot
          ? `${formatByteSize(state.decoderInputSnapshot.bytes)} · ${changed ? 'earlier input, chain root' : 'immutable chain root'}` : inputError ? inputError : `${formatByteSize(parsedInput.byteLength)} · current input`));
        root.addEventListener('click', () => { state.decoderSelectedStepId = null; renderDecoder(); });
        rows.push(root);
        state.decoderSteps.forEach((step, index) => {
          const row = document.createElement('button'); row.type = 'button'; row.className = 'decoder-step'; row.setAttribute('role', 'option');
          row.setAttribute('aria-selected', String(step.id === state.decoderSelectedStepId)); row.tabIndex = step.id === state.decoderSelectedStepId ? 0 : -1;
          row.append(textElement('strong', '', `${index + 1}. ${step.operation.replaceAll('-', ' ')}`),
            textElement('span', '', `${formatByteSize(step.input_bytes)} → ${formatByteSize(step.output_bytes)} · ${step.duration_us.toLocaleString()} µs`));
          row.addEventListener('click', () => { state.decoderSelectedStepId = step.id; renderDecoder(); });
          rows.push(row);
        });
        toolsElements.pipeline.replaceChildren(...rows);
        let selected = null;
        try { selected = decoderSelectedBytes(); } catch { selected = null; }
        const step = state.decoderSteps.find(candidate => candidate.id === state.decoderSelectedStepId);
        toolsElements.output.textContent = selected ? decoderVisibleOutput(selected) : 'Input could not be parsed.';
        const shown = selected ? (step
          ? `Step ${state.decoderSteps.indexOf(step) + 1}: ${step.operation.replaceAll('-', ' ')}` : 'Original input bytes') : null;
        toolsElements.outputMeta.textContent = changed
          ? `${shown}, from the earlier input.${inputError ? ` The new input cannot run: ${inputError}` : ''}`
          : shown ?? inputError ?? 'No bytes selected.';
        toolsElements.outputBadge.textContent = selected ? formatByteSize(selected.byteLength) : 'No output';
        toolsElements.outputBadge.dataset.kind = selected ? '' : 'offline';
        toolsElements.selectedBytes.textContent = selected ? formatByteSize(selected.byteLength) : '0 B';
        toolsElements.retainedBytes.textContent = formatByteSize(decoderRetainedBytes());
        toolsElements.duration.textContent = step ? `${step.duration_us.toLocaleString()} µs` : 'Not run';
        toolsElements.copyOutput.disabled = !selected;
        toolsElements.viewButtons.forEach(button => button.setAttribute('aria-pressed', String(button.dataset.decoderView === state.decoderView)));
      }

      /** An edit of any JWT field. A verdict belongs to the exact token, key,
       * claims and algorithm it was made for, so it goes at once. The decoded
       * header and payload go with an edit of the token; they are still those
       * of the token when only a key or a new token's fields changed. */
      function jwtInputChanged(tokenEdited) {
        state.jwtRevision += 1;
        const result = state.jwtResult, judged = ['verified', 'invalid'].includes(result?.signature_status);
        if (result && (tokenEdited || judged)) {
          state.jwtResult = !tokenEdited && result.header_json && result.payload_json ? {...result, signature_status: 'not_checked', error: null} : null;
          state.jwtDropped = true;
          if (!state.jwtPending) setToolsNotice('ready', 'The JWT input changed, so the token is not verified. Check it again.');
        } else if (state.decoderStatus === 'error') renewToolsNotice();
        renderTools();
      }

      function renderJwt() {
        const result = state.jwtResult;
        const statusLabels = {not_checked: 'Signature not checked', verified: 'Signature verified', invalid: 'Signature invalid',
          unsigned: 'Unsigned token', unsupported: 'Unsupported algorithm'};
        toolsElements.jwtInspect.disabled = state.jwtPending;
        toolsElements.jwtVerify.disabled = state.jwtPending;
        toolsElements.jwtCreate.disabled = state.jwtPending;
        toolsElements.jwtCancel.disabled = toolsElements.jwtCreateCancel.disabled = !state.jwtController;
        toolsElements.jwtUnsignedRow.hidden = toolsElements.jwtAlgorithm.value !== 'none';
        toolsElements.jwtCreateSecret.disabled = toolsElements.jwtAlgorithm.value === 'none';
        toolsElements.jwtExpiry.disabled = false;
        if (!result) {
          toolsElements.jwtResultBadge.textContent = state.jwtDropped ? 'Not verified' : 'Not inspected'; toolsElements.jwtResultBadge.dataset.kind = 'offline';
          toolsElements.jwtResultMessage.textContent = state.jwtDropped ? 'The input changed after the last check, so this token is not verified. Inspect or verify it again.' : 'Inspect a token to decode its header and claims.';
          toolsElements.jwtStatus.replaceChildren(textElement('span', '', 'Signature not checked'));
          toolsElements.jwtClaims.replaceChildren(textElement('div', 'analyst-empty', 'Decoded claims remain untrusted until a supported signature is explicitly verified.'));
          toolsElements.jwtHeader.textContent = 'No header decoded.'; toolsElements.jwtPayloadOutput.textContent = 'No payload decoded.';
          return;
        }
        const unverified = state.jwtDropped && result.signature_status === 'not_checked';
        const status = unverified ? 'Not verified' : statusLabels[result.signature_status] ?? 'Invalid result';
        toolsElements.jwtResultBadge.textContent = status;
        toolsElements.jwtResultBadge.dataset.kind = result.signature_status === 'verified' ? '' : result.signature_status === 'not_checked' ? 'offline' : 'error';
        toolsElements.jwtResultMessage.textContent = result.error || (result.signature_status === 'verified'
          ? 'The HMAC signature is valid. Claim times are evaluated separately below.'
          : unverified ? 'The key or claims changed after the last check, so this token is not verified. Treat all claims as untrusted.'
          : result.signature_status === 'not_checked' ? 'Header and payload decoded only. Treat all claims as untrusted.'
            : result.signature_status === 'unsigned' ? 'This token has no signature and provides no authenticity.'
              : result.signature_status === 'unsupported' ? 'The algorithm is not supported for local verification.'
                : 'The signature or compact token structure is invalid.');
        const algorithm = textElement('span', '', `Algorithm ${result.algorithm || 'unknown'}`);
        const signature = textElement('span', '', status); signature.dataset.kind = result.signature_status;
        toolsElements.jwtStatus.replaceChildren(algorithm, signature,
          textElement('span', '', `${formatByteSize(result.token_bytes)} · ${result.duration_us.toLocaleString()} µs`));
        toolsElements.jwtHeader.textContent = result.header_json || 'No header decoded.';
        toolsElements.jwtPayloadOutput.textContent = result.payload_json || 'No payload decoded.';
        const claims = [];
        try {
          const payload = JSON.parse(result.payload_json);
          if (isPlainObject(payload)) {
            ['iss', 'sub', 'aud', 'jti'].forEach(key => {
              if (Object.hasOwn(payload, key)) claims.push([key, typeof payload[key] === 'string' ? payload[key] : JSON.stringify(payload[key]), '']);
            });
            const now = Math.floor(Date.now() / 1000);
            [['exp', 'expires'], ['nbf', 'valid after'], ['iat', 'issued']].forEach(([key, label]) => {
              if (!Object.hasOwn(payload, key)) return;
              const value = payload[key];
              const valid = typeof value === 'number' && Number.isFinite(value);
              let note = 'not a numeric date';
              if (valid) {
                const date = new Date(value * 1000);
                note = Number.isNaN(date.valueOf()) ? 'date out of range' : date.toLocaleString();
                if (key === 'exp' && value <= now) note += ' · expired';
                if (key === 'nbf' && value > now) note += ' · not active yet';
                if (key === 'iat' && value > now + 60) note += ' · in the future';
              }
              claims.push([key, String(value), `${label}: ${note}`]);
            });
          }
        } catch { /* Native validation reports malformed payloads before this point. */ }
        if (!claims.length) toolsElements.jwtClaims.replaceChildren(textElement('div', 'analyst-empty', 'No standard identity or time claims were present.'));
        else toolsElements.jwtClaims.replaceChildren(...claims.map(([key, value, note]) => {
          const row = document.createElement('div'); row.className = 'jwt-claim';
          row.append(textElement('span', '', key), textElement('strong', '', value), textElement('small', '', note)); return row;
        }));
      }

      function syncFloat32Panel() {
        if (state.toolsTab === 'float32' && !document.querySelector('#screen-tools').hidden) float32Panel.refresh();
      }

      function renderTools() {
        if (!toolsElements.notice) return;
        toolsElements.notice.dataset.kind = state.decoderStatus;
        toolsElements.notice.textContent = state.decoderMessage;
        toolsElements.tabs.forEach(tab => {
          const selected = tab.dataset.toolsTab === state.toolsTab;
          tab.setAttribute('aria-selected', String(selected)); tab.tabIndex = selected ? 0 : -1;
        });
        toolsElements.decoderPanel.hidden = state.toolsTab !== 'decoder';
        toolsElements.jwtPanel.hidden = state.toolsTab !== 'jwt';
        document.querySelector('#tools-panel-float32').hidden = state.toolsTab !== 'float32';
        if (state.toolsTab === 'float32') { toolsElements.notice.dataset.kind = 'ready'; toolsElements.notice.textContent = 'Read-only float32 diagnostics. Explicit local input; no target capture or execution.'; }
        toolsElements.engineBadge.hidden = state.toolsTab === 'float32';
        syncFloat32Panel();
        renderDecoder();
        renderInvestigationDecoder();
        renderJwt();
      }

      function setToolsTab(tab) {
        const next = ['jwt', 'float32'].includes(tab) ? tab : 'decoder';
        if (next !== 'float32') float32Panel.cancel();
        const switched = next !== state.toolsTab;
        state.toolsTab = next;
        if (switched) renewToolsNotice();
        renderTools();
      }

      function resetDecoderChain(message = 'Decoder chain cleared. Input was preserved.') {
        investigationDecoderOrigin = null;
        state.decoderInputSnapshot = null;
        state.decoderSteps = [];
        state.decoderSelectedStepId = null;
        state.decoderSourceStepId = null;
        state.decoderNextOperationId = 1;
        if (message) setToolsNotice(state.decoderEngine.available ? 'ready' : 'error', message);
        renderTools();
      }

      function useSelectedFieldInDecoder() {
        const selected = state.selectedField;
        if (!selected) return;
        let value = String(selected.value ?? '').trim();
        if (selected.type === 'str') {
          try { const decoded = JSON.parse(value); if (typeof decoded === 'string') value = decoded; } catch { /* Keep captured display text. */ }
        }
        const identity = investigationRequestIdentity(state.requests.find(request => request.id === state.selectedRequestId));
        investigationDecode(value, {route: identity ? {kind: 'request', identity, inspectorTab: 'evidence'} : null,
          description: `Selected request field ${selected.path}. This is the displayed field value; raw HTTP byte offsets are unavailable.`});
      }

      async function runJwtAction(action) {
        if (state.jwtPending) return;
        let run = null, revision = 0;
        try {
          const token = toolsElements.jwtToken.value.trim();
          if (!token) throw new TypeError('Enter a compact JWT first.');
          state.jwtPending = true;
          if (action === 'jwt_verify' && toolsElements.jwtSecret.value.length === 0) {
            throw new TypeError(`HMAC verification needs a secret.${state.jwtResult ? ' The previous inspection is unchanged.' : ''}`);
          }
          revision = state.jwtRevision;
          run = startToolsOperation(action === 'jwt_verify' ? 'Verifying the HMAC signature locally' : 'Decoding the JWT locally');
          state.jwtController = run.controller;
          renderTools();
          const request = action === 'jwt_verify'
            ? {protocol_version: 1, action, token, secret: toolsElements.jwtSecret.value}
            : {protocol_version: 1, action, token};
          const response = await fetch('/api/decoder/actions', {method: 'POST', cache: 'no-store',
            headers: {'Content-Type': 'application/json'}, body: JSON.stringify(request), signal: run.controller.signal});
          const body = await response.json();
          if (!response.ok) throw new Error(body.error || `Decoder service returned ${response.status}`);
          if (!isJwtInspection(body)) throw new TypeError('Decoder service returned a malformed JWT result.');
          if (revision !== state.jwtRevision) {
            state.jwtDropped = true;
            setToolsNotice('ready', 'The JWT input changed during the check, so its result is not shown and the token is not verified. Check it again.');
            return;
          }
          state.jwtResult = body;
          state.jwtDropped = false;
          setToolsNotice(body.ok ? 'ready' : 'error', body.ok
            ? (action === 'jwt_verify' ? 'JWT signature check completed locally.' : 'JWT decoded without checking its signature.')
            : (body.error || 'JWT inspection failed.'));
        } catch (error) {
          if (error?.name === 'AbortError') setToolsNotice('ready', `JWT inspection was cancelled.${state.jwtResult ? ' The previous inspection is unchanged.' : ''}`);
          else setToolsNotice('error', error.message);
        } finally {
          run?.finish();
          state.jwtController = null;
          toolsElements.jwtSecret.value = '';
          state.jwtPending = false;
          renderTools();
        }
      }

      async function createJwtToken() {
        if (state.jwtPending) return;
        let run = null;
        try {
          const algorithm = toolsElements.jwtAlgorithm.value;
          let expiration = null;
          if (toolsElements.jwtExpiry.value.trim()) {
            expiration = Number(toolsElements.jwtExpiry.value);
            if (!Number.isInteger(expiration) || expiration < 1 || expiration > 604800) throw new TypeError('Expiry must be between one second and seven days.');
          }
          const request = {protocol_version: 1, action: 'jwt_create', payload_json: toolsElements.jwtPayload.value,
            algorithm, secret: algorithm === 'none' ? '' : toolsElements.jwtCreateSecret.value,
            expires_in_seconds: expiration, allow_unsigned_confirmed: algorithm === 'none' && toolsElements.jwtConfirmUnsigned.checked};
          state.jwtPending = true;
          run = startToolsOperation('Creating the test JWT locally');
          state.jwtController = run.controller;
          renderTools();
          const response = await fetch('/api/decoder/actions', {method: 'POST', cache: 'no-store',
            headers: {'Content-Type': 'application/json'}, body: JSON.stringify(request), signal: run.controller.signal});
          const body = await response.json();
          if (!response.ok) throw new Error(body.error || `Decoder service returned ${response.status}`);
          if (!isJwtCreation(body) || !body.ok || !body.token) throw new TypeError(body.error || 'Decoder service returned a malformed created token.');
          // Another token: nothing said of the one before belongs to it.
          toolsElements.jwtToken.value = body.token;
          state.jwtRevision += 1; state.jwtResult = null; state.jwtDropped = false;
          toolsElements.jwtConfirmUnsigned.checked = false;
          setToolsNotice('ready', `${algorithm} test token created locally. Its signature has not been trusted automatically.`);
        } catch (error) {
          if (error?.name === 'AbortError') setToolsNotice('ready', 'Test token creation was cancelled.');
          else setToolsNotice('error', error.message);
          run?.finish();
          state.jwtController = null;
          toolsElements.jwtCreateSecret.value = '';
          state.jwtPending = false;
          renderTools();
          return;
        }
        run.finish();
        state.jwtController = null;
        toolsElements.jwtCreateSecret.value = '';
        state.jwtPending = false;
        await runJwtAction('jwt_inspect');
      }
