// The four WebSocket records of protocol/native-websocket-v1.md, decoded and
// checked. Shared with the C++ core and the Python evidence validator through
// tools/check-websocket-wire.mjs. The messages themselves are in the
// connection's log artifacts, which the backend reads. No DOM or network access.

      const webSocketRecordTypes = new Set(['websocket_recorder', 'websocket_opened', 'websocket_messages',
        'websocket_closed']);
      const webSocketClosers = [null, 'page', 'server', 'network', 'page_gone', 'browser', 'still_open'];
      const webSocketSegmentStates = new Map([[1, 'captured'], [2, 'captured_cut'],
        [10, 'not_captured_artifact_unavailable'], [11, 'not_captured_transfer_refused'],
        [13, 'not_captured_disk_reserve']]);
      // The most messages or bytes a record can count; a larger number is damage.
      const webSocketMostCounted = 1n << 53n;
      const webSocketStatusValid = status => status === 0 || (status >= 100 && status <= 999);

      function decodeWebSocketRecord(event) {
        if (event?.type === 'websocket_recorder') return decodeWebSocketRecorder(event);
        if (!webSocketRecordTypes.has(event?.type) || !isRequestChildEnvelope(event, event.type) ||
            !isCanonicalInteger(event.request_id, 1n, uint64Max) || !isCanonicalInteger(event.artifact_id, 0n, uint64Max) ||
            (event.type !== 'websocket_messages' && event.artifact_id !== '0')) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer);
        if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== 128) return null;
        const decode = {websocket_opened: decodeWebSocketOpened, websocket_messages: decodeWebSocketMessages,
          websocket_closed: decodeWebSocketClosed}[event.type];
        return decode(bytes, view, event);
      }

      function decodeWebSocketRecorder(event) {
        const zero = ['navigation_id', 'frame_id', 'artifact_id', 'parent_event_id', 'request_id',
          'encoded_data_length', 'decoded_body_length'];
        if (event.protocol_version !== 3 || event.category !== 'network' || event.flags !== 0 ||
            event.payload_size !== 80 || typeof event.payload !== 'string' || !/^[0-9a-f]{160}$/i.test(event.payload) ||
            zero.some(key => event[key] !== '0') ||
            ['browser_context_id_high', 'browser_context_id_low'].some(key => (event[key] ?? '0') !== '0') ||
            ['tab_id', 'status_code', 'error_code', 'resource_type', 'initiator_request_id', 'initiator_process_id']
              .some(key => event[key] !== 0) ||
            ['session_id', 'sequence_number'].some(key => !isCanonicalInteger(event[key], 1n, uint64Max)) ||
            !(event.process_id > 0)) return null;
        const bytes = bytesFromHex(event.payload);
        const view = new DataView(bytes.buffer);
        const [connections, opened, stillOpen, sent, received, lost, segments, lostSegments] =
          Array.from({length: 8}, (_, index) => view.getBigUint64(8 + 8 * index, true));
        const started = bytes[4] === 1;
        if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== 80 || ![1, 2].includes(bytes[4]) ||
            (bytes[5] & ~7) !== 0 || bytes[6] || bytes[7] || bytes.slice(started ? 8 : 72).some(byte => byte !== 0) ||
            opened > connections || stillOpen > connections || lostSegments > segments || lost > sent + received) return null;
        return {state: started ? 'started' : 'ended', content: (bytes[5] & 1) !== 0, logs: (bytes[5] & 2) !== 0,
          countsOthers: (bytes[5] & 4) !== 0, connections, opened, stillOpen, sent, received, lost, segments, lostSegments};
      }

      function decodeWebSocketOpened(bytes, view) {
        const flags = bytes[4];
        const [status, requested, selected, length] = [6, 8, 10, 12].map(offset => view.getUint16(offset, true));
        const text = String.fromCharCode(...bytes.slice(16, 16 + Math.min(length, 112)));
        if ((flags & ~15) !== 0 || bytes[5] || bytes[14] || bytes[15] || !webSocketStatusValid(status) ||
            ((flags & 1) !== 0) !== (selected !== 0) || (selected !== 0 && requested === 0) || length > 112 ||
            ((flags & 2) !== 0 && length !== 112) || !/^[\x20-\x7e]*$/.test(text) ||
            bytes.slice(16 + length).some(byte => byte !== 0) ||
            ((flags & 4) !== 0 && !text.startsWith('permessage-deflate'))) return null;
        return {status, requestedProtocols: requested, selectedProtocolLength: selected, extensions: text,
          extensionsCut: (flags & 2) !== 0, compressed: (flags & 4) !== 0, wireSizes: (flags & 8) !== 0};
      }

      function decodeWebSocketMessages(bytes, view, event) {
        const range = offset => ({first: view.getBigUint64(offset, true), started: view.getUint32(offset + 8, true),
          finished: view.getUint32(offset + 12, true), bytes: view.getBigUint64(offset + 16, true)});
        const rangeValid = ({first, started, finished, bytes: size}) => Math.abs(started - finished) <= 1 &&
          (finished <= started || first !== 0n) && first + BigInt(started) <= webSocketMostCounted &&
          size <= webSocketMostCounted;
        const state = webSocketSegmentStates.get(bytes[4]);
        const stored = bytes[4] === 1 || bytes[4] === 2;
        const [sent, received] = [range(16), range(40)];
        const entries = view.getUint32(12, true);
        const logLength = view.getBigUint64(64, true);
        const digest = bytes.slice(96);
        if (!state || (bytes[5] & ~1) !== 0 || bytes[6] || bytes[7] || bytes.slice(80, 96).some(byte => byte !== 0) ||
            (event.artifact_id !== '0') !== stored || digest.some(byte => byte !== 0) !== stored || entries === 0 ||
            logLength < 32n + 32n * BigInt(entries) || view.getBigUint64(72, true) === 0n ||
            !rangeValid(sent) || !rangeValid(received) ||
            // Each message that starts and each that ends has an entry that says so.
            sent.started + received.started > entries || sent.finished + received.finished > entries) return null;
        return {state, stored, content: (bytes[5] & 1) !== 0, index: view.getUint32(8, true), entries, sent, received,
          logLength, artifactId: event.artifact_id};
      }

      function decodeWebSocketClosed(bytes, view) {
        const closer = webSocketClosers[bytes[4]];
        const [opened, clean, hasCode, reasonInLog, wireComplete] = [1, 2, 4, 8, 16].map(bit => (bytes[5] & bit) !== 0);
        const total = offset => ({messages: view.getBigUint64(offset, true), bytes: view.getBigUint64(offset + 8, true),
          wireBytes: view.getBigUint64(offset + 16, true), lost: view.getBigUint64(offset + 24, true)});
        const [code, status, reasonLength] = [6, 12, 14].map(offset => view.getUint16(offset, true));
        const errorCode = view.getInt32(8, true);
        const [segments, lostSegments] = [16, 20].map(offset => view.getUint32(offset, true));
        const [sent, received] = [total(24), total(56)];
        const stillOpen = closer === 'still_open';
        if (!closer || (bytes[5] & ~31) !== 0 || hasCode !== (code !== 0) || (hasCode && !opened) ||
            (clean && (!opened || stillOpen)) || !webSocketStatusValid(status) || errorCode > 0 ||
            (stillOpen && (errorCode !== 0 || reasonLength !== 0)) || (reasonLength === 0 && reasonInLog) ||
            lostSegments > segments || sent.lost > sent.messages || received.lost > received.messages ||
            [sent, received].some(({messages, bytes: size, wireBytes}) =>
              [messages, size, wireBytes].some(count => count > webSocketMostCounted)) ||
            (!opened && (sent.messages !== 0n || received.messages !== 0n)) ||
            bytes.slice(96).some(byte => byte !== 0)) return null;
        return {closer, opened, clean, code: hasCode ? code : null, reasonInLog, reasonLength, errorCode, status, segments,
          lostSegments, wireComplete, sent, received, controlFrames: view.getBigUint64(88, true)};
      }
