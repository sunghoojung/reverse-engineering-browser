// Traffic rows from native network records: request identity across browser
// and renderer, resource type, target and timing, each row's lifecycle, and
// the child records and watch match joined to it. A part of the evidence
// models; loads after evidence_models.js.

      // The reasons Blink names for a request it refused; a later browser's is 'other'.
      const BLOCKED_REASONS = Object.freeze(['csp', 'mixed_content', 'same_origin_mode', 'no_cors_redirect_mode', 'unsupported_scheme',
        'integrity_policy', 'subresource_filter', 'inspector', 'url_credentials', 'svg_image', 'svg_use_data_url', 'too_many_sockets', 'other']);
      // What a WebSocket's refusal says, which is the reason alone (protocol/native-websocket-v1.md).
      const SOCKET_REFUSALS = Object.freeze({content_security_policy: 'csp', mixed_content: 'mixed_content',
        subresource_filter: 'subresource_filter', too_many_sockets: 'too_many_sockets'});

      // A child record joins its exact parent lifecycle record, never by URL.
      function requestChildOf(details, parent, type) {
        return parent ? details.find(event => event.type === type && event.parent_event_id === parent.sequence_number &&
          event.session_id === parent.session_id && event.process_id === parent.process_id) ?? null : null;
      }

      // The first request_watch_match of a request (protocol/native-debugger-observation-v1.md),
      // as the request index's watch names it. The rule is the backend decoder's
      // debugger_observation beside the record; one the core refuses names no rule.
      function requestWatchMatch(details) {
        const match = details.filter(event => event.type === 'request_watch_match')
          .reduce((first, event) => !first || BigInt(event.sequence_number) < BigInt(first.sequence_number) ? event : first, null);
        if (!match) return null;
        // ruleRead: a decode came with the record (a store read); the polling
        // window carries none, so its rule is then not read here, not absent.
        const decoded = match.debugger_observation?.status === 'decoded' ? match.debugger_observation.detail : null;
        return {sessionId: match.session_id, processId: match.process_id, sequenceNumber: match.sequence_number, frameId: match.frame_id,
          rule: Number.isInteger(decoded?.rule) ? decoded.rule : null,
          methodMatched: typeof decoded?.method_matched === 'boolean' ? decoded.method_matched : null,
          ruleRead: match.debugger_observation !== undefined};
      }

      // The row's transferred and resource bytes, as far as they are known. A
      // request stopped after its response began ends with both lengths zero
      // whatever had arrived: nothing then says what the network carried, and
      // only the response's body record how much was decoded. An answer Shields
      // made itself is no such response, and a WebSocket's end names what it
      // received however it ended. The request index's `sizes` is the same
      // rule (tools/check-request-index.mjs).
      function requestSizes(row) {
        const {transferSize, resourceSize, responseBody: body} = row;
        // The browser reports zeros for a body it blocked (net::ERR_BLOCKED_BY_ORB is -32), whatever the server sent.
        if (body?.state === 'blocked_by_orb' || (row.failed && !row.responseStarted && row.errorCode === -32)) return {transferSize: null, resourceSize: null};
        if (!(row.failed || row.interrupted) || !row.responseStarted || row.shields || row.type === 'socket' || transferSize !== 0 || resourceSize !== 0) {
          return {transferSize, resourceSize};
        }
        // A refused body of no length may not have been counted. A cache or a
        // service worker answers without the network.
        const counted = body && !body.malformed && (body.bodyLength !== '0' || !body.state.startsWith('not_captured'));
        return {transferSize: row.fromCache || row.fromServiceWorker ? 0 : null, resourceSize: counted ? Number(body.bodyLength) : null};
      }

      // Whether a navigation to this type is saved to disk and leaves its tab on
      // the page it was on, as `saved_type` of the request index's view.rs: Chromium
      // shows these application/ types and +json, and saves these text/ types.
      const shownApplication = new Set(['atom+xml', 'ecmascript', 'javascript', 'json', 'ogg', 'pdf', 'rss+xml', 'vnd.apple.mpegurl',
        'x-ecmascript', 'x-javascript', 'x-mpegurl', 'xhtml+xml', 'xml']);
      const savedText = new Set(['calendar', 'comma-separated-values', 'csv', 'directory', 'ldif', 'ofx', 'qif', 'rtf', 'tab-separated-values',
        'tsv', 'vcalendar', 'vcard', 'vnd.sun.j2me.app-descriptor', 'x-calendar', 'x-csv', 'x-ms-contact', 'x-ms-iqy', 'x-ms-odc', 'x-ms-rqy',
        'x-qif', 'x-vcalendar', 'x-vcard', 'x-vcf']);
      function savedType(mime) {
        const at = String(mime ?? '').indexOf('/');
        if (at < 0) return false;
        const kind = mime.slice(0, at), name = mime.slice(at + 1);
        if (kind === 'text') return savedText.has(name);
        if (kind === 'application') return !name.endsWith('+json') && !shownApplication.has(name);
        return !['image', 'audio', 'video', 'multipart', 'message'].includes(kind);
      }

      // Whether a navigation put a page in its tab, as `main_frame` of the
      // request index's view.rs. An answer without a page (204, 205) and a
      // navigation stopped (net::ERR_ABORTED) before any answer, or at a
      // redirect, leave the tab on the page it was on, as a download does.
      function shownPage(row) {
        const code = row.workerAnswer?.code > 0 ? row.workerAnswer.code : row.code;
        return code !== 204 && code !== 205 && ((code !== 0 && !row.unfollowedRedirect) || row.errorCode !== -3) && !savedType(row.mimeType);
      }

      // A chain of redirects that stopped at a hop: nothing asked for where its
      // last answer redirected to, so the row is the request that got that
      // answer (protocol/native-network-v3.md, "Redirects that are not
      // followed"). The request index's redirects.rs is the same rule.
      const REDIRECT_NOT_FOLLOWED = '; redirect_not_followed';
      const hopOf = row => ({path: row?.path ?? 'Unidentified network event', method: row?.method ?? 'EVENT', targetKind: row?.targetKind ?? 'unknown',
        hostOnly: row?.hostOnly ?? false, schemeOnly: row?.schemeOnly ?? false, targetEvent: row?.targetEvent ?? null});

      function settleRedirect(row) {
        row.unfollowedRedirect = null;
        const answer = row.workerAnswer;
        if (answer ? !answer.redirected : row.responseStarted) return;
        let code = row.code, target = null;
        // The end of a request a service worker redirected names no target.
        if (answer) code = answer.code;
        else if (row.refusedTarget) {
          const hop = {...row.refusedTarget};
          composeTarget(hop, row.details);
          target = {path: hop.path, urlTruncated: Boolean(hop.urlTruncated)};
        } else {
          // One the network service refused itself is only an answer it reported.
          const start = row.events.filter(event => event.type === 'request_started').at(-1);
          const reported = row.headerBlocks.filter(block => block.kind === 'response' && block.source === 'network' &&
            block.statusCode >= 300 && block.statusCode < 400 && block.statusCode !== 304 &&
            (!start || BigInt(block.sequenceNumber) > BigInt(start.sequence_number))).at(-1);
          if (!row.failed || !reported || reported.hop !== row.redirects) return;
          code = reported.statusCode;
        }
        row.unfollowedRedirect = target ?? {path: null, urlTruncated: false};
        // The browser ends one it does not follow with ERR_ABORTED, or a keepalive one with ERR_FAILED.
        const left = row.errorCode === -3 || (row.errorCode === -2 && target !== null);
        Object.assign(row, {status: code, failed: row.failed && !left, interrupted: false});
      }

      // What a service worker answered a page's request with, which is what the
      // page received, whatever a network attempt that raced it also got
      // (protocol/native-network-v3.md).
      function fromWorker(event) {
        return event.type === 'response_started' && event.protocol_version >= 2 && (event.flags & 4) !== 0 && !browserContextToken(event);
      }

      function attachRequestDetails(requests, events, browserRequestKeys) {
        const byId = new Map(requests.map(request => [request.id, request]));
        for (const event of events) {
          if (event.category !== 'network' || !networkRequestDetailTypes.has(event.type)) continue;
          // A child whose lifecycle record left the retained window stays
          // unattached, and the record that made its row is there already.
          const request = byId.get(requestIdentity(event, browserRequestKeys));
          if (request && request.events[0] !== event) request.details.push(event);
        }
        for (const request of requests) {
          const start = request.events.find(event => event.type === 'request_started') ?? null;
          const bodyEvent = requestChildOf(request.details, start, 'request_body');
          request.body = bodyEvent ? decodeRequestBodyRecord(bodyEvent) ?? {malformed: true} : null;
          // The final response's newest body record: a later end supersedes partial snapshots.
          const newest = (latest, event) => !latest || BigInt(event.sequence_number) > BigInt(latest.sequence_number) ? event : latest;
          const responses = request.events.filter(event => event.type === 'response_started');
          const response = responses.filter(fromWorker).reduce(newest, null) ?? responses.reduce(newest, null);
          request.responseStarted = response ? {sequenceNumber: response.sequence_number, sessionId: response.session_id,
            processId: response.process_id, monotonicTimeNs: response.monotonic_time_ns} : null;
          request.redirected = request.events.some(event => event.type === 'request_redirected');
          const responseBody = response ? request.details.filter(event => event.type === 'response_body' &&
            event.parent_event_id === response.sequence_number && event.session_id === response.session_id &&
            event.process_id === response.process_id).reduce(newest, null) : null;
          request.responseBody = responseBody ? decodeResponseBodyRecord(responseBody) ?? {malformed: true} : null;
          // A refusal, or any newest record without bytes, does not hide the
          // snapshots of the same response, newest first: Traffic shows the
          // newest one the receiver did not refuse.
          const snapshots = response && request.responseBody && (request.responseBody.malformed || request.responseBody.artifactId === '0')
            ? request.details.filter(event => event.type === 'response_body' && event.parent_event_id === response.sequence_number &&
              event.session_id === response.session_id && event.process_id === response.process_id)
              .map(event => decodeResponseBodyRecord(event)).filter(item => item?.state === 'partial' && item.capturedLength !== '0')
              .sort((left, right) => BigInt(right.sequenceNumber) > BigInt(left.sequenceNumber) ? 1 : BigInt(right.sequenceNumber) < BigInt(left.sequenceNumber) ? -1 : 0)
            : [];
          request.responseBodyEarlier = snapshots[0] ?? null;
          request.responseBodySnapshots = snapshots;
          request.redirectedBody = request.events.some(event => event.type === 'request_redirected' &&
            requestChildOf(request.details, event, 'response_body'));
          // Header blocks join an exact lifecycle parent of this request.
          const parents = new Set(request.events.map(event => `${event.session_id}:${event.process_id}:${event.sequence_number}`));
          request.headerBlocks = request.details
            .filter(event => (event.type === 'request_headers' || event.type === 'response_headers') &&
              parents.has(`${event.session_id}:${event.process_id}:${event.parent_event_id}`))
            .map(event => decodeHeaderBlockRecord(event) ?? {malformed: true, kind: event.type === 'response_headers' ? 'response' : 'request',
              sequenceNumber: event.sequence_number});
          request.cookieLists = request.details
            .filter(event => event.type === 'cookie_list' &&
              parents.has(`${event.session_id}:${event.process_id}:${event.parent_event_id}`))
            .map(event => decodeCookieListRecord(event) ?? {malformed: true, sequenceNumber: event.sequence_number});
          composeTarget(request, request.details);
          settleRedirect(request);
        }
      }

      // Adds what the `request_target` child of a row's or a hop's lifecycle
      // record names to the host that record names.
      function composeTarget(request, details) {
        const targetEvent = requestChildOf(details, request.targetEvent, 'request_target');
        const target = targetEvent ? decodeRequestTargetRecord(targetEvent) : null;
        request.targetMalformed = Boolean(targetEvent) && !target;
        if (!target || request.targetKind !== 'host') return;
        if (request.schemeOnly) {
          request.host = request.path;
          request.target = target.target;
          request.urlTruncated = target.truncated;
          request.targetLength = target.targetLength;
          request.path = `${request.path}${target.target}`;
          request.targetKind = 'url';
          request.hostOnly = false;
          return;
        }
        const host = request.path;
        // Rows show these exact captured bytes; the composed URL is for copying.
        request.host = target.port ? `${host}:${target.port}` : host;
        request.target = target.target;
        request.urlTruncated = target.truncated;
        request.targetLength = target.targetLength;
        request.fullTarget = target.truncated ? target : null;
        request.path = target.scheme
          ? `${target.scheme}://${host}${target.port ? `:${target.port}` : ''}${target.target}`
          : `${host}${target.target}`;
        request.targetKind = target.scheme ? 'url' : 'path';
        request.hostOnly = false;
      }

      function legacyBrowserRequestKey(event) {
        const session = integerText(event, 'session_id');
        const requestId = integerText(event, 'request_id');
        if (requestId === '0') return null;
        // A reuse's initiator fields name its source row, not a loader of its own.
        return event.initiator_process_id > 0 && event.type !== 'memory_cache_reuse'
          ? `S${session}:R${event.initiator_process_id}:B${requestId}`
          : `S${session}:P${event.process_id}:F${integerText(event, 'frame_id')}:B${requestId}`;
      }

      function browserRequestKey(event) {
        const session = integerText(event, 'session_id');
        const requestId = integerText(event, 'request_id');
        if (requestId === '0') return null;
        const context = browserContextToken(event);
        return context
          ? `S${session}:P${event.process_id}:C${context}:B${requestId}`
          : legacyBrowserRequestKey(event);
      }

      function rendererRequestIdentity(event) {
        return `S${integerText(event, 'session_id')}:R${event.process_id}:${integerText(event, 'request_id')}`;
      }

      function correlatedRendererIdentity(event) {
        return `S${integerText(event, 'session_id')}:R${event.initiator_process_id}:${event.initiator_request_id}`;
      }

      function buildBrowserRequestKeys(events) {
        const keys = new Map();
        for (const event of events) {
          if (event.protocol_version < 2 || integerText(event, 'request_id') === '0') continue;
          if (event.type === 'request_initiated' || event.type === 'memory_cache_reuse') {
            const fallbackKey = legacyBrowserRequestKey(event);
            if (fallbackKey) keys.set(fallbackKey, rendererRequestIdentity(event));
            continue;
          }
          if (event.initiator_process_id === 0) continue;
          const identity = correlatedRendererIdentity(event);
          const primaryKey = browserRequestKey(event);
          const fallbackKey = legacyBrowserRequestKey(event);
          if (primaryKey && !keys.has(primaryKey)) keys.set(primaryKey, identity);
          if (fallbackKey && !keys.has(fallbackKey)) keys.set(fallbackKey, identity);
        }
        return keys;
      }

      // The renderer's end of a request a service worker handled. The browser's
      // record of the worker's answer names that request, so the two are one row
      // even when the renderer's start was dropped.
      function serviceWorkerEnd(event) {
        return event.protocol_version >= 2 && ['request_completed', 'request_failed'].includes(event.type) &&
          (event.flags & 4) !== 0 && event.initiator_process_id === 0 && !browserContextToken(event) &&
          integerText(event, 'request_id') !== '0';
      }

      function requestIdentity(event, browserRequestKeys) {
        const session = integerText(event, 'session_id');
        if (event.protocol_version === 1) {
          return `S${session}:P${event.process_id}:E${integerText(event, 'sequence_number')}`;
        }

        const requestId = integerText(event, 'request_id');
        if (['request_initiated', 'request_initiator_stack', 'memory_cache_reuse'].includes(event.type) || serviceWorkerEnd(event)) {
          return rendererRequestIdentity(event);
        }
        const hasInitiator = event.initiator_process_id > 0;
        const correlatedId = hasInitiator
          ? correlatedRendererIdentity(event)
          : requestId !== '0' && browserContextToken(event)
            ? browserRequestKey(event)
            : requestId !== '0'
              ? legacyBrowserRequestKey(event)
            : `S${session}:P${event.process_id}:E${integerText(event, 'sequence_number')}`;
        const requestKey = browserRequestKey(event);
        return requestKey ? browserRequestKeys.get(requestKey) ?? correlatedId : correlatedId;
      }

      // A resource type that says only "other" is classed by its response MIME type.
      function mimeTypeFilter(mime) {
        if (mime === 'text/css') return 'css';
        if (['text/javascript', 'application/javascript', 'application/x-javascript', 'text/ecmascript',
          'application/ecmascript'].includes(mime)) return 'js';
        if (mime === 'text/html' || mime === 'application/xhtml+xml') return 'doc';
        if (mime.startsWith('image/')) return 'img';
        if (mime.startsWith('font/') || mime.startsWith('application/font-') || mime.startsWith('application/x-font-') ||
          mime === 'application/vnd.ms-fontobject') return 'font';
        if (mime.startsWith('audio/') || mime.startsWith('video/')) return 'media';
        return 'other';
      }

      // A WebSocket (protocol/native-websocket-v1.md): the browser's start names
      // its loader kind, and one the page's own security refused has only the
      // renderer's records, whose scheme says it. One whose start was lost has
      // those only a connection has. The request index's fold.rs is the same rule.
      function connectionRecord(event) {
        return ['websocket_opened', 'websocket_messages', 'websocket_closed'].includes(event.type) && decodeWebSocketRecord(event) !== null;
      }

      function webSocketRow(event, previous) {
        if (connectionRecord(event)) return true;
        if (event.type === 'request_started') return event.loader_kind === 12;
        return ['request_initiated', 'request_failed'].includes(event.type) && event.initiator_process_id === 0 &&
          [3, 4].includes(event.scheme_class) && !previous?.events.some(item => item.type === 'request_started');
      }

      function resourceTypeFilter(event, previous, payload, response) {
        if (event.type === 'memory_cache_reuse') {
          return chromiumNames.memory_cache_type_classes[decodeMemoryCacheReuse(event)?.resourceType] ?? 'other';
        }
        if (previous?.type === 'socket' || webSocketRow(event, previous)) return 'socket';
        if (/^application\/wasm(?:;|$)/i.test(payload)) return 'wasm';
        if (event.protocol_version >= 2 && event.type === 'request_started') {
          return chromiumNames.resource_type_classes[event.resource_type] ?? 'other';
        }
        const type = previous?.type ?? 'other';
        return type === 'other' && response?.mimeType ? mimeTypeFilter(response.mimeType) : type;
      }

      // response_started carries "mime; protocol=alpn", or "synthetic_shields; mime"
      // for a Shields-synthesized response (the browser network sink). Chromium names
      // a connection that negotiated no protocol, such as plain HTTP, "unknown".
      function responseMetadata(payload) {
        const synthetic = payload.startsWith('synthetic_shields; ');
        const text = synthetic ? payload.slice(19) : payload;
        const at = synthetic ? -1 : text.indexOf('; protocol=');
        const essence = (at < 0 ? text : text.slice(0, at)).split(';')[0].trim();
        const protocol = at < 0 ? '' : text.slice(at + 11).trim();
        return {mimeType: /^[a-z0-9!#$%&'*+.^_`|~-]+\/[a-z0-9!#$%&'*+.^_`|~-]+$/i.test(essence) ? essence.toLowerCase() : null,
          protocol: protocol !== 'unknown' && /^[\x21-\x7e]{1,32}$/.test(protocol) ? protocol : null};
      }

      function nonNegativeLength(event, field) {
        if (!isCanonicalInteger(event[field], int64Min, int64Max, true)) return null;
        const value = BigInt(event[field]);
        return value >= 0n ? Number(value) : null;
      }

      function networkTargetFromPayload(payload, eventType) {
        const source = payload.trim();
        if (!source) return null;
        const methodTarget = source.match(/^([A-Z][A-Z0-9!#$%&'*+.^_`|~-]{0,31})\s+(\S+)$/);
        if (['request_initiated', 'request_started', 'request_redirected'].includes(eventType) && methodTarget) {
          return {method: methodTarget[1], value: methodTarget[2], kind: 'host'};
        }
        // Network payloads intentionally retain only a destination host. A
        // terminal event can arrive without its request-start event, so keep
        // a host-only target when it is independently recognizable. Avoid
        // treating status labels such as "completed" as destinations.
        const host = source.match(/^(?:localhost|(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}|(?:\d{1,3}\.){3}\d{1,3})(?::\d{1,5})?$/)?.[0];
        return host ? {method: null, value: host, kind: 'host'} : null;
      }

      // Hostless URLs (data:, blob:) and schemes other than the web's name their
      // scheme, so a row never reads as a bare host of the web. The payload says
      // it itself where the record has no class for it: `myapp:`, `ftp://host`.
      function scopedNetworkTarget(target, payload, event) {
        // A redirect has no class. An earlier browser named neither the scheme
        // nor the host of a target that has no host.
        const redirect = event.type === 'request_redirected';
        const start = event.scheme_class > 4 && ['request_initiated', 'request_started'].includes(event.type);
        const scheme = redirect ? 'unknown' : start ? requestSchemeClassNames.get(event.scheme_class) : null;
        if (!scheme) return target;
        if (target?.kind === 'host' && target.method) {
          const schemeOnly = target.value.endsWith(':') && !target.value.includes('://');
          return schemeOnly ? {...target, schemeOnly}
            : redirect || target.value.includes('://') ? target : {...target, value: `${scheme}://${target.value}`};
        }
        const method = target ? null : payload.match(/^([A-Z][A-Z0-9!#$%&'*+.^_`|~-]{0,31}) $/)?.[1];
        return method ? {method, value: `${scheme}:`, kind: 'host', schemeOnly: true} : target;
      }

      // A reuse names its host, or its scheme for a URL with no web host. Blink
      // keeps only GET resources in the memory cache, and preloads and static
      // data are GET too.
      function memoryCacheTarget(event) {
        const reuse = decodeMemoryCacheReuse(event);
        const scheme = requestSchemeClassNames.get(event.scheme_class);
        if (!reuse || !scheme) return null;
        if (event.scheme_class <= 4) return {method: 'GET', value: reuse.host, kind: 'host'};
        return reuse.host ? {method: 'GET', value: `${scheme}://${reuse.host}`, kind: 'host'}
          : {method: 'GET', value: `${scheme}:`, kind: 'host', schemeOnly: true};
      }

      function requestsFromEvents(events, origin = 'live') {
        const requests = new Map();
        const lifecycleEvents = events.filter(event => event.category === 'network' && networkLifecycleTypes.has(event.type));
        const browserRequestKeys = buildBrowserRequestKeys(lifecycleEvents);
        // What a WebSocket says of itself makes its row when its start was lost.
        const rowEvents = events.filter(event => event.category === 'network' && (networkLifecycleTypes.has(event.type) || connectionRecord(event)));
        rowEvents.forEach(event => {
          const id = requestIdentity(event, browserRequestKeys);
          let previous = requests.get(id);
          if (previous && !networkLifecycleTypes.has(event.type)) { previous.type = 'socket'; return; }
          const ending = event.type === 'request_failed' ? decodePayload(event) : '';
          const notFollowed = ending.endsWith(REDIRECT_NOT_FOLLOWED);
          const payload = notFollowed ? ending.slice(0, -REDIRECT_NOT_FOLLOWED.length) : ending || decodePayload(event);
          // A loader that starts after another handed over its redirect goes on with it.
          if (previous && event.type === 'request_started') previous = {...previous, ...previous.refusedTarget, refusedTarget: null, redirectedFrom: null, redirects: 0};
          const target = event.type === 'memory_cache_reuse' ? memoryCacheTarget(event)
            : scopedNetworkTarget(networkTargetFromPayload(payload, event.type), payload, event);
          const timestamp = integerValue(event, 'monotonic_time_ns');
          const firstTimestamp = previous && previous.firstTimestamp < timestamp ? previous.firstTimestamp : timestamp;
          const lastTimestamp = previous && previous.lastTimestamp > timestamp ? previous.lastTimestamp : timestamp;
          const incomingRank = lifecycleRanks.get(event.type) ?? 0;
          const rank = Math.max(previous?.rank ?? 0, incomingRank);
          // These native proxy dispositions end observation, not the underlying
          // network operation (a redirect may continue in a different loader).
          const interruption = event.protocol_version >= 3 && event.type === 'request_failed' &&
            event.error_code === -3 && ['proxy_destroyed', 'redirect_handoff'].includes(payload);
          const interrupted = previous?.interrupted || interruption;
          const failed = previous?.failed || (!interruption && (event.type === 'request_failed' || (event.protocol_version >= 2 && event.error_code !== 0)));
          const numericStatus = event.protocol_version >= 2 ? event.status_code : 0;
          const previousStatusRank = previous?.statusRank ?? 0;
          const hasNewerStatus = numericStatus > 0 && incomingRank >= previousStatusRank;
          const status = failed
            ? 'failed'
            : interrupted
              ? 'incomplete'
            : hasNewerStatus
              ? numericStatus
              : previous?.status ?? 'pending';
          const targetRank = target && incomingRank >= (previous?.targetRank ?? 0)
            ? incomingRank
            : previous?.targetRank ?? 0;
          const updatesTarget = Boolean(target) && targetRank === incomingRank;
          const terminal = rank >= 5;
          const versioned = event.protocol_version >= 2;
          const response = versioned && event.type === 'response_started' ? responseMetadata(payload) : null;
          const workerResponse = Boolean(previous?.workerResponse) || fromWorker(event);
          const shownResponse = fromWorker(event) || !workerResponse ? response : null;
          const ended = versioned && incomingRank === 5;
          // A renderer completion carries the response's cache and service-worker
          // flags, and a service worker's end without a response its own.
          const answered = response !== null || (versioned && ['request_completed', 'request_failed'].includes(event.type));
          // A memory-cache reuse is the renderer's own row; no loader made it.
          const rendererRow = event.type === 'request_initiated' || event.type === 'memory_cache_reuse';
          // A CORS preflight, which the network service sent before the request its parent started.
          const preflightOf = versioned && event.type === 'request_started' && event.loader_kind === 11
            ? `${event.session_id}:${event.process_id}:${event.parent_event_id}` : previous?.preflightOf ?? null;
          // Initiator inputs: 1 renderer record, 2 service-worker start, 4 versioned record.
          const initiatorBits = (previous?.initiatorBits ?? 0) |
            (rendererRow || (versioned && event.initiator_process_id > 0) ? 1 : 0) |
            (versioned && event.type === 'request_started' && (event.flags & 4) !== 0 ? 2 : 0) | (versioned ? 4 : 0);
          const loaderObserved = Boolean(previous?.loaderObserved) || !rendererRow;
          // A renderer completion with from_service_worker is what the page
          // received; the browser's records on such a row are a race network
          // request (protocol/native-network-v3.md).
          const workerAnswer = serviceWorkerEnd(event)
            ? {failed: event.type === 'request_failed', code: numericStatus, errorCode: event.error_code, redirected: notFollowed}
            : previous?.workerAnswer ?? null;
          const shields = versioned && event.type === 'response_started' && payload.startsWith('synthetic_shields; ')
            ? 'replaced'
            : event.protocol_version >= 3 && event.type === 'request_failed' && event.error_code === -20 &&
              payload === 'blocked_by_shields' ? 'blocked' : previous?.shields ?? null;
          // Why Blink refused it before any loader existed (protocol/native-network-v3.md).
          const refused = event.protocol_version >= 3 && event.type === 'request_failed'
            ? SOCKET_REFUSALS[payload] ?? /^blocked_before_network; (.*)$/s.exec(payload)?.[1] : undefined;
          requests.set(id, {
            id,
            shields,
            blockedReason: refused === undefined ? previous?.blockedReason ?? null : BLOCKED_REASONS.includes(refused) ? refused : 'other',
            path: updatesTarget ? target.value : previous?.path ?? 'Unidentified network event',
            method: updatesTarget && target.method ? target.method : previous?.method ?? 'EVENT',
            status,
            time: terminal ? formatMilliseconds(lastTimestamp - firstTimestamp) : 'pending',
            type: resourceTypeFilter(event, previous, payload, response),
            // Its loader was asked for a script (ResourceType 3), whatever the answer says it is.
            scriptRequest: versioned && event.type === 'request_started' ? event.resource_type === 3 : Boolean(previous?.scriptRequest),
            origin: ['live', 'demo'].includes(origin) ? origin : 'live',
            targetKind: updatesTarget ? target.kind : previous?.targetKind ?? 'unknown',
            hostOnly: (updatesTarget ? target.kind : previous?.targetKind) === 'host',
            schemeOnly: updatesTarget ? Boolean(target.schemeOnly) : previous?.schemeOnly ?? false,
            schemeClass: event.scheme_class > 0 ? event.scheme_class : previous?.schemeClass ?? 0,
            browserObserved: Boolean(previous?.browserObserved || browserContextToken(event)),
            start: 8,
            mid: Math.min(80, 18 + rank * 11),
            end: Math.min(94, 30 + rank * 12),
            event: incomingRank >= (previous?.rank ?? 0) ? event : previous.event,
            events: [...(previous?.events ?? []), event],
            details: [],
            targetEvent: updatesTarget ? event : previous?.targetEvent ?? null,
            // The hop its loader is at, the request its newest redirect answered, and where that went once nothing asked for it.
            redirects: (previous?.redirects ?? 0) + (event.type === 'request_redirected' ? 1 : 0),
            redirectedFrom: event.type === 'request_redirected' ? hopOf(previous) : previous?.redirectedFrom ?? null,
            refusedTarget: previous?.refusedTarget ?? null,
            failed,
            interrupted,
            rank,
            statusRank: hasNewerStatus ? incomingRank : previousStatusRank,
            code: hasNewerStatus ? numericStatus : previous?.code ?? 0,
            workerAnswer,
            endLost: false,
            targetRank,
            tabId: event.protocol_version === 3 && event.tab_id > 0
              ? String(event.tab_id) : previous?.tabId ?? '0',
            operation: incomingRank >= (previous?.rank ?? 0) ? event.type : previous.operation,
            firstTimestamp,
            lastTimestamp,
            transferSize: ended ? nonNegativeLength(event, 'encoded_data_length') : previous?.transferSize ?? null,
            resourceSize: ended ? nonNegativeLength(event, 'decoded_body_length') : previous?.resourceSize ?? null,
            fromCache: Boolean(previous?.fromCache) || (answered && (event.flags & 2) !== 0),
            fromServiceWorker: Boolean(previous?.fromServiceWorker) || (answered && (event.flags & 4) !== 0),
            memoryCache: Boolean(previous?.memoryCache) || event.type === 'memory_cache_reuse',
            staticData: Boolean(previous?.staticData) || Boolean(event.type === 'memory_cache_reuse' &&
              decodeMemoryCacheReuse(event)?.staticData),
            // The row of the request whose response a version 2 reuse names.
            memoryCacheSource: (event.type === 'memory_cache_reuse' ? decodeMemoryCacheReuse(event)?.source : null) ??
              previous?.memoryCacheSource ?? null,
            workerResponse,
            mimeType: shownResponse ? shownResponse.mimeType : previous?.mimeType ?? null,
            protocol: shownResponse ? shownResponse.protocol : previous?.protocol ?? null,
            responseTimestamp: previous?.responseTimestamp ?? (response ? timestamp : null),
            errorCode: versioned && event.error_code !== 0 ? event.error_code : previous?.errorCode ?? 0,
            loaderObserved,
            initiatorBits,
            preflightOf,
            initiator: preflightOf ? 'preflight' : initiatorBits & 2 ? 'worker' : initiatorBits & 1 ? 'renderer' : initiatorBits & 4 && loaderObserved ? 'browser' : null,
            // Loader kind 2 is a download, which carries the main frame's type.
            mainFrame: Boolean(previous?.mainFrame) ||
              (versioned && event.type === 'request_started' && event.resource_type === 0 && event.loader_kind !== 2 && !preflightOf)
          });
          // A loader that hands its redirect over has not followed it. The
          // worker's end is not of the browser's own chain.
          const row = requests.get(id);
          if (row.redirectedFrom && ((notFollowed && !serviceWorkerEnd(event)) || (interruption && payload === 'redirect_handoff'))) {
            Object.assign(row, row.redirectedFrom, {refusedTarget: hopOf(row), redirectedFrom: null});
          }
        });
        const rows = [...requests.values()];
        for (const row of rows) {
          const answer = row.workerAnswer;
          row.raceNetwork = Boolean(answer) && row.browserObserved;
          if (!answer) continue;
          const code = answer.code > 0 ? answer.code : row.code;
          row.failed = answer.failed;
          row.interrupted = false;
          row.status = answer.failed ? 'failed' : code > 0 ? code : 'pending';
          row.errorCode = answer.errorCode;
        }
        // A reuse is a finished load; an MHTML archive resource has no HTTP status.
        for (const row of rows) if (row.memoryCache && row.status === 'pending') row.status = 'finished';
        // A service worker's end the renderer could not join to its start
        // names the row by process and request ID, as a request_tab_link does.
        const byId = new Map(rows.map(row => [row.id, row]));
        for (const event of events) {
          if (event.category !== 'network' || event.type !== 'gap' || !(event.initiator_process_id > 0) ||
              decodePayload(event) !== 'service_worker_end_lost') continue;
          const row = byId.get(correlatedRendererIdentity(event));
          if (!row) continue;
          row.endLost = true;
          if (row.rank < 5 && !row.failed && !row.interrupted) row.status = 'incomplete';
        }
        attachRequestDetails(rows, events, browserRequestKeys);
        for (const row of rows) {
          row.watch = requestWatchMatch(row.details);
          Object.assign(row, requestSizes(row));
          row.mainFrame = row.mainFrame && shownPage(row);
        }
        // A preflight and the request it was sent for name each other.
        const summary = row => ({id: row.id, method: row.method, path: row.path, status: row.status});
        const starts = new Map();
        for (const row of rows) {
          row.preflightFor = null;
          row.preflights = [];
          for (const start of row.events) {
            if (start.type !== 'request_started' || start.request_id === '0') continue;
            starts.set(`${start.session_id}:${start.process_id}:${start.sequence_number}`, row);
          }
        }
        for (const row of rows) {
          const asking = row.preflightOf ? starts.get(row.preflightOf) : null;
          if (!asking) continue;
          row.preflightFor = summary(asking);
          asking.preflights.push(summary(row));
        }
        // A walked initiator stack tells script starts from the others (protocol/native-network-v3.md).
        for (const row of rows) {
          // A navigation script started names its renderer stack.
          if (row.details.some(event => event.type === 'navigation_initiator_link')) {
            row.initiator = 'script';
            continue;
          }
          if (row.initiator !== 'renderer') continue;
          const stack = row.details.find(event => event.type === 'request_initiator_stack');
          const byte = at => typeof stack?.payload === 'string' ? Number.parseInt(stack.payload.slice(2 * at, 2 * at + 2), 16) : 0;
          const [version, stackState] = [byte(0), byte(4)];
          // Version 3 names the thread whose isolate walked it: 2-4 are workers.
          const thread = version >= 3 ? byte(80) : 0;
          // Version 4: script asked, and its stack was no longer held.
          if (version >= 4 && stackState === 2 && byte(96) === 4) row.initiator = 'script_not_held';
          else if (thread >= 2 && thread <= 4 && stackState !== 3) {
            row.initiator = stackState === 2 ? 'worker_loader' : stackState === 6 ? 'worker_unwalked' : 'worker_script';
          }
          else if ([1, 4, 5].includes(stackState)) row.initiator = 'script';
          // No script ran. Only version 4 records say what asked.
          else if (stackState === 2) row.initiator = [null, 'parser', 'style', 'module_import'][version >= 4 ? byte(96) : 0] ?? 'not_known';
        }
        return rows;
      }
