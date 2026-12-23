// Request child records (protocol/native-network-v3.md): request_target,
// request_body, response_body, header blocks, cookie lists, script cookies and
// memory_cache_reuse, each checked against its envelope and payload rules.
// A part of the evidence models; loads after evidence_models.js.

      // Shared envelope of request_target and request_body. isBrokerEvent keeps
      // only the generic checks for these types, so one malformed child is
      // shown as malformed in its request instead of failing the whole poll.
      function isRequestChildEnvelope(event, type) {
        return event?.type === type && event.protocol_version === 3 && event.category === 'network' &&
          event.flags === 0 && event.payload_truncated === false && event.payload_size === 128 &&
          event.payload_encoding === 'hex' && typeof event.payload === 'string' && /^[0-9a-f]{256}$/i.test(event.payload) &&
          ['session_id', 'sequence_number', 'parent_event_id'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) &&
          BigInt(event.parent_event_id) < BigInt(event.sequence_number) &&
          isSafeIntegerInRange(event.process_id, 1, 0xffffffff) && event.navigation_id === '0' &&
          event.status_code === 0 && event.error_code === 0 && event.encoded_data_length === '0' &&
          event.decoded_body_length === '0' && event.resource_type === 0;
      }

      const requestSchemes = new Map([[0, null], [1, 'http'], [2, 'https'], [3, 'ws'], [4, 'wss']]);
      const requestTargetRetentions = ['complete', 'retained', 'not_retained_artifact_unavailable',
        'not_retained_transfer_refused', 'not_retained_session_budget', 'not_retained_url'];

      function decodeRequestTargetRecord(event) {
        if (!isRequestChildEnvelope(event, 'request_target') ||
            !isCanonicalInteger(event.artifact_id, 0n, uint64Max)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const version = view.getUint16(0, true);
        const length = view.getUint32(4, true);
        const prefix = Math.min(length, 116);
        const hasArtifact = event.artifact_id !== '0';
        // Version 2 byte 9 says where bytes past the prefix went; version 1 has none.
        const retentionValid = version === 1 ? bytes[9] === 0 && !hasArtifact
          : version === 2 && bytes[9] < requestTargetRetentions.length &&
            (bytes[9] === 0) !== (length > 116) && (bytes[9] === 1) === hasArtifact;
        if (!retentionValid || view.getUint16(2, true) !== 128 || !requestSchemes.has(bytes[8]) ||
            bytes.slice(12, 12 + prefix).some(byte => byte === 0) ||
            bytes.slice(12 + prefix).some(byte => byte !== 0)) return null;
        return {scheme: requestSchemes.get(bytes[8]), port: view.getUint16(10, true), targetLength: length,
          // Decoded as text and only ever assigned to textContent.
          target: new TextDecoder().decode(bytes.slice(12, 12 + prefix)), truncated: length > prefix,
          retention: version === 1 ? (length > prefix ? 'not_recorded' : 'complete') : requestTargetRetentions[bytes[9]],
          artifactId: event.artifact_id, sequenceNumber: event.sequence_number, sessionId: event.session_id,
          processId: event.process_id};
      }

      const requestBodyKinds = ['none', 'bytes', 'file', 'data_pipe', 'chunked_data_pipe', 'mixed', 'unknown'];
      const requestBodyStates = [null, 'no_body', 'empty', 'metadata_only', 'captured', 'captured_truncated',
        'not_captured_body_kind', 'not_captured_artifact_unavailable', 'not_captured_transfer_refused',
        'not_captured_url', 'not_captured_session_budget', 'not_captured_credential_form',
        'not_captured_read_incomplete', 'not_captured_disk_reserve'];
      const requestTokenCharacters = /^[a-z0-9!#$%&'*+.^_`|~-]+\/[a-z0-9!#$%&'*+.^_`|~-]+$/;
      // Version 1 only: in-memory bodies past this were not hashed, and a read
      // kept at most the second as a prefix.
      const requestBodyDigestBytes = 4n * 1024n * 1024n;
      const requestBodyReadBytes = 16n * 1024n * 1024n;

      // Version 1 rules (protocol/native-network-v2.md), kept for older sessions.
      function validRequestBodyV1({kind, state, flags, bodyLength, captured, elements, hasArtifact, zeroDigest}) {
        const [content, digest, sizeLimit, partial, read] = [1, 2, 4, 8, 64].map(bit => (flags & bit) !== 0);
        const isBytes = kind === 1, isNone = kind === 0, readable = kind >= 2 && kind <= 5;
        if ((flags & 0x80) !== 0) return false;
        if (read) {
          // File, blob or stream parts the browser read.
          const exact = [2, 4, 5].includes(state), retained = state === 4 || state === 5;
          if (!content || !readable || partial === exact || hasArtifact !== retained ||
              (!retained && captured !== 0n) || digest === zeroDigest ||
              (kind === 5 && elements < 2) || (kind === 4 && elements !== 1)) return false;
          return {
            2: digest && !sizeLimit && bodyLength === 0n,
            4: digest && !sizeLimit && bodyLength !== 0n && bodyLength <= requestBodyReadBytes && captured === bodyLength,
            5: !digest && sizeLimit && bodyLength > requestBodyReadBytes && captured === requestBodyReadBytes,
            8: !digest && !sizeLimit, 10: !digest && !sizeLimit, 12: !digest && !sizeLimit
          }[state] ?? false;
        }
        if (state === 12 || state === 13 ||
            (digest && (!isBytes || sizeLimit || bodyLength > requestBodyDigestBytes)) || (!digest && !zeroDigest) ||
            (sizeLimit && (!isBytes || bodyLength <= requestBodyDigestBytes)) ||
            (isBytes && state !== 11 && digest === sizeLimit) || (state === 11 && (digest || sizeLimit)) ||
            partial !== (!isNone && !isBytes) || isNone !== (state === 1) ||
            (isNone && (elements !== 0 || bodyLength !== 0n)) || (!isNone && elements === 0)) return false;
        const retained = state === 4 || state === 5;
        if (hasArtifact !== retained || (!retained && captured !== 0n)) return false;
        return {
          1: true, 11: true,
          2: isBytes && bodyLength === 0n,
          3: !content && (!isBytes || bodyLength !== 0n),
          4: content && isBytes && bodyLength !== 0n && captured === bodyLength,
          5: content && isBytes && captured !== 0n && captured < bodyLength,
          6: content && !isNone && !isBytes
        }[state] ?? (content && ((isBytes && bodyLength !== 0n) || readable));
      }

      // Version 2 rules (protocol/native-network-v3.md): every body is read and
      // hashed whole, and bit 7 marks a credential form.
      function validRequestBodyV2({kind, state, flags, bodyLength, captured, elements, hasArtifact, zeroDigest}) {
        const [content, digest, sizeLimit, partial, read, credential] =
          [1, 2, 4, 8, 64, 128].map(bit => (flags & bit) !== 0);
        const isBytes = kind === 1, isNone = kind === 0, unknown = kind === 6, retained = state === 4;
        // Retired: nothing is truncated, budgeted or too large to hash.
        if (sizeLimit || state === 5 || state === 10 || digest === zeroDigest || hasArtifact !== retained ||
            (!retained && captured !== 0n) || isNone !== (state === 1) ||
            (isNone && (credential || elements !== 0 || bodyLength !== 0n)) || (!isNone && elements === 0) ||
            (kind === 4 && elements !== 1)) return false;
        if (read) {
          const exact = [2, 3, 4].includes(state);
          if (unknown || isNone || digest !== exact || partial !== (!exact && !isBytes)) return false;
          // A Metadata only session hashes in-memory bodies and keeps no bytes.
          if (!content) return state === 3 && isBytes && !credential && bodyLength !== 0n;
          return {2: bodyLength === 0n, 4: bodyLength !== 0n && captured === bodyLength, 8: true, 12: true, 13: true}[state] ??
            false;
        }
        // Without a read only an empty in-memory body has a digest, and only a
        // read learns of these.
        if (digest !== (state === 2) || partial !== (!isNone && !isBytes) || [4, 12, 13].includes(state) ||
            (!content && credential !== (state === 11))) return false;
        const refused = content && !unknown && (!isBytes || bodyLength !== 0n);
        return {
          1: true, 2: isBytes && bodyLength === 0n, 3: !content && (!isBytes || bodyLength !== 0n),
          6: content && !isBytes, 7: refused, 8: refused, 9: refused, 11: !content
        }[state] ?? false;
      }

      // Every rule of the request_body payload, shared with the C++ core and the
      // Python evidence validator through tools/check-network-request-wire.mjs.
      function decodeRequestBodyRecord(event) {
        if (!isRequestChildEnvelope(event, 'request_body') ||
            !isCanonicalInteger(event.artifact_id, 0n, uint64Max)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const [kindCode, stateCode, flags, typeLength] = [bytes[4], bytes[5], bytes[6], bytes[7]];
        const version = view.getUint16(0, true);
        const bodyLength = view.getBigUint64(8, true);
        const captured = view.getBigUint64(16, true);
        const elements = view.getUint32(24, true);
        const digest = bytes.slice(32, 64);
        const typeBytes = bytes.slice(64, 128);
        const contentType = String.fromCharCode(...typeBytes.slice(0, Math.min(typeLength, 64)));
        const has = bit => (flags & bit) !== 0;
        const [content, hasDigest, sizeLimit, partial, typePresent, typeOmitted, read, credentialForm] =
          [1, 2, 4, 8, 16, 32, 64, 128].map(has);
        if (![1, 2].includes(version) || view.getUint16(2, true) !== 128 || view.getUint32(28, true) !== 0 ||
            kindCode > 6 || stateCode < 1 || stateCode > 13 || typeLength > 64 || (typePresent && typeOmitted) ||
            typePresent !== (typeLength !== 0) || typeBytes.slice(typeLength).some(byte => byte !== 0) ||
            (typePresent && !requestTokenCharacters.test(contentType)) || captured > bodyLength ||
            (kindCode === 5 && elements < 2)) return null;
        const record = {kind: kindCode, state: stateCode, flags, bodyLength, captured, elements,
          hasArtifact: event.artifact_id !== '0', zeroDigest: digest.every(byte => byte === 0)};
        if (!(version === 1 ? validRequestBodyV1(record) : validRequestBodyV2(record))) return null;
        return {
          version, kind: requestBodyKinds[kindCode], state: requestBodyStates[stateCode], contentCapture: content,
          lengthPartial: partial, read, credentialForm,
          contentType: typePresent ? contentType : null, contentTypeOmitted: typeOmitted,
          bodyLength: String(bodyLength), capturedLength: String(captured), elementCount: elements,
          sha256: hasDigest ? Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('') : null,
          digestSizeLimit: sizeLimit, artifactId: event.artifact_id,
          sequenceNumber: event.sequence_number, sessionId: event.session_id, processId: event.process_id
        };
      }

      const responseBodyStates = [null, 'captured', 'captured_truncated', 'partial', 'aborted', 'cancelled', 'empty',
        'not_modified', 'redirected', 'not_captured_type', 'not_captured_artifact_unavailable',
        'not_captured_transfer_refused', 'not_captured_session_budget', 'not_captured_disk_reserve', 'blocked_by_orb'];
      const responseCodings = new Map([[1, 'gzip'], [2, 'deflate'], [3, 'br'], [4, 'zstd'], [5, 'dcb'], [6, 'dcz'],
        [7, 'compress'], [15, 'other']]);
      // Versions 1 and 2 only: a body kept at most this prefix.
      const responseCaptureBytes = 16n * 1024n * 1024n;

      // Every rule of the response_body payload (protocol/native-network-v3.md),
      // shared with the C++ core and the Python evidence validator through
      // tools/check-network-request-wire.mjs.
      function decodeResponseBodyRecord(event) {
        if (!isRequestChildEnvelope(event, 'response_body') ||
            !isCanonicalInteger(event.artifact_id, 0n, uint64Max)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const [stateCode, flags, typeLength, codingCount] = [bytes[4], bytes[5], bytes[6], bytes[7]];
        const bodyLength = view.getBigUint64(8, true);
        const captured = view.getBigUint64(16, true);
        const codings = Array.from(bytes.slice(24, 28));
        const partialIndex = view.getUint16(28, true);
        const digest = bytes.slice(32, 64);
        const typeBytes = bytes.slice(64, 128);
        const contentType = String.fromCharCode(...typeBytes.slice(0, Math.min(typeLength, 64)));
        const has = bit => (flags & bit) !== 0;
        const typePresent = has(0x40);
        // Version 2 adds bit 7, snapshots withheld by a byte bound. Version 3
        // keeps every body whole and every media type. Version 4 adds state 14,
        // a body Chromium's ORB kept from the page.
        const version = view.getUint16(0, true);
        const limited = version < 3;
        if (![1, 2, 3, 4].includes(version) || view.getUint16(2, true) !== 128 || view.getUint16(30, true) !== 0 ||
            stateCode < 1 || stateCode > 14 || (flags & ~(version === 1 ? 0x7f : 0xff)) !== 0 || typeLength > 64 ||
            typePresent !== (typeLength !== 0) || typeBytes.slice(typeLength).some(byte => byte !== 0) ||
            (typePresent && !requestTokenCharacters.test(contentType)) || codingCount > 4 ||
            (has(0x10) && codingCount !== 4) ||
            codings.some((coding, index) => index < codingCount ? !responseCodings.has(coding) : coding !== 0)) return null;
        const retained = captured !== 0n;
        const whole = limited && bodyLength > responseCaptureBytes ? responseCaptureBytes : bodyLength;
        if (captured > bodyLength || (event.artifact_id !== '0') !== retained || digest.some(byte => byte !== 0) !== retained ||
            (has(1) && !retained) || (partialIndex !== 0) !== (stateCode === 3) ||
            (has(0x20) && ![1, 2, 6].includes(stateCode))) return null;
        const valid = {
          1: bodyLength !== 0n && captured === bodyLength,
          2: limited && bodyLength > responseCaptureBytes && captured === responseCaptureBytes,
          3: bodyLength !== 0n && captured === whole,
          4: !retained || captured === whole, 5: !retained || captured === whole,
          6: bodyLength === 0n, 7: bodyLength === 0n, 8: bodyLength === 0n, 9: limited && bodyLength === 0n,
          10: !retained, 11: !retained, 12: limited && !retained, 13: !limited && !retained,
          14: version >= 4 && !retained
        }[stateCode];
        if (!valid) return null;
        return {
          version,
          state: responseBodyStates[stateCode], shared: has(1), fromCache: has(2), serviceWorker: has(4),
          stillEncoded: has(8), codingsOmitted: has(0x10), completionUnobserved: has(0x20), snapshotsWithheld: has(0x80),
          contentType: typePresent ? contentType : null,
          codings: codings.slice(0, codingCount).map(coding => responseCodings.get(coding)),
          bodyLength: String(bodyLength), capturedLength: String(captured), partialIndex,
          sha256: retained ? Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('') : null,
          artifactId: event.artifact_id, sequenceNumber: event.sequence_number, parentEventId: event.parent_event_id,
          sessionId: event.session_id, processId: event.process_id, monotonicTimeNs: event.monotonic_time_ns
        };
      }

      const headerSources = [null, 'browser', 'network', 'early_hints'];
      const headerStates = [null, 'captured', 'captured_shared', 'empty', 'not_captured_block_limit',
        'not_captured_artifact_unavailable', 'not_captured_transfer_refused', 'not_captured_session_budget',
        'not_captured_url'];
      // net::ReferrerPolicy + 1, as the Fetch policy names DevTools shows.
      const referrerPolicies = [null, 'no-referrer-when-downgrade', 'strict-origin-when-cross-origin',
        'origin-when-cross-origin', 'unsafe-url', 'origin', 'same-origin', 'strict-origin', 'no-referrer'];
      // Version 2 retains a block or cookie list of any length, so its
      // not_captured_block_limit is only a length past the 32-bit field;
      // version 1 had a 320 KiB block and 2 MiB list limit.
      const HEADER_BLOCK_LIMIT_V1 = 320 * 1024;
      const LENGTH_UNREPRESENTABLE = 0xffffffff;

      // Every rule of the request_headers and response_headers payload
      // (protocol/native-network-v3.md), shared with the C++ core and the
      // Python evidence validator through tools/check-network-request-wire.mjs.
      function decodeHeaderBlockRecord(event) {
        const response = event?.type === 'response_headers';
        if (!isRequestChildEnvelope(event, response ? 'response_headers' : 'request_headers') ||
            !isCanonicalInteger(event.artifact_id, 0n, uint64Max)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const [source, state, policy, family] = [bytes[4], bytes[5], bytes[6], bytes[7]];
        const count = view.getUint32(8, true), length = view.getUint32(12, true);
        const status = view.getUint16(20, true), port = view.getUint16(22, true);
        const address = bytes.slice(24, 40), digest = bytes.slice(48, 80);
        const zero = list => list.every(byte => byte === 0);
        const addressed = family !== 0;
        const version = view.getUint16(0, true);
        if ((version !== 1 && version !== 2) || view.getUint16(2, true) !== 128 || state < 1 || state > 8 ||
            !zero(bytes.slice(44, 48)) || !zero(bytes.slice(80))) return null;
        const httpStatus = status === 0 || (status >= 100 && status <= 999);
        if (response ? policy !== 0 || (source === 1 ? !httpStatus : source === 2 ? !httpStatus || addressed
          : source !== 3 || status !== 103 || addressed)
          : status !== 0 || addressed || (source === 1 ? policy < 1 || policy > 8 : source !== 2 || policy !== 0)) return null;
        if (![0, 4, 6].includes(family) || (!addressed && (port !== 0 || !zero(address))) ||
            (family === 4 && !zero(address.slice(4)))) return null;
        const empty = state === 3, limited = state === 4;
        if ((count === 0) !== empty || (length === 0) !== empty || length < 5 * count ||
            limited !== (version === 1 ? length > HEADER_BLOCK_LIMIT_V1 : length === LENGTH_UNREPRESENTABLE) ||
            zero(digest) !== limited) return null;
        if ((event.artifact_id !== '0') !== (state === 1 || state === 2)) return null;
        const hex = list => Array.from(list, byte => byte.toString(16).padStart(2, '0')).join('');
        let remoteAddress = null;
        if (family === 4) remoteAddress = Array.from(address.slice(0, 4)).join('.');
        if (family === 6) {
          const groups = Array.from({length: 8}, (_, index) => view.getUint16(24 + index * 2, false).toString(16));
          remoteAddress = `[${groups.join(':').replace(/(^|:)0(:0)+(:|$)/, '::')}]`;
        }
        return {
          kind: response ? 'response' : 'request', source: headerSources[source], state: headerStates[state],
          headerCount: count, blockLength: length, hop: view.getUint32(16, true), statusCode: status,
          referrerPolicy: referrerPolicies[policy], remoteAddress, remotePort: port,
          unattributedBlocks: view.getUint32(40, true), sha256: limited ? null : hex(digest),
          artifactId: event.artifact_id, sequenceNumber: event.sequence_number, parentEventId: event.parent_event_id,
          sessionId: event.session_id, processId: event.process_id
        };
      }

      const COOKIE_LIST_LIMIT_V1 = 2 * 1024 * 1024;

      // The cookie_list record ("Cookies" in protocol/native-network-v3.md),
      // shared with the C++ core and the Python validator through
      // tools/check-network-request-wire.mjs.
      function decodeCookieListRecord(event) {
        if (!isRequestChildEnvelope(event, 'cookie_list') || !isCanonicalInteger(event.artifact_id, 0n, uint64Max)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const [direction, state] = [bytes[4], bytes[5]];
        const count = view.getUint32(8, true), blocked = view.getUint32(12, true), length = view.getUint32(16, true);
        const digest = bytes.slice(32, 64);
        const zero = list => list.every(byte => byte === 0);
        const version = view.getUint16(0, true);
        if ((version !== 1 && version !== 2) || view.getUint16(2, true) !== 128 || ![1, 2].includes(direction) ||
            state < 1 || state > 8 || !zero(bytes.slice(6, 8)) || !zero(bytes.slice(28, 32)) || !zero(bytes.slice(64)) ||
            blocked > count) return null;
        const empty = state === 3, limited = state === 4;
        if ((count === 0) !== empty || (length === 0) !== empty || (!empty && length < 16 + 64 * count) ||
            limited !== (version === 1 ? length > COOKIE_LIST_LIMIT_V1 : length === LENGTH_UNREPRESENTABLE) ||
            zero(digest) !== limited) return null;
        if ((event.artifact_id !== '0') !== (state === 1 || state === 2)) return null;
        return {
          direction: direction === 1 ? 'sent' : 'received', state: headerStates[state], cookieCount: count,
          blockedCount: blocked, listLength: length, hop: view.getUint32(20, true),
          unattributedLists: view.getUint32(24, true),
          sha256: limited ? null : Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join(''),
          artifactId: event.artifact_id, sequenceNumber: event.sequence_number, parentEventId: event.parent_event_id,
          sessionId: event.session_id, processId: event.process_id
        };
      }

      const scriptCookieApis = [null, 'document.cookie set', 'document.cookie get', 'cookieStore.set',
        'cookieStore.get', 'cookieStore.getAll', 'cookieStore.delete'];

      // The renderer's script_cookie record (protocol/native-network-v3.md).
      function decodeScriptCookieRecord(event) {
        if (event?.type !== 'script_cookie' || event.protocol_version !== 3 || event.category !== 'network' ||
            event.flags !== 0 || event.payload_truncated !== false || event.payload_size !== 128 ||
            event.payload_encoding !== 'hex' || typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload) ||
            !['session_id', 'sequence_number'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
            !isSafeIntegerInRange(event.process_id, 1, 0xffffffff) ||
            !['parent_event_id', 'request_id', 'artifact_id', 'navigation_id', 'encoded_data_length', 'decoded_body_length']
              .every(key => event[key] === '0') ||
            event.status_code !== 0 || event.error_code !== 0 || event.resource_type !== 0) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const [api, flags] = [bytes[4], bytes[5]];
        const count = view.getUint32(8, true), nameLength = view.getUint32(12, true);
        const valueLength = view.getUint32(16, true), stringLength = view.getUint32(20, true);
        const frame = {kind: bytes[24], flags: bytes[25], combinator: view.getUint16(26, true),
          scriptId: view.getUint32(28, true), position: view.getUint32(32, true), functionStart: view.getUint32(36, true)};
        const stack = bytes.slice(40, 72), value = bytes.slice(72, 104), prefix = bytes.slice(104, 128);
        const zero = list => list.every(byte => byte === 0);
        // Version 2 byte 6 names the isolate: 0 none (no frame or stack), 1 the
        // document, 2 to 4 a worker, whose context ID is the record's frame_id.
        const version = view.getUint16(0, true), thread = bytes[6];
        if (![1, 2, 3].includes(version) || view.getUint16(2, true) !== 128 || api < 1 || api > 6 ||
            (flags & ~(version === 3 ? 0x1f : 0x0f)) !== 0 || bytes[7] !== 0 || count === 0 ||
            (version === 1 ? thread !== 0 : thread > 4 || (thread === 0 && (flags & 6) !== 0)) ||
            (thread >= 2 && !isCanonicalInteger(event.frame_id, 1n, uint64Max))) return null;
        // Version 3: a document.cookie read is a nameless read record (bit 4),
        // whose offset 16 counts unrecorded names, or one name it returned.
        const readRecord = Boolean(flags & 16);
        if (readRecord ? api !== 2 || nameLength !== 0
          : version === 3 && api === 2 && ((flags & 8) !== 0 || stringLength < nameLength)) return null;
        const write = [1, 3, 6].includes(api), truncated = nameLength > 24;
        if (truncated !== Boolean(flags & 1) || (!truncated && !zero(prefix.slice(nameLength)))) return null;
        if (write ? count !== 1 || zero(value) || (flags & 8) : (valueLength !== 0 && !readRecord) || !zero(value)) return null;
        if (api === 1 ? stringLength < nameLength + valueLength : api !== 2 && stringLength !== 0) return null;
        const recorded = Boolean(flags & 2), stacked = Boolean(flags & 4);
        const framed = [1, 2].includes(frame.kind) && frame.scriptId !== 0 && frame.combinator === 0 && (frame.flags & ~3) === 0;
        if (recorded ? !framed : !zero(bytes.slice(24, 40))) return null;
        if (stacked === zero(stack) || (stacked && !recorded)) return null;
        const hex = list => Array.from(list, byte => byte.toString(16).padStart(2, '0')).join('');
        return {
          api: scriptCookieApis[api], write, count, nameLength, nameTruncated: truncated,
          namePrefix: new TextDecoder('utf-8', {fatal: false}).decode(prefix.slice(0, Math.min(nameLength, 24))),
          namePrefixHex: hex(prefix.slice(0, Math.min(nameLength, 24))),
          valueLength: readRecord ? 0 : valueLength, stringLength, frame: recorded ? frame : null,
          stackDigest: stacked ? hex(stack) : null,
          // A version 1 or 2 document.cookie get is the whole read, with no name.
          readRecord: api === 2 && (version < 3 || readRecord), unrecordedNames: readRecord ? valueLength : 0,
          wholeJar: api === 2 && version < 3,
          valueSha256: write ? hex(value) : null, tableFull: Boolean(flags & 8), frameId: event.frame_id,
          thread: version === 1 ? 'document' : (['', 'document', 'dedicated_worker', 'shared_worker', 'service_worker'][thread] || null),
          sessionId: event.session_id, processId: event.process_id, sequenceNumber: event.sequence_number,
          monotonicTimeNs: event.monotonic_time_ns
        };
      }

      // memory_cache_reuse (protocol/native-network-v3.md): the same rules as
      // include/reb/network_scope.hpp, the Python validator and the request index.
      function decodeMemoryCacheReuse(event) {
        if (event?.type !== 'memory_cache_reuse' || event.protocol_version !== 3 || event.category !== 'network' ||
            event.flags !== 0 || event.payload_size !== 128 || typeof event.payload !== 'string' ||
            !/^[0-9a-f]{256}$/i.test(event.payload) || !(event.status_code >= 0) || event.error_code !== 0 ||
            event.resource_type !== 0 ||
            !(event.process_id > 0) || !(event.scheme_class > 0) || !(event.loader_kind >= 16 && event.loader_kind <= 22) ||
            ['navigation_id', 'artifact_id', 'parent_event_id', 'encoded_data_length'].some(key => event[key] !== '0') ||
            ['browser_context_id_high', 'browser_context_id_low'].some(key => (event[key] ?? '0') !== '0') ||
            String(event.decoded_body_length).startsWith('-') ||
            ['session_id', 'sequence_number'].some(key => typeof event[key] !== 'string' || event[key] === '0')) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const [resourceType, flags, length] = [bytes[4], bytes[5], bytes[6]];
        // Version 2 bit 2: the initiator fields name the renderer request whose
        // response Blink reused, in the same process; static data has none.
        const named = (flags & 4) !== 0;
        if (![1, 2].includes(bytes[0]) || bytes[1] !== 0 || bytes[2] !== 128 || bytes[3] !== 0 || resourceType < 1 || resourceType > 15 ||
            (flags & ~(bytes[0] === 2 ? 7 : 3)) !== 0 || (named && (flags & 1) !== 0) ||
            (named ? event.initiator_process_id !== event.process_id || !(event.initiator_request_id > 0)
              : event.initiator_request_id !== 0 || event.initiator_process_id !== 0) ||
            length > 120 || bytes[7] !== 0 || ((flags & 2) !== 0 && length !== 120) ||
            bytes.slice(8, 8 + length).some(byte => byte < 0x21 || byte > 0x7e) ||
            bytes.slice(8 + length).some(byte => byte !== 0)) return null;
        return {resourceType, staticData: (flags & 1) !== 0, hostTruncated: (flags & 2) !== 0,
          host: String.fromCharCode(...bytes.slice(8, 8 + length)),
          source: named ? correlatedRendererIdentity(event) : null};
      }
