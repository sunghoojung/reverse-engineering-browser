// Native Wasm and JavaScript dispatch records: Wasm br_table, call_indirect
// and execution outcome observations with their overflow identities,
// JavaScript dispatch observations, JavaScript invocation records and Wasm
// guest records, each decoded rule by rule as its protocol document states.
// A part of the evidence models; loads after evidence_models.js.

      // The JavaScript invocation context of a Wasm consumer record,
      // protocol/native-js-invocation-v1.md: newVersion stores it at offset,
      // earlier versions reserved those bytes (not observed). State 2 (inside)
      // alone carries a nonzero ID.
      function nativeInvocationContext(bytes, version, newVersion, offset) {
        const view = new DataView(bytes.buffer);
        const state = bytes[offset];
        const id = view.getUint32(offset + 4, true);
        if (bytes.slice(offset + 1, offset + 4).some(byte => byte !== 0) || state > 3 ||
          (state === 2) !== (id !== 0) || (version < newVersion && (state !== 0 || id !== 0))) return null;
        return {state, id};
      }

      function nativeInvocationRow(context) {
        const state = ['', 'none', 'inside', 'unknown'][context.state];
        return state ? {js_invocation: {state, invocation_id: String(context.id)}} : {};
      }

      // Compact identity past a Wasm sample window. Null is malformed, not a
      // partial observation. The callee index is not in an indirect identity.
      function decodeWasmOverflow(event) {
        const indirect = event?.type === 'wasm_indirect_overflow';
        if (event?.type !== 'wasm_dispatch_overflow' && !indirect) return null;
        if (event.protocol_version !== 3 || event.category !== 'vm' || event.flags !== 0 ||
            event.payload_truncated === true || event.artifact_id !== '0' ||
            event.parent_event_id !== '0' ||
            event.payload_encoding !== 'hex' || typeof event.payload !== 'string') return null;
        if (!['session_id', 'sequence_number', 'monotonic_time_ns', 'frame_id'].every(field =>
          isCanonicalInteger(event[field], 1n, uint64Max))) return null;
        if (!['process_id', 'thread_id'].every(field => isSafeIntegerInRange(event[field], 1, 0xffffffff))) return null;
        const size = indirect ? 40 : 32;
        if (event.payload_size !== size || event.payload.length !== size * 2 || !/^[0-9a-f]+$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        if (bytes.length !== size || bytes.some(byte => Number.isNaN(byte))) return null;
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== size || bytes[5] !== 0) return null;
        if (indirect ? view.getBigUint64(32, true) !== 0n : view.getUint32(28, true) !== 0) return null;
        const kind = bytes[4];
        const ring = view.getUint16(6, true);
        const omitted = view.getUint32(indirect ? 28 : 24, true);
        const limit = 16 * 1024 * 1024;
        const label = indirect ? 'call_indirect' : 'br_table';
        if (kind === 2) {
          const identityEnd = indirect ? 28 : 24;
          if (ring !== 0 || omitted < 1 || bytes.slice(8, identityEnd).some(byte => byte !== 0)) return null;
          return `Wasm ${label} overflow omitted ${countText(omitted, 'identity', 'identities')} past the ring. Not a full observation.`;
        }
        if (kind !== 1 || omitted !== 0 || ring >= 32) return null;
        const functionIndex = view.getUint32(8, true);
        const offset = view.getUint32(12, true);
        // The offset has a full observation's bound, not the 16 Mi of an index.
        if (functionIndex >= limit || offset < 8 || offset >= WASM_MODULE_OFFSET_LIMIT) return null;
        if (!indirect) {
          const selector = view.getUint32(16, true);
          const arms = view.getUint32(20, true);
          if (arms >= limit) return null;
          return `Wasm br_table overflow identity: function ${functionIndex}, byte ${offset}, selector ${selector}, arms ${arms}, ring ${ring}. Not a full observation.`;
        }
        const table = view.getUint32(16, true);
        const slot = view.getUint32(20, true);
        const resolution = view.getUint32(24, true);
        const names = ['resolved', 'null', 'out-of-bounds', 'foreign', 'unresolved'];
        if (table >= limit || resolution >= names.length) return null;
        return `Wasm call_indirect overflow identity: caller ${functionIndex}, byte ${offset}, table ${table}, slot ${slot}, resolution ${names[resolution]}, ring ${ring}. Not a full observation.`;
      }

      function decodeNativeWasmObservation(event) {
        if (event?.type !== 'wasm_dispatch_observation' || event.protocol_version !== 3 || event.category !== 'vm' ||
          event.payload_size !== 128 || event.payload_encoding !== 'hex' || event.payload_truncated !== false ||
          event.flags !== 0 || event.parent_event_id !== '0' || Object.hasOwn(event,'dispatch_provenance') ||
          !['session_id','sequence_number','monotonic_time_ns','frame_id','artifact_id'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
          !['process_id','thread_id'].every(key => isSafeIntegerInRange(event[key], 1, 0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const view = new DataView(bytes.buffer);
        const version = view.getUint16(0,true);
        const context = nativeInvocationContext(bytes, version, 2, 24);
        if (![1, 2, 3].includes(version) || view.getUint16(2,true) !== 128 || context === null) return null;
        const callerIndex = view.getUint32(36, true);
        let directCaller = null;
        if (version < 3) {
          if (bytes.slice(32).some(byte => byte !== 0)) return null;
        } else if (bytes.slice(33, 36).some(byte => byte !== 0) || bytes.slice(40).some(byte => byte !== 0)) return null;
        else if (bytes[32] === 0 && callerIndex === 0) directCaller = {kind: 'unknown', function_index: null};
        else if (bytes[32] === 1 && callerIndex < 16777216) directCaller = {kind: 'same-instance', function_index: callerIndex};
        else return null;
        const row = {function_index:view.getUint32(4,true),module_byte_offset:view.getUint32(8,true),
          selector:view.getUint32(12,true),table_count:view.getUint32(16,true),sample_index:view.getUint32(20,true),
          ...nativeInvocationRow(context), ...(directCaller ? {direct_caller: directCaller} : {})};
        return row.function_index < 16777216 && row.module_byte_offset >= 8 && row.module_byte_offset < WASM_MODULE_OFFSET_LIMIT &&
          row.table_count < 16777216 && row.sample_index < 0xffffffff ? row : null;
      }

      // Physical call_indirect: function, offset, table, slot, callee, resolution, sample.
      function decodeNativeWasmIndirectObservation(event) {
        if (event?.type !== 'wasm_indirect_observation' || event.protocol_version !== 3 || event.category !== 'vm' ||
          event.payload_size !== 128 || event.payload_encoding !== 'hex' || event.payload_truncated !== false ||
          event.flags !== 0 || event.parent_event_id !== '0' || Object.hasOwn(event,'dispatch_provenance') ||
          !['session_id','sequence_number','monotonic_time_ns','frame_id','artifact_id'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
          !['process_id','thread_id'].every(key => isSafeIntegerInRange(event[key], 1, 0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const view = new DataView(bytes.buffer);
        const version = view.getUint16(0,true);
        const context = nativeInvocationContext(bytes, version, 2, 32);
        if (![1, 2].includes(version) || view.getUint16(2,true) !== 128 || context === null ||
          bytes.slice(40).some(byte => byte !== 0)) return null;
        const row = {function_index:view.getUint32(4,true),module_byte_offset:view.getUint32(8,true),
          table_index:view.getUint32(12,true),slot:view.getUint32(16,true),callee_function_index:view.getUint32(20,true),
          resolution:view.getUint32(24,true),sample_index:view.getUint32(28,true),...nativeInvocationRow(context)};
        return row.function_index < 16777216 && row.module_byte_offset >= 8 && row.module_byte_offset < WASM_MODULE_OFFSET_LIMIT &&
          row.table_index < 16777216 && row.callee_function_index < 16777216 && row.resolution < 5 &&
          (row.resolution === 0 || row.callee_function_index === 0) && row.sample_index < 0xffffffff ? row : null;
      }

      // Trap or still-executing follow-up. A clear known bit stores 0, which is
      // not a function index or a module offset. Still-executing has no trap reason.
      function decodeNativeWasmExecutionOutcome(event) {
        if (event?.type !== 'wasm_execution_outcome' || event.protocol_version !== 3 || event.category !== 'vm' ||
          event.payload_size !== 128 || event.payload_encoding !== 'hex' || event.payload_truncated !== false ||
          event.flags !== 0 || event.parent_event_id !== '0' ||
          !['session_id','sequence_number','monotonic_time_ns','frame_id','artifact_id'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
          !['process_id','thread_id'].every(key => isSafeIntegerInRange(event[key], 1, 0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const view = new DataView(bytes.buffer);
        const version = view.getUint16(0, true);
        const context = nativeInvocationContext(bytes, version, 1, 28);
        if (version !== 1 || view.getUint16(2, true) !== 128 || context === null ||
          bytes.slice(25, 28).some(byte => byte !== 0) || bytes.slice(36).some(byte => byte !== 0)) return null;
        const row = {kind: bytes[4], reason: bytes[5], bounds: bytes[6], known: bytes[7],
          function_index: view.getUint32(8, true), module_byte_offset: view.getUint32(12, true),
          invocation_id: view.getUint32(16, true), related_sample_index: view.getUint32(20, true),
          related_stream: bytes[24], ...nativeInvocationRow(context)};
        const functionKnown = (row.known & 1) !== 0;
        const offsetKnown = (row.known & 2) !== 0;
        if ((row.known & ~3) !== 0 || row.kind > 1 || row.related_stream > 2 || row.invocation_id === 0) return null;
        if (functionKnown ? row.function_index >= 16777216 : row.function_index !== 0) return null;
        if (offsetKnown ? row.module_byte_offset < 8 || row.module_byte_offset >= WASM_MODULE_OFFSET_LIMIT : row.module_byte_offset !== 0) return null;
        if (row.kind === 1 ? row.reason !== 0 || row.bounds !== 0 : row.reason >= 6) return null;
        if (row.reason === 3 ? row.bounds >= 7 : row.bounds !== 0) return null;
        if ((row.related_sample_index === 0xffffffff) !== (row.related_stream === 0)) return null;
        return row;
      }
      // Native JavaScript dispatch, protocol/native-js-dispatch-v1.md: a
      // renderer record with full identity and no artifact, navigation,
      // request or parent event, and the 128-byte payload table rule by rule.
      function decodeNativeJsObservation(event) {
        if (event?.type !== 'js_dispatch_observation' || event.protocol_version !== 3 || event.category !== 'vm' ||
          event.payload_size !== 128 || event.payload_encoding !== 'hex' || event.payload_truncated !== false ||
          event.flags !== 0 || ['artifact_id', 'navigation_id', 'parent_event_id', 'request_id'].some(key => event[key] !== '0') ||
          !['session_id','sequence_number','monotonic_time_ns','frame_id'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
          !['process_id','thread_id'].every(key => isSafeIntegerInRange(event[key], 1, 0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const view = new DataView(bytes.buffer);
        const u32 = at => view.getUint32(at, true);
        const [shape, kind, slot, flags] = [bytes[4], bytes[5], bytes[6], bytes[7]];
        // Version 4 added the realm at 88 and its owner at 80, both zero before.
        // Version 3 added shapes 3 (indexed read) and 4 (if ladder). Versions 2
        // and later have a u32 site ordinal at 44 and any one-byte slot. Version
        // 1, from earlier builds, had 8 slots and u16 indexes below 64 and 256.
        const version = view.getUint16(0, true);
        const row = {shape, kind, slot, flags, script: u32(8), anchor: u32(12), length: u32(16), selector: u32(20),
          handler_script: u32(24), handler_start: u32(28), handler_end: u32(32), activation: u32(36), parent: u32(40),
          site_sample: version === 1 ? view.getUint16(44, true) : u32(44),
          sample: version === 1 ? view.getUint16(46, true) : null,
          realm: version < 4 ? 1 : bytes[88], owner: view.getBigUint64(80, true)};
        const handler = (flags & 8) !== 0;
        // A dedicated worker names its creator, a worklet may, no other does.
        if ((version < 4 && bytes[88] !== 0) || row.realm < 1 || row.realm > 6 ||
          (![5, 6].includes(row.realm) && (row.realm === 2) !== (row.owner !== 0n))) return null;
        if (![1, 2, 3, 4].includes(version) || view.getUint16(2, true) !== 128 || bytes.slice(89).some(byte => byte !== 0) ||
          (version === 1 && (slot > 7 || row.site_sample >= 64 || row.sample >= 256)) ||
          shape < 1 || shape > (version >= 3 ? 4 : 2) || kind < 1 || kind > 9 || (flags & ~0x0f) !== 0 || row.script === 0 ||
          row.length === 0 || row.anchor >= row.length || row.activation === 0 ||
          (kind === 7 && row.selector > 1) || (kind !== 1 && kind !== 7 && row.selector !== 0) ||
          (handler ? ![2, 3].includes(shape) || row.handler_script === 0 || row.handler_start >= row.handler_end
            : row.handler_script !== 0 || row.handler_start !== 0 || row.handler_end !== 0) ||
          (row.parent !== 0 && (row.parent >= row.activation || (flags & 6) !== 0))) return null;
        return row;
      }

      // Native JavaScript invocation records, protocol/native-js-invocation-v1.md:
      // the same rules as the C++, Python, Rust and Swift readers. A row keeps
      // kinds, IDs and lengths; digests are only marked as retained.
      function decodeNativeJsInvocation(event) {
        if (!['js_invocation_start', 'js_invocation_settle', 'js_invocation_request'].includes(event?.type) ||
          event.protocol_version !== 3 || event.category !== 'vm' || event.payload_size !== 128 ||
          event.payload_encoding !== 'hex' || event.payload_truncated !== false || event.flags !== 0 ||
          ['artifact_id', 'navigation_id', 'parent_event_id'].some(key => event[key] !== '0') ||
          !['session_id', 'sequence_number', 'monotonic_time_ns'].every(key => isCanonicalInteger(event[key], 1n, uint64Max)) ||
          !isCanonicalInteger(event.frame_id, 0n, uint64Max) || !isCanonicalInteger(event.request_id, 0n, uint64Max) ||
          !['process_id', 'thread_id'].every(key => isSafeIntegerInRange(event[key], 1, 0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), byte => Number.parseInt(byte, 16));
        const view = new DataView(bytes.buffer);
        const u16 = at => view.getUint16(at, true);
        const u32 = at => view.getUint32(at, true);
        const u64 = at => view.getBigUint64(at, true);
        // Version 2 records every call of every site: byte 4 is zero and the
        // u32 slot follows the payload (start 112, settle 72), with u32
        // ordinals. Version 1, from earlier builds, had 8 one-byte slots and
        // sampled indexes.
        const v1 = u16(0) === 1;
        const siteSlot = wide => v1 ? (bytes[4] < 8 ? [bytes[4], wide] : null)
          : bytes[4] === 0 ? [u32(wide), wide + 4] : null;
        if (![1, 2].includes(u16(0)) || u16(2) !== 128) return null;
        if (event.type === 'js_invocation_request') {
          const [state, id] = [bytes[4], u32(8)];
          return event.request_id !== '0' && BigInt(event.request_id) <= 0xffffffffn && [2, 3].includes(state) &&
            (state === 2) === (id !== 0) && (!v1 || (u16(12) < 256 && u16(14) === 0)) &&
            bytes.slice(5, 8).every(byte => byte === 0) && bytes.slice(16).every(byte => byte === 0)
            ? {state: state === 2 ? 'inside' : 'unknown', invocation_id: id} : null;
        }
        if (event.frame_id === '0' || event.request_id !== '0') return null;
        const validKind = (kind, low) => kind >= 1 && kind <= 14 && (kind === 1 || (kind === 7 ? low <= 1 : low === 0));
        if (event.type === 'js_invocation_start') {
          const named = siteSlot(112);
          if (!named) return null;
          const [[slot, reserved], flags, argc, id, parent] = [named, bytes[5], u16(6), u32(20), u32(24)];
          if ((v1 && (u16(28) >= 64 || u16(30) >= 256)) || (flags & ~0x03) !== 0 || u32(8) === 0 ||
            u32(16) === 0 || u32(12) >= u32(16) || id === 0 || u64(104) === 0n || bytes.slice(reserved).some(byte => byte !== 0) ||
            (parent !== 0 && (parent >= id || (flags & 1) !== 0)) || ((flags & 2) !== 0) !== (argc > 8)) return null;
          const kinds = [];
          for (let index = 0; index < 8; index += 1) {
            const [kind, low] = [bytes[32 + index], u32(40 + 4 * index)];
            if (index < argc ? !validKind(kind, low) : kind !== 0 || low !== 0) return null;
            if (index < argc) kinds.push(kind);
          }
          return {slot, invocation_id: id, parent_invocation_id: parent, parent_unknown: (flags & 1) !== 0,
            argument_count: argc, argument_kinds: kinds};
        }
        const named = siteSlot(72);
        if (!named) return null;
        const [[slot, reserved], outcome, via, kind] = [named, bytes[5], bytes[6], bytes[7]];
        const [length, state, encoding, flags, byteLength, rolling] =
          [u32(12), bytes[16], bytes[17], bytes[18], u32(20), u64(24)];
        const [fulfilled, rejected] = [outcome === 1, outcome === 2];
        const [string, raw] = [kind === 3, kind === 12 || kind === 13];
        if (!(fulfilled || rejected) || kind < 1 || kind > 14 || u32(8) === 0 || u64(64) === 0n ||
          bytes[19] !== 0 || (flags & ~1) !== 0 || bytes.slice(reserved).some(byte => byte !== 0) ||
          !((via === 1 && fulfilled) || (via === 2 && rejected) || via === 3) ||
          (length !== 0 && !(string || raw || kind === 11))) return null;
        if (state === 1) {
          if (!fulfilled || byteLength > 1048576 || !((string && encoding === 1) || (raw && encoding === 2)) ||
            (!string && (flags & 1) !== 0) || (string && byteLength < length) || (raw && byteLength !== length) ||
            (byteLength === 0 && rolling !== 0n)) return null;
        } else if (encoding !== 0 || byteLength !== 0 || rolling !== 0n || flags !== 0 ||
          bytes.slice(32, 64).some(byte => byte !== 0) ||
          !(state === 0 || (state === 2 && !(fulfilled && (string || raw))) ||
            (state === 3 && fulfilled && (string || raw)) || (state === 4 && fulfilled && raw))) return null;
        return {slot, invocation_id: u32(8), outcome: fulfilled ? 'fulfilled' : 'rejected',
          via: ['', 'sync_return', 'sync_throw', 'promise'][via], value_kind: kind, value_length: length,
          digest: ['not_requested', 'present', 'not_digestible', 'too_large', 'unavailable'][state]};
      }

      function decodeNativeGuestRecord(event) {
        if (!['wasm_guest_dispatch','wasm_guest_invocation'].includes(event?.type) || event.protocol_version !== 3 ||
          event.category !== 'vm' || event.flags !== 0 || event.payload_size !== 128 || event.payload_encoding !== 'hex' ||
          event.payload_truncated !== false || Object.hasOwn(event,'dispatch_provenance') ||
          !['session_id','sequence_number','monotonic_time_ns','frame_id','artifact_id'].every(k => isCanonicalInteger(event[k],1n,uint64Max)) ||
          !['process_id','thread_id'].every(k => isSafeIntegerInRange(event[k],1,0xffffffff)) ||
          typeof event.payload !== 'string' || !/^[0-9a-f]{256}$/i.test(event.payload)) return null;
        const bytes = Uint8Array.from(event.payload.match(/../g), b => parseInt(b,16));
        const view = new DataView(bytes.buffer);
        const u64 = n => view.getBigUint64(n,true);
        const version = view.getUint16(0,true);
        if (!(version === 1 || (version >= 2 && version <= 4 && event.type === 'wasm_guest_invocation')) ||
          view.getUint16(2,true) !== 128 || view.getUint32(4,true) >= 16777216) return null;
        if (event.type === 'wasm_guest_invocation') {
          // Version 2 names the exact parent dispatch at bytes 72..80, version 3
          // the adapter site (at most 8) at bytes 80..84 and version 4 the
          // JavaScript invocation context at bytes 84..92; earlier versions reserved them.
          const parentDispatch = u64(72);
          const site = view.getUint32(80,true);
          const context = nativeInvocationContext(bytes, version, 4, 84);
          return event.parent_event_id === '0' && u64(8) > 0n && u64(16) > 0n && u64(24) > 0n &&
            u64(24) !== BigInt(event.artifact_id) && u64(64) !== u64(16) &&
            (parentDispatch === 0n || (version >= 2 && u64(64) > 0n && parentDispatch < BigInt(event.sequence_number))) &&
            (version >= 3 || site === 0) && site < 8 && context !== null &&
            bytes.slice(32,64).some(b => b !== 0) && bytes.slice(92).every(b => b === 0) ? nativeInvocationRow(context) : null;
        }
        const length = view.getUint32(72,true);
        return isCanonicalInteger(event.parent_event_id,1n,uint64Max) && BigInt(event.parent_event_id) < BigInt(event.sequence_number) &&
          view.getUint32(8,true) >= 8 && view.getUint32(8,true) < WASM_MODULE_OFFSET_LIMIT && view.getUint32(16,true) < 16777216 &&
          view.getUint32(20,true) < WASM_GUEST_SAMPLE_INDEX_LIMIT && u64(24) > 0n && u64(32) > 0n &&
          u64(56) > 0n && u64(56) !== BigInt(event.artifact_id) && length > 0 && length <= 65536 &&
          u64(40) < BigInt(length) && u64(64) + BigInt(length) <= uint64Max && bytes.slice(96).some(b => b !== 0) ? {} : null;
      }
