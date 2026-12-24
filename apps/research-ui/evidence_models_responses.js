// What the backend serves, checked before any view reads it: broker
// refusals and the broker's event window, artifacts and canvas captures, the
// API Collection, the Origin Trace, a request's signal profile and a window
// of a Wasm module's inspection. A part of the evidence models; loads after
// evidence_models.js.

      // protocol/broker-refusal-v1.md: the record the broker stores in place of
      // one it refused at validation. The same rules as IsValidBrokerRefusal
      // in src/capture/event.cpp; null for a record any reader refuses.
      const brokerRefusalReasons = ['protocol_version', 'header_size', 'process_id', 'payload_size', 'reserved',
        'category', 'type', 'flags', 'network_class', 'typed_payload'];
      // A refusal's reason chip carries its own label and meaning rather than
      // a glossary entry: tokens such as type and reserved are common words a
      // named gap could also use.
      const brokerRefusalReasonLabels = new Map([
        ['protocol_version', {label: 'Protocol version', meaning: 'The record was not event protocol version 3, so its place could not be read; the refusal is on the broker\'s own stream.'}],
        ['header_size', {label: 'Header size', meaning: 'The record did not have a 144-byte header, so its place could not be read; the refusal is on the broker\'s own stream.'}],
        ['process_id', {label: 'Reserved process ID', meaning: 'The record claimed process 4294967295, which the broker reserves for its own stream.'}],
        ['payload_size', {label: 'Payload size', meaning: 'The record declared more than 128 payload bytes.'}],
        ['reserved', {label: 'Reserved bytes', meaning: 'A reserved header field or record byte was not zero.'}],
        ['category', {label: 'Unknown category', meaning: 'The record had a category this protocol does not define.'}],
        ['type', {label: 'Unknown type', meaning: 'The record had a type this protocol does not define, or was a broker_refusal, which only the broker writes.'}],
        ['flags', {label: 'Unknown flag', meaning: 'The record had a flag this protocol does not define.'}],
        ['network_class', {label: 'Network class', meaning: 'The record had a scheme class or loader kind it cannot carry.'}],
        ['typed_payload', {label: 'Typed payload', meaning: 'The record failed its type\'s payload validator.'}]
      ]);
      const brokerRefusalCategories = ['unknown', 'canvas', 'webgl', 'web_audio', 'navigator', 'permissions',
        'storage', 'webrtc', 'wasm', 'network', 'vm', 'artifact', 'runtime'];
      const brokerProcessId = 0xffffffff;
      function decodeBrokerRefusal(event) {
        if (event?.type !== 'broker_refusal' || event.protocol_version !== 3 || event.payload_size !== 128 ||
            event.payload_encoding !== 'hex' || typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload) ||
            event.payload_truncated !== false || event.flags !== 0 || Object.hasOwn(event, 'scheme_class') ||
            Object.hasOwn(event, 'loader_kind') ||
            ['browser_context_id_high', 'browser_context_id_low', 'encoded_data_length', 'decoded_body_length']
              .some(key => event[key] !== '0') ||
            ['status_code', 'error_code', 'resource_type', 'initiator_request_id', 'initiator_process_id']
              .some(key => event[key] !== 0)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer);
        const u64 = offset => view.getBigUint64(offset, true);
        const reason = view.getUint16(4, true), identity = view.getUint16(6, true);
        if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== 128 || reason < 1 ||
            reason > brokerRefusalReasons.length || bytes.slice(56).some(byte => byte !== 0)) return null;
        const refused = {
          protocol_version: view.getUint16(8, true), header_size: view.getUint16(10, true),
          category: view.getUint16(12, true), type: view.getUint16(14, true), payload_size: view.getUint32(16, true),
          flags: view.getUint16(20, true), scheme_class: bytes[22], loader_kind: bytes[23],
          sequence_number: String(u64(32)), monotonic_time_ns: String(u64(40)),
          process_id: view.getUint32(48, true), thread_id: view.getUint32(52, true)
        };
        const category = brokerRefusalCategories[refused.category] ?? 'unknown';
        if (event.category !== category) return null;
        // Every check before the reason passed and the reason's own failed.
        const holds = (check, passed) => reason === check ? !passed : reason < check || passed;
        if (!holds(1, refused.protocol_version === 3) || !holds(2, refused.header_size === 144) ||
            !holds(3, refused.process_id !== brokerProcessId) || !holds(4, refused.payload_size <= 128) ||
            !holds(6, category !== 'unknown')) return null;
        const received = String(u64(24));
        const brokerStream = reason <= 3;
        const placed = brokerStream
          ? identity === 2 && event.process_id === brokerProcessId && event.thread_id === 0 &&
            event.sequence_number !== '0' && event.monotonic_time_ns === received && event.tab_id === 0 &&
            ['navigation_id', 'frame_id', 'artifact_id', 'parent_event_id', 'request_id'].every(key => event[key] === '0')
          : identity === 1 && event.process_id === refused.process_id && event.thread_id === refused.thread_id &&
            event.sequence_number === refused.sequence_number && event.monotonic_time_ns === refused.monotonic_time_ns;
        return placed ? {
          reason: brokerRefusalReasons[reason - 1], identity: brokerStream ? 'broker' : 'refused',
          received_monotonic_time_ns: received, refused
        } : null;
      }

      function brokerRefusalsFromEvents(events) {
        const refusals = [];
        for (const event of events) {
          const decoded = event?.type === 'broker_refusal' ? decodeBrokerRefusal(event) : null;
          if (!decoded) continue;
          const existing = refusals.find(refusal => refusal.category === event.category && refusal.reason === decoded.reason);
          if (existing) existing.count += 1n;
          else refusals.push({category: event.category, reason: decoded.reason, count: 1n});
        }
        return refusals;
      }

      function isBrokerRefusalList(value) {
        if (!Array.isArray(value)) return false;
        const keys = new Set();
        return value.every(refusal => isPlainObject(refusal) && Object.keys(refusal).length === 3 &&
          brokerRefusalCategories.includes(refusal.category) && brokerRefusalReasons.includes(refusal.reason) &&
          isCaptureTotal(refusal.count) && refusal.count !== '0' &&
          !keys.has(`${refusal.category}:${refusal.reason}`) && keys.add(`${refusal.category}:${refusal.reason}`));
      }

      function isBrokerEvent(event) {
        if (!isPlainObject(event) || !Number.isInteger(event.protocol_version)) return false;
        const payloadLimit = event.protocol_version === 1 ? 48
          : event.protocol_version === 2 || event.protocol_version === 3 ? 128 : null;
        if (payloadLimit === null || !eventTypes[event.protocol_version]?.has(event.type)) return false;
        if (!eventCategories.has(event.category)) return false;
        // Only a refusal of a record with an unknown category files under it.
        if (event.protocol_version >= 2 && (event.category === 'unknown' && event.type !== 'broker_refusal' ||
          event.type === 'unknown')) return false;
        if (!isSafeIntegerInRange(event.payload_size, 0, payloadLimit)) return false;
        if (event.payload_encoding !== 'hex' || typeof event.payload !== 'string') return false;
        if (event.payload.length !== event.payload_size * 2 || !/^[0-9a-f]*$/i.test(event.payload)) return false;

        if (event.protocol_version === 1) {
          const legacyUint64Fields = [
            'session_id', 'sequence_number', 'monotonic_time_ns', 'navigation_id',
            'frame_id', 'artifact_id', 'parent_event_id'
          ];
          return legacyUint64Fields.every(field => isSafeIntegerInRange(event[field], 0, Number.MAX_SAFE_INTEGER)) &&
            ['process_id', 'thread_id'].every(field => isSafeIntegerInRange(event[field], 0, 0xffffffff));
        }

        if (!uint64Fields.every(field => isCanonicalInteger(event[field], 0n, uint64Max))) return false;
        if (event.protocol_version === 3 && !isSafeIntegerInRange(event.tab_id, 0, 0xffffffff)) return false;
        if (event.protocol_version === 2 && Object.hasOwn(event, 'tab_id')) return false;
        const contextFieldPresence = browserContextFields.map(field => Object.hasOwn(event, field));
        if (contextFieldPresence[0] !== contextFieldPresence[1]) return false;
        if (contextFieldPresence[0] &&
            !browserContextFields.every(field => isCanonicalInteger(event[field], 0n, uint64Max))) return false;
        if (!int64Fields.every(field => isCanonicalInteger(event[field], int64Min, int64Max, true))) return false;
        if (!uint32Fields.every(field => isSafeIntegerInRange(event[field], 0, 0xffffffff))) return false;
        if (!uint16Fields.every(field => isSafeIntegerInRange(event[field], 0, 0xffff))) return false;
        if ((event.flags & ~0x7) !== 0) return false;
        if (Object.hasOwn(event, 'scheme_class') && (event.protocol_version !== 3 ||
          !requestSchemeClassNames.has(event.scheme_class) || event.category !== 'network' ||
          !schemeClassTypes.has(event.type))) return false;
        if (Object.hasOwn(event, 'loader_kind') && !loaderKindValid(event)) return false;
        if (!isSafeIntegerInRange(event.status_code, -0x80000000, 0x7fffffff)) return false;
        if (!isSafeIntegerInRange(event.error_code, -0x80000000, 0x7fffffff)) return false;
        if (typeof event.payload_truncated !== 'boolean') return false;
        return event.payload_truncated === Boolean(event.flags & 1) &&
          (event.type !== 'wasm_dispatch_observation' || decodeNativeWasmObservation(event) !== null) &&
          (event.type !== 'wasm_indirect_observation' || decodeNativeWasmIndirectObservation(event) !== null) &&
          (event.type !== 'wasm_execution_outcome' || decodeNativeWasmExecutionOutcome(event) !== null) &&
          (event.type !== 'wasm_dispatch_overflow' && event.type !== 'wasm_indirect_overflow' ||
            decodeWasmOverflow(event) !== null) &&
          (event.type !== 'js_dispatch_observation' || decodeNativeJsObservation(event) !== null) &&
          (event.type !== 'memory_cache_reuse' || decodeMemoryCacheReuse(event) !== null) &&
          (event.type !== 'broker_refusal' || decodeBrokerRefusal(event) !== null) &&
          (!webSocketRecordTypes.has(event.type) || decodeWebSocketRecord(event) !== null) &&
          (!event.type.startsWith('js_invocation_') || decodeNativeJsInvocation(event) !== null) &&
          (!['wasm_guest_dispatch','wasm_guest_invocation'].includes(event.type) || decodeNativeGuestRecord(event) !== null);
      }

      function isBrokerResponse(body) {
        return isPlainObject(body) &&
          Array.isArray(body.events) &&
          isSafeIntegerInRange(body.count, 0, 5000) &&
          body.count === body.events.length &&
          (body.capture_mode === undefined || ['live', 'demo', 'idle'].includes(body.capture_mode)) &&
          (body.broker_connected === undefined || typeof body.broker_connected === 'boolean') &&
          (body.capture_stopped === undefined || typeof body.capture_stopped === 'boolean') &&
          (body.session_ended === undefined || typeof body.session_ended === 'boolean') &&
          (body.capture_controls_available === undefined || typeof body.capture_controls_available === 'boolean') &&
          (body.stealth_session === undefined || typeof body.stealth_session === 'boolean') &&
          (body.native_stealth === undefined || typeof body.native_stealth === 'boolean') &&
          (body.quiet_mode === undefined || typeof body.quiet_mode === 'boolean') &&
          (body.sequence_gaps === undefined || isCaptureTotal(body.sequence_gaps)) &&
          (body.queue_drops === undefined || isCaptureTotal(body.queue_drops)) &&
          (body.sequence_gaps_saturated === undefined || typeof body.sequence_gaps_saturated === 'boolean') &&
          (body.queue_drops_saturated === undefined || typeof body.queue_drops_saturated === 'boolean') &&
          (body.named_gaps === undefined || isNamedGapList(body.named_gaps)) &&
          (body.broker_refusals === undefined || isBrokerRefusalList(body.broker_refusals)) &&
          (body.canvas_render_captures === undefined ||
            (body.capture_mode === 'demo' &&
              Array.isArray(body.canvas_render_captures) &&
              body.canvas_render_captures.length <= 16 &&
              body.canvas_render_captures.every(isCanvasRenderCapture))) &&
          (body.event_window === undefined || isEventWindow(body.event_window)) &&
          (body.network_events === undefined || (Array.isArray(body.network_events) && body.network_events.length <= 5000 &&
            body.network_events.every(event => isBrokerEvent(event) && event.category === 'network' &&
              (networkLifecycleTypes.has(event.type) || networkRequestDetailTypes.has(event.type) ||
                networkContextTypes.has(event.type))))) &&
          body.events.every(isBrokerEvent);
      }

      function isCanvasRenderArgument(value) {
        return (typeof value === 'number' && Number.isFinite(value) && Math.abs(value) <= 1_000_000) ||
          isBoundedText(value, 1024);
      }

      function isCanvasRenderCall(call) {
        if (!isPlainObject(call) || !Array.isArray(call.arguments) || call.arguments.length > 8 ||
            !call.arguments.every(isCanvasRenderArgument) ||
            (call.property !== undefined && typeof call.property !== 'boolean')) return false;
        if (call.property === true) {
          return canvasReplayProperties.has(call.name) && call.arguments.length === 1;
        }
        return canvasReplayMethods.has(call.name);
      }

      function isCanvasRenderCapture(capture) {
        return isPlainObject(capture) && isBoundedText(capture.id, 128) &&
          capture.context === '2D' && isSafeIntegerInRange(capture.width, 1, 4096) &&
          isSafeIntegerInRange(capture.height, 1, 4096) &&
          capture.width * capture.height <= 16 * 1024 * 1024 &&
          isBoundedText(capture.readback, 64) &&
          (capture.operationHash === null || /^[0-9a-f]{8,64}$/.test(capture.operationHash)) &&
          Array.isArray(capture.calls) && capture.calls.length <= 128 &&
          capture.calls.every(isCanvasRenderCall);
      }

      // How the answer that carried a script or module ended when not with its
      // last byte. A record of whole content has no completion.
      const artifactCompletions = new Map([
        ['aborted', 'Cut short: the answer broke off, so this may be only the start of the file.'],
        ['cancelled', 'Cut short: the load was stopped, so this may be only the start of the file.'],
        ['unobserved', 'May be cut short: the end of the answer was not seen.']
      ]);
      function artifactCutText(completion) {
        return artifactCompletions.get(completion) ?? '';
      }
      // The words before the reason, for a badge or a title.
      function artifactCutLabel(completion) {
        return artifactCutText(completion).split(':', 1)[0].toLowerCase();
      }

      function isArtifact(artifact) {
        if (!isPlainObject(artifact) ||
          (Object.hasOwn(artifact, 'execution_context_id') !== Object.hasOwn(artifact, 'capture_origin'))) {
          return false;
        }
        if (Object.hasOwn(artifact, 'completion') && !(artifactCompletions.has(artifact.completion) &&
          ['javascript', 'wasm'].includes(artifact.kind) && artifact.capture_origin === 'network_response')) return false;
        if (artifact.kind === 'wasm_guest_adapter' && artifact.capture_origin !== 'native_wasm_guest') return false;
        // Request content and header blocks are created by one browser network record.
        if (networkRequestArtifactKinds.has(artifact.kind) !== (artifact.capture_origin === 'network_request') ||
          (networkRequestArtifactKinds.has(artifact.kind) && (artifact.execution_context_id !== '0' ||
            !isCanonicalInteger(artifact.creator_event_id, 1n, uint64Max)))) return false;
        if (artifact.capture_origin === 'native_wasm_guest' && (!['bytecode_buffer','wasm_guest_adapter'].includes(artifact.kind) ||
          !['frame_id','parent_artifact_id','creator_event_id','execution_context_id'].every(k => isCanonicalInteger(artifact[k],1n,uint64Max)))) return false;
        if (Object.hasOwn(artifact, 'execution_context_id')) {
          if (!isCanonicalInteger(artifact.execution_context_id, 0n, uint64Max) ||
            !artifactCaptureOrigins.has(artifact.capture_origin) ||
            (['dynamic_javascript', 'runtime_allocating_script', 'stack_script', 'compiled_script', 'shields_injected']
              .includes(artifact.capture_origin) &&
              (artifact.kind !== 'javascript' || artifact.execution_context_id === '0')) ||
            ((artifact.kind === 'stack') !== (artifact.capture_origin === 'request_stack')) ||
            ((artifact.kind === 'websocket_messages') !== (artifact.capture_origin === 'websocket')) ||
            (artifact.kind === 'websocket_messages' &&
              (artifact.execution_context_id !== '0' || artifact.creator_event_id === '0')) ||
            (artifact.capture_origin.startsWith('webassembly_') &&
              (!['wasm', 'wasm_error'].includes(artifact.kind) || artifact.execution_context_id === '0')) ||
            // The error text of a refused module belongs to its compiled script record.
            (artifact.kind === 'wasm_error' &&
              (!artifact.capture_origin.startsWith('webassembly_') || artifact.creator_event_id === '0')) ||
            (artifact.capture_origin === 'canvas_to_data_url' &&
              (artifact.kind !== 'canvas_data_url' || artifact.execution_context_id !== '0')) ||
            (artifact.capture_origin === 'runtime_typed_array' &&
              (artifact.kind !== 'bytecode_buffer' || artifact.execution_context_id === '0'))) return false;
        }
        return artifact.protocol_version === 1 &&
          artifactIdentifierFields.every(field => isCanonicalInteger(artifact[field], 0n, uint64Max)) &&
          artifactKinds.has(artifact.kind) &&
          typeof artifact.url === 'string' && artifact.url.length > 0 &&
          typeof artifact.mime_type === 'string' && artifact.mime_type.length > 0 &&
          isSafeIntegerInRange(artifact.byte_size, 0, Number.MAX_SAFE_INTEGER) &&
          typeof artifact.sha256 === 'string' && /^[0-9a-f]{64}$/.test(artifact.sha256) &&
          typeof artifact.sensitive === 'boolean' &&
          // A WebSocket log is sensitive only when it holds what the messages said.
          (artifact.kind === 'websocket_messages' ||
            artifact.sensitive === (['response_body', 'canvas_data_url'].includes(artifact.kind) ||
              networkRequestArtifactKinds.has(artifact.kind)));
      }

      function isArtifactResponse(body) {
        return isPlainObject(body) &&
          Array.isArray(body.artifacts) &&
          isSafeIntegerInRange(body.count, 0, 5000) &&
          body.count === body.artifacts.length &&
          (body.artifact_receiver_configured === undefined || typeof body.artifact_receiver_configured === 'boolean') &&
          (body.artifact_receiver_connected === undefined || typeof body.artifact_receiver_connected === 'boolean') &&
          body.artifacts.every(isArtifact);
      }

      // Mirrors the backend's workspace::normalize for an API Collection. Names,
      // header names and method templates keep their bounds; contents, counts
      // and folder depth have none, and `limits` records what an older host
      // wrote, so a document written under other limits still reads.
      function isApiCollection(collection) {
        const exactKeys = (value, keys) => isPlainObject(value) &&
          Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));
        const controls = /[\x00-\x1f\x7f]/u;
        const validName = value => isBoundedText(value, 128) && value.trim() === value &&
          value.length > 0 && !value.includes('/') && !controls.test(value);
        const validVariables = value => {
          if (!Array.isArray(value)) return false;
          const names = new Set();
          return value.every(variable => {
            if (!exactKeys(variable, ['name', 'value']) || typeof variable.name !== 'string' ||
                !/^[A-Za-z_][A-Za-z0-9_.-]*$/u.test(variable.name) || names.has(variable.name) ||
                typeof variable.value !== 'string' || controls.test(variable.value)) return false;
            names.add(variable.name);
            return true;
          });
        };
        // The HTTP client computes framing and connection headers; credentials
        // and cookies are kept as the researcher wrote them.
        const framing = new Set(['connection', 'content-length', 'host', 'keep-alive', 'proxy-connection',
          'te', 'trailer', 'transfer-encoding', 'upgrade']);
        const validHeaders = value => {
          if (!Array.isArray(value)) return false;
          const names = new Set();
          return value.every(header => {
            if (!exactKeys(header, ['name', 'value']) || !isBoundedText(header.name, 128) ||
                !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/u.test(header.name) || typeof header.value !== 'string' ||
                controls.test(header.value)) return false;
            const lower = header.name.toLowerCase();
            if (framing.has(lower) || names.has(lower)) return false;
            names.add(lower);
            return true;
          });
        };
        const validTemplate = (value, maximumBytes) => typeof value === 'string' &&
          utf8ByteLength(value) <= maximumBytes && value.trim() === value && value.length > 0 && !controls.test(value);
        if (!exactKeys(collection, ['contract_version', 'document_kind', 'generation', 'updated_at_ms',
          'folders', 'requests', 'limits']) || collection.contract_version !== 1 ||
          collection.document_kind !== 'api-collection' ||
          !isSafeIntegerInRange(collection.generation, 0, Number.MAX_SAFE_INTEGER) ||
          !isSafeIntegerInRange(collection.updated_at_ms, 0, Number.MAX_SAFE_INTEGER) ||
          !isPlainObject(collection.limits) ||
          !Array.isArray(collection.folders) || collection.folders.length < 1 ||
          !Array.isArray(collection.requests)) return false;
        const folderIds = new Set();
        const folderNames = new Set();
        const folders = new Map();
        for (const folder of collection.folders) {
          if (!exactKeys(folder, ['id', 'name', 'parent_id', 'variables']) ||
              !isSafeIntegerInRange(folder.id, 1, Number.MAX_SAFE_INTEGER) || folderIds.has(folder.id) ||
              !validName(folder.name) || (folder.parent_id !== null &&
                !isSafeIntegerInRange(folder.parent_id, 1, Number.MAX_SAFE_INTEGER)) ||
              !validVariables(folder.variables)) return false;
          folderIds.add(folder.id); folders.set(folder.id, folder);
        }
        const root = folders.get(1);
        if (!root || root.name !== 'API Collection' || root.parent_id !== null ||
            collection.folders.some(folder => folder.id !== 1 && folder.parent_id === null)) return false;
        // A walk toward the root stops at a folder already known to reach it,
        // so a hierarchy of any depth is checked in linear time and a cycle is
        // found on the walk that enters it.
        const reachesRoot = new Set([1]);
        for (const folder of collection.folders) {
          const siblingKey = `${folder.parent_id ?? 'root'}\u0000${folder.name.toLocaleLowerCase()}`;
          if (folderNames.has(siblingKey)) return false;
          folderNames.add(siblingKey);
          const walked = new Set();
          let current = folder;
          while (!reachesRoot.has(current.id)) {
            if (walked.has(current.id) || !folders.has(current.parent_id)) return false;
            walked.add(current.id);
            current = folders.get(current.parent_id);
          }
          for (const id of walked) reachesRoot.add(id);
        }
        const requestIds = new Set();
        const requestNames = new Set();
        for (const request of collection.requests) {
          if (!exactKeys(request, ['id', 'folder_id', 'name', 'url', 'method', 'headers', 'body',
            'timeout_ms', 'variables', 'created_at_ms', 'updated_at_ms']) ||
              !isSafeIntegerInRange(request.id, 1, Number.MAX_SAFE_INTEGER) || requestIds.has(request.id) ||
              !folderIds.has(request.folder_id) || !validName(request.name) ||
              !validTemplate(request.url, Infinity) || !validTemplate(request.method, 256) ||
              !validHeaders(request.headers) || typeof request.body !== 'string' ||
              !isSafeIntegerInRange(request.timeout_ms, 100, 30000) || !validVariables(request.variables) ||
              !isSafeIntegerInRange(request.created_at_ms, 0, Number.MAX_SAFE_INTEGER) ||
              !isSafeIntegerInRange(request.updated_at_ms, request.created_at_ms, Number.MAX_SAFE_INTEGER)) return false;
          const nameKey = `${request.folder_id}\u0000${request.name.toLocaleLowerCase()}`;
          if (requestNames.has(nameKey)) return false;
          requestNames.add(nameKey); requestIds.add(request.id);
        }
        if (collection.generation === 0) {
          return collection.updated_at_ms === 0 && collection.folders.length === 1 &&
            root.variables.length === 0 && collection.requests.length === 0;
        }
        return collection.updated_at_ms > 0;
      }

      function isOriginTraceResponse(body) {
        if (!isPlainObject(body) || body.contract_version !== 1 ||
            body.document_kind !== 'origin-trace' ||
            !isCanonicalInteger(body.request_id, 0n, uint64Max) ||
            !['complete', 'partial', 'empty', 'ambiguous'].includes(body.status) ||
            !Array.isArray(body.steps) || body.steps.length > 32 ||
            !Array.isArray(body.gaps) || body.gaps.length > 32 ||
            !Array.isArray(body.artifacts) ||
            !isPlainObject(body.coverage)) return false;
        const coverage = body.coverage;
        // A version 1 document written before timestamp adjacency existed has
        // no time_adjacent_links and no adjacent rows, so absence reads as zero;
        // a present value must still be valid.
        const timeAdjacentLinks = Object.hasOwn(coverage, 'time_adjacent_links') ? coverage.time_adjacent_links : 0;
        // A time-adjacent row occupies a step without being a link, so
        // linked_steps stays an identity measure and the two link classes still
        // account for all of it.
        if (!['linked_steps', 'observed_links', 'correlated_links', 'gap_count', 'percent']
          .every(field => isSafeIntegerInRange(coverage[field], 0, field === 'percent' ? 100 : 32)) ||
          !isSafeIntegerInRange(timeAdjacentLinks, 0, 1) ||
          coverage.linked_steps + timeAdjacentLinks !== Math.max(0, body.steps.length - 1) ||
          coverage.observed_links + coverage.correlated_links !== coverage.linked_steps ||
          coverage.gap_count !== body.gaps.length) return false;
        // Timestamp proximity is terminal and never stands in for an identity
        // predecessor, so it is always the last step and always accompanied by
        // the gap it failed to close.
        const adjacentSteps = body.steps.filter(step => step?.confidence === 'time_adjacent');
        if (adjacentSteps.length !== timeAdjacentLinks ||
          (adjacentSteps.length > 0 && (adjacentSteps[0] !== body.steps[body.steps.length - 1] ||
            !body.gaps.some(gap => isPlainObject(gap) && gap.reason === 'no_predecessor')))) return false;
        const validStep = step => isPlainObject(step) && isPlainObject(step.event) &&
          isCanonicalInteger(step.event.session_id, 0n, uint64Max) &&
          BigInt(step.event.session_id) > 0n &&
          isSafeIntegerInRange(step.event.process_id, 0, 0xffffffff) &&
          isCanonicalInteger(step.event.sequence_number, 0n, uint64Max) &&
          BigInt(step.event.sequence_number) > 0n &&
          isCanonicalInteger(step.monotonic_time_ns, 0n, uint64Max) &&
          isCanonicalInteger(step.frame_id, 0n, uint64Max) &&
          isCanonicalInteger(step.artifact_id, 0n, uint64Max) &&
          isCanonicalInteger(step.request_id, 0n, uint64Max) &&
          eventCategories.has(step.category) &&
          typeof step.operation === 'string' && step.operation.length > 0 &&
          typeof step.value === 'string' && step.value.length <= 256 &&
          ['trace_target', 'parent_event', 'request_initiator', 'request_lifecycle', 'artifact_request', 'temporal_adjacency',
            'issued_during_invocation', 'invocation_settlement', 'invocation_value_flow'].includes(step.relation) &&
          ['observed', 'correlated', 'time_adjacent'].includes(step.confidence) &&
          (step.relation === 'temporal_adjacency') === (step.confidence === 'time_adjacent') &&
          // Invocation identity is observed; exact value flow is the only
          // correlated invocation link, and time never stands in for either.
          (step.relation !== 'invocation_value_flow' || step.confidence === 'correlated') &&
          (!['issued_during_invocation', 'invocation_settlement'].includes(step.relation) || step.confidence === 'observed');
        const validGap = gap => isPlainObject(gap) &&
          ['ambiguous_request', 'missing_event', 'no_predecessor', 'cycle', 'step_limit', 'capture_gap',
            'value_flow_ambiguous', 'value_flow_unsearched'].includes(gap.reason) &&
          isSafeIntegerInRange(gap.after_step, 0, 31) &&
          typeof gap.detail === 'string' && gap.detail.length > 0;
        return body.steps.every(validStep) && body.gaps.every(validGap);
      }

      function isSignalEventReference(reference) {
        return isPlainObject(reference) &&
          Object.keys(reference).length === 2 &&
          isSafeIntegerInRange(reference.process_id, 0, 0xffffffff) &&
          isCanonicalInteger(reference.sequence_number, 1n, uint64Max);
      }

      function isRequestSignalProfile(body) {
        if (!isPlainObject(body) || Object.keys(body).length !== 10 ||
            body.protocol_version !== 1 || body.document_kind !== 'request-signal-profile' ||
            !isCanonicalInteger(body.session_id, 1n, uint64Max) ||
            !isCanonicalInteger(body.request_id, 1n, uint64Max) ||
            !isCanonicalInteger(body.navigation_id, 0n, uint64Max) ||
            !isCanonicalInteger(body.frame_id, 0n, uint64Max) ||
            !isSignalEventReference(body.root_event) ||
            (body.initiator_event !== null && !isSignalEventReference(body.initiator_event)) ||
            !Array.isArray(body.signals) || body.signals.length > 8 ||
            !isPlainObject(body.coverage)) return false;
        const categories = new Set();
        const expectedProcessID = (body.initiator_event ?? body.root_event).process_id;
        let hasSaturatedCount = false;
        const validSignals = body.signals.every(signal => {
          if (!isPlainObject(signal) || Object.keys(signal).length !== 6 ||
              !fingerprintSignalCategories.has(signal.category) || categories.has(signal.category) ||
              !['parent_chain', 'same_context'].includes(signal.relation) ||
              !isCanonicalInteger(signal.event_count, 1n, uint64Max) ||
              !isSignalEventReference(signal.first_event) ||
              !isSignalEventReference(signal.last_event) ||
              signal.first_event.process_id !== expectedProcessID ||
              signal.last_event.process_id !== expectedProcessID) return false;
          categories.add(signal.category);
          hasSaturatedCount ||= signal.event_count === String(uint64Max);
          return signal.confidence === (signal.relation === 'parent_chain' ? 'observed' : 'correlated');
        });
        const coverage = body.coverage;
        return validSignals && Object.keys(coverage).length === 6 &&
          isSafeIntegerInRange(coverage.parent_depth, 0, 32) &&
          coverage.parent_depth_limit === 32 &&
          typeof coverage.copied_from_initiator === 'boolean' &&
          typeof coverage.retention_truncated === 'boolean' &&
          typeof coverage.parent_depth_limited === 'boolean' &&
          typeof coverage.count_saturated === 'boolean' &&
          coverage.copied_from_initiator === (body.initiator_event !== null) &&
          (!coverage.count_saturated || hasSaturatedCount) &&
          (!coverage.parent_depth_limited || coverage.parent_depth === 32);
      }

      // One window of a module's inspection. Rows are in binary order and sit
      // exactly where row_window says, so a page joins its neighbors by index.
      function isWasmInspection(value, source) {
        const window = value?.row_window;
        return value?.schema === 'wasm-inspection-v2' && value.artifact_id === source.artifact_id &&
          value.sha256 === source.sha256 && value.byte_size === source.byte_size &&
          ['decoded', 'partial'].includes(value.status) && Array.isArray(value.rows) && value.rows.length <= 2048 &&
          typeof value.notice === 'string' && value.notice.length <= 512 &&
          Array.isArray(value.omissions) && value.omissions.length <= 128 && value.omissions.every(v => typeof v === 'string' && v.length <= 512) &&
          ['sections', 'defined_functions', 'imported_functions', 'instructions'].every(key => Number.isSafeInteger(value[key]) && value[key] >= 0) &&
          Number.isSafeInteger(window?.offset) && Number.isSafeInteger(window.total_rows) && window.rows === value.rows.length &&
          window.offset + window.rows <= window.total_rows &&
          window.next_offset === (window.offset + window.rows < window.total_rows ? window.offset + window.rows : null) &&
          value.rows.every((row, index) => row && typeof row.kind === 'string' && row.kind.length <= 32 &&
            typeof row.text === 'string' && !/[\r\n\u2028\u2029]/u.test(row.text) &&
            Number.isSafeInteger(row.byte_offset) && row.byte_offset >= 0 && row.byte_offset <= value.byte_size &&
            Number.isSafeInteger(row.byte_end) && row.byte_end >= row.byte_offset && row.byte_end <= value.byte_size &&
            (index === 0 || row.byte_offset >= value.rows[index - 1].byte_offset) &&
            (row.function_index === null || (Number.isSafeInteger(row.function_index) && row.function_index >= 0)));
      }
