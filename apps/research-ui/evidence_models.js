      const eventCategories = new Set([
        'unknown', 'canvas', 'webgl', 'web_audio', 'navigator', 'permissions',
        'storage', 'webrtc', 'wasm', 'network', 'vm', 'artifact', 'runtime'
      ]);
      const fingerprintSignalCategories = new Set([
        'canvas', 'webgl', 'web_audio', 'navigator', 'permissions', 'storage', 'webrtc',
        'runtime'
      ]);
      // A named gap limits only the surface that shows its own category.
      const networkGapCategories = new Set(['network']);
      const vmGapCategories = new Set(['vm', 'wasm']);
      // V8's largest Wasm module (kV8MaxWasmModuleSize) bounds a byte offset in
      // one; include/reb/wasm_dispatch.hpp kWasmModuleByteOffsetLimit.
      const WASM_MODULE_OFFSET_LIMIT = 2 ** 30;
      // A guest sample's index is below its recipe's limit, a Chromium JSON
      // integer; include/reb/wasm_guest.hpp kWasmGuestSampleIndexLimit.
      const WASM_GUEST_SAMPLE_INDEX_LIMIT = 2 ** 31 - 1;

      // A broker_refusal stands in for a record the broker never accepted, so
      // it is no signal of its category.
      function fingerprintEventsFromEvents(events) {
        return events.filter(event => fingerprintSignalCategories.has(event.category) && event.type !== 'broker_refusal');
      }
      const eventTypes = {
        1: new Set([
          'unknown', 'api_call', 'property_read', 'module_compiled',
          'module_instantiated', 'request_started', 'response_completed', 'gap'
        ]),
        2: new Set([
          'unknown', 'api_call', 'property_read', 'module_compiled',
          'module_instantiated', 'request_started', 'response_completed', 'gap',
          'request_initiated', 'request_redirected', 'response_started',
          'request_completed', 'request_failed', 'vm_finding',
          'vm_dispatch_sample',
          'artifact_captured', 'artifact_capture_failed'
        ]),
        3: new Set([
          'unknown', 'api_call', 'property_read', 'module_compiled',
          'module_instantiated', 'request_started', 'response_completed', 'gap',
          'request_initiated', 'request_redirected', 'response_started',
          'request_completed', 'request_failed', 'vm_finding',
          'vm_dispatch_sample', 'wasm_dispatch_observation', 'wasm_guest_dispatch', 'wasm_guest_invocation',
          'wasm_indirect_observation', 'wasm_execution_outcome', 'js_dispatch_observation', 'js_invocation_start', 'js_invocation_settle',
          'js_invocation_request', 'wasm_dispatch_overflow', 'wasm_indirect_overflow', 'script_compiled',
          'artifact_captured', 'artifact_capture_failed', 'request_body', 'request_target', 'response_body',
          'request_headers', 'response_headers', 'cookie_list', 'script_cookie', 'request_initiator_stack',
          'script_identity', 'capture_exclusion', 'tab_set', 'request_tab_link', 'navigation_initiator_stack',
          'navigation_initiator_link', 'async_task_stack',
          'request_extension_link', 'request_watch_match', 'listener_dispatch', 'timer_observation',
          'csp_violation', 'exception_observation', 'dom_mutation', 'memory_cache_reuse', 'broker_refusal',
          'debugger_attached', 'debugger_paused', 'debugger_resumed', 'debugger_breakpoint'
        ])
      };
      // Scheme classes of protocol/native-network-v3.md; absent means 0.
      const requestSchemeClassNames = new Map([[1, 'http'], [2, 'https'], [3, 'ws'], [4, 'wss'], [5, 'data'],
        [6, 'blob'], [7, 'file'], [8, 'chrome-extension'], [15, 'other'], [16, 'chrome'], [17, 'chrome-untrusted'],
        [18, 'brave'], [19, 'devtools'], [20, 'chrome-search']]);
      const schemeClassTypes = new Set(['request_initiated', 'request_started', 'request_completed', 'request_failed',
        'memory_cache_reuse']);
      // Loader kinds: browser 1..10 on request_started, renderer 16..21 on
      // request_initiated and memory_cache_reuse.
      const loaderKindValid = event => event.protocol_version === 3 && event.category === 'network' &&
        Number.isInteger(event.loader_kind) && (event.type === 'request_started'
          ? event.loader_kind >= 1 && event.loader_kind <= 10
          : ['request_initiated', 'memory_cache_reuse'].includes(event.type) && event.loader_kind >= 16 &&
            event.loader_kind <= 22);
      const uint64Fields = [
        'session_id', 'sequence_number', 'monotonic_time_ns', 'navigation_id',
        'frame_id', 'artifact_id', 'parent_event_id', 'request_id'
      ];
      const browserContextFields = ['browser_context_id_high', 'browser_context_id_low'];
      const int64Fields = ['encoded_data_length', 'decoded_body_length'];
      const uint32Fields = ['process_id', 'thread_id', 'initiator_request_id', 'initiator_process_id'];
      const uint16Fields = ['resource_type', 'flags'];
      const uint64Max = 18446744073709551615n;
      const int64Min = -9223372036854775808n;
      const int64Max = 9223372036854775807n;
      // blink::mojom::ResourceType at the pin; 11 is a prefetch, not XHR.
      const resourceTypeFilters = new Map([
        [0, 'doc'], [1, 'doc'], [2, 'css'], [3, 'js'], [4, 'img'], [5, 'font'],
        [8, 'media'], [9, 'js'], [10, 'js'], [12, 'img'], [13, 'xhr'], [15, 'js'], [19, 'doc'], [20, 'doc']
      ]);
      const lifecycleRanks = new Map([
        ['request_initiated', 1], ['request_started', 2], ['request_redirected', 3],
        ['response_started', 4], ['response_completed', 5], ['request_completed', 5],
        ['request_failed', 5], ['memory_cache_reuse', 5]
      ]);
      const networkLifecycleTypes = new Set(lifecycleRanks.keys());
      // Children of a lifecycle record (protocol/native-network-v2.md and v3).
      // They describe a request; they never advance its lifecycle rank.
      const networkRequestDetailTypes = new Set(['request_target', 'request_body', 'response_body', 'request_headers',
        'response_headers', 'cookie_list', 'request_initiator_stack', 'navigation_initiator_link', 'request_watch_match']);
      // Session-level network records the backend keeps in its network window.
      const networkContextTypes = new Set(['capture_exclusion', 'tab_set', 'request_tab_link',
        'request_extension_link']);
      const networkRequestArtifactKinds = new Set(['request_body', 'request_target', 'request_headers', 'response_headers',
        'cookie_list']);
      const artifactKinds = new Set([
        'javascript', 'wasm', 'source_map', 'response_body', 'canvas_data_url',
        'bytecode_buffer', 'wasm_guest_adapter', 'request_body', 'request_target', 'request_headers', 'response_headers',
        'cookie_list', 'stack'
      ]);
      // Every kind Sources lists, plus Canvas images. Traffic reads a request's other
      // records by ID, so only these need the artifact catalog past its unfiltered prefix.
      const catalogOnlyArtifactKinds = [...artifactKinds].filter(kind => !networkRequestArtifactKinds.has(kind) && kind !== 'stack');
      const artifactCaptureOrigins = new Set([
        'unknown', 'network_response', 'dynamic_javascript', 'webassembly_compile',
        'webassembly_module', 'webassembly_instantiate', 'canvas_to_data_url',
        'runtime_typed_array',
        'runtime_allocating_script', 'native_wasm_guest', 'network_request', 'request_stack', 'stack_script',
        'compiled_script'
      ]);
      const canvasReplayProperties = new Set([
        'fillStyle', 'strokeStyle', 'font', 'textBaseline', 'textAlign',
        'globalAlpha', 'lineWidth', 'lineCap', 'lineJoin'
      ]);
      const canvasReplayMethods = new Set([
        'fillRect', 'strokeRect', 'clearRect', 'fillText', 'strokeText',
        'beginPath', 'closePath', 'moveTo', 'lineTo', 'arc', 'rect', 'fill', 'stroke'
      ]);
      const artifactIdentifierFields = [
        'artifact_id', 'session_id', 'navigation_id', 'frame_id', 'parent_artifact_id', 'creator_event_id'
      ];
      const vmKinds = new Map([
        [1, 'interpreter'], [2, 'guest program'], [3, 'invocation'],
        [4, 'host binding'], [5, 'hypothesis'], [6, 'coverage']
      ]);
      const vmHostRuntimes = new Map([[0, 'unknown'], [1, 'JavaScript'], [2, 'WebAssembly'], [3, 'mixed']]);
      const vmConfidences = new Map([[0, 'unknown'], [1, 'observed'], [2, 'inferred'], [3, 'heuristic']]);

      function isPlainObject(value) {
        return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
      }

      function isSafeIntegerInRange(value, minimum, maximum) {
        return Number.isSafeInteger(value) && value >= minimum && value <= maximum;
      }

      function utf8ByteLength(value) {
        utf8ByteLength.encoder ??= new TextEncoder();
        return utf8ByteLength.encoder.encode(value).byteLength;
      }

      function isBoundedText(value, maximumBytes) {
        return typeof value === 'string' && utf8ByteLength(value) <= maximumBytes;
      }

      function isCanonicalInteger(value, minimum, maximum, signed = false) {
        if (typeof value !== 'string') return false;
        const pattern = signed ? /^(?:0|-[1-9][0-9]*|[1-9][0-9]*)$/ : /^(?:0|[1-9][0-9]*)$/;
        if (!pattern.test(value)) return false;
        const integer = BigInt(value);
        return integer >= minimum && integer <= maximum;
      }

      function integerValue(event, field) {
        return BigInt(event[field]);
      }

      function integerText(event, field) {
        return String(event[field]);
      }

      function browserContextToken(event) {
        if (event.protocol_version < 2 ||
            !browserContextFields.every(field => Object.hasOwn(event, field)) ||
            browserContextFields.every(field => event[field] === '0')) {
          return null;
        }
        return `${event.browser_context_id_high}:${event.browser_context_id_low}`;
      }

      function decodePayload(event) {
        if (event?.type === 'wasm_dispatch_overflow' || event?.type === 'wasm_indirect_overflow') {
          return decodeWasmOverflow(event) || '';
        }
        return new TextDecoder().decode(bytesFromHex(event.payload));
      }

      function bytesFromHex(hex) {
        const pairs = hex.match(/.{2}/g) || [];
        return Uint8Array.from(pairs, byte => Number.parseInt(byte, 16));
      }

      function formatMilliseconds(nanoseconds, prefix = '') {
        const negative = nanoseconds < 0n;
        const absolute = negative ? -nanoseconds : nanoseconds;
        const whole = absolute / 1000000n;
        const fractional = ((absolute % 1000000n) / 1000n).toString().padStart(3, '0');
        return `${negative ? '-' : prefix}${whole}.${fractional} ms`;
      }

      function countSequenceGaps(events) {
        let gaps = 0n;
        const streams = new Map();
        for (const event of events) {
          const streamId = `${integerText(event, 'session_id')}:${event.process_id}`;
          const sequence = integerValue(event, 'sequence_number');
          let stream = streams.get(streamId);
          if (!stream) {
            stream = {low: sequence, high: sequence, seen: new Set()};
            streams.set(streamId, stream);
          }
          if (sequence < stream.low) stream.low = sequence;
          if (sequence > stream.high) stream.high = sequence;
          stream.seen.add(sequence);
        }
        // ACK-delayed original IDs close holes; duplicate arrivals are neutral.
        for (const stream of streams.values()) {
          gaps += stream.high - stream.low - BigInt(stream.seen.size - 1);
        }
        return gaps;
      }

      // A named gap is a browser stage's own reason, never a queue-drop count.
      function countReportedQueueDrops(events) {
        let drops = 0n;
        for (const event of events) {
          if (event.type !== 'gap' || namedGapOf(event)) continue;
          const payload = decodePayload(event);
          const count = isCaptureTotal(payload) && payload !== '0' ? BigInt(payload) : 1n;
          drops += count <= 18446744073709551615n ? count : 1n;
        }
        return drops;
      }

      // Same identifier rule as both stored-window readers, which list every pair.
      const namedGapCategoryPattern = /^[a-z][a-z0-9_]{0,31}$/;
      const namedGapReasonPattern = /^[a-z][a-z0-9_]{0,127}$/;
      // Configured sampling limits in the native dispatch and guest contracts:
      // retained observations stay exact and later ones were not sampled. Wasm
      // dispatch limits are per one-second window; captures from earlier builds
      // held them per configuration, and their _browser_ function and site
      // reasons. Filter reasons are policy exclusions, and module backlog
      // reasons have their own class. Every other reason, known or not, is
      // reported as lost.
      const samplingBudgetGapLabels = new Map([
        ['native_wasm_dispatch_budget_incomplete', 'Wasm br_table dispatch'],
        ['native_wasm_dispatch_browser_budget_incomplete', 'Wasm br_table dispatch (browser)'],
        ['native_wasm_indirect_budget_incomplete', 'Wasm call_indirect dispatch'],
        ['native_wasm_indirect_browser_budget_incomplete', 'Wasm call_indirect dispatch (browser)'],
        ['native_wasm_dispatch_function_budget_incomplete', 'Wasm br_table per function'],
        ['native_wasm_dispatch_browser_function_budget_incomplete', 'Wasm br_table per function (browser)'],
        ['native_wasm_indirect_function_budget_incomplete', 'Wasm call_indirect per function'],
        ['native_wasm_indirect_browser_function_budget_incomplete', 'Wasm call_indirect per function (browser)'],
        ['native_wasm_indirect_site_budget_incomplete', 'Wasm call_indirect per call site'],
        ['native_wasm_indirect_browser_site_budget_incomplete', 'Wasm call_indirect per call site (browser)'],
        ['native_js_dispatch_budget_incomplete', 'JavaScript dispatch'],
        ['native_js_dispatch_site_budget_incomplete', 'JavaScript dispatch per site'],
        ['native_guest_sample_limit', 'Wasm guest samples'],
        ['native_guest_browser_sample_budget', 'Wasm guest samples (browser)']
      ]);
      // Renderer window limits whose later executions keep overflow identities.
      const wasmWindowBudgetReasons = new Set([
        'native_wasm_dispatch_budget_incomplete', 'native_wasm_indirect_budget_incomplete',
        'native_wasm_dispatch_function_budget_incomplete', 'native_wasm_indirect_function_budget_incomplete',
        'native_wasm_indirect_site_budget_incomplete'
      ]);
      // Allow and deny decisions. They are not capacity losses and they do not
      // spend a sample slot. The reason string stays in the sentence.
      const samplePolicyFilterGapLabels = new Map([
        ['native_wasm_dispatch_filtered', 'Wasm br_table'],
        ['native_wasm_indirect_filtered', 'Wasm call_indirect'],
        ['native_wasm_dispatch_browser_filtered', 'Wasm br_table (browser)'],
        ['native_wasm_indirect_browser_filtered', 'Wasm call_indirect (browser)']
      ]);
      // Wasm records whose module copy the renderer's artifact credit had too
      // little room for (#561). From the next paired Brave build each stream
      // names this once per sample window and a guest adapter once per
      // configuration, so the count is windows or configurations, not records.
      // native_wasm_module_backlog, from builds through v0.6.0, named each
      // refused record and stays a reported loss.
      const moduleBacklogGapLabels = new Map([
        ['native_wasm_dispatch_module_backlog', 'Wasm br_table'],
        ['native_wasm_indirect_module_backlog', 'Wasm call_indirect'],
        ['native_wasm_execution_module_backlog', 'Wasm execution outcome'],
        ['native_guest_module_backlog', 'Wasm guest']
      ]);
      const moduleBacklogShortage = 'The renderer\'s artifact credit had too little room left for these records\' module copies, so they were not sent.';
      const moduleBacklogUnits = new Map([
        ['native_wasm_dispatch_module_backlog', 'The count is sample windows, not records; the refused executions keep a compact overflow identity (past its ring, a count).'],
        ['native_wasm_indirect_module_backlog', 'The count is sample windows, not records; the refused executions keep a compact overflow identity (past its ring, a count).'],
        ['native_wasm_execution_module_backlog', 'The count is sample windows, not records; this stream keeps no overflow identities, so its refused outcomes are not counted.'],
        ['native_guest_module_backlog', 'The count is guest adapter configurations, not records.']
      ]);

      function namedGapOf(event) {
        if (event?.type !== 'gap' || event.payload_truncated === true || !namedGapCategoryPattern.test(event.category)) return null;
        const reason = decodePayload(event);
        return namedGapReasonPattern.test(reason) ? {category: event.category, reason} : null;
      }

      function namedGapsFromEvents(events) {
        const gaps = [];
        for (const event of events) {
          const named = namedGapOf(event);
          if (!named) continue;
          const existing = gaps.find(gap => gap.category === named.category && gap.reason === named.reason);
          if (existing) existing.count += 1n;
          else gaps.push({...named, count: 1n});
        }
        return gaps;
      }

      function isNamedGapList(value) {
        if (!Array.isArray(value)) return false;
        const keys = new Set();
        return value.every(gap => isPlainObject(gap) && Object.keys(gap).length === 3 &&
          namedGapCategoryPattern.test(gap.category) && namedGapReasonPattern.test(gap.reason) &&
          isCaptureTotal(gap.count) && gap.count !== '0' &&
          !keys.has(`${gap.category}:${gap.reason}`) && keys.add(`${gap.category}:${gap.reason}`));
      }

      function namedGapTotal(gaps) {
        return gaps.reduce((total, gap) => total + gap.count, 0n);
      }

      function namedGapsIn(gaps, categories) {
        return gaps.filter(gap => categories.has(gap.category));
      }

      function namedGapItems(gaps, describe) {
        const items = gaps.slice(0, 4).map(gap => `${describe(gap)}${gap.count > 1n ? ` ×${RebEvidenceChips.formatCount(gap.count)}` : ''}`);
        if (gaps.length > 4) items.push(`${RebEvidenceChips.formatCount(gaps.length - 4)} more ${gaps.length === 5 ? 'reason' : 'reasons'}`);
        return items.join('; ');
      }

      // The glossary for reason chips: each named gap's label and its one-line
      // meaning. A reason not listed here is a reported loss and renders as
      // its own words.
      globalThis.RebEvidenceChips?.defineReasons(Object.fromEntries([
        ...[...samplingBudgetGapLabels].map(([reason, label]) => [reason, {label: `${label} budget`, kind: 'limit',
          meaning: wasmWindowBudgetReasons.has(reason)
            ? 'This second\'s sampling window filled: retained samples are exact, later executions keep only a compact overflow identity (past its ring, a count), and the next second samples again.'
            : 'The sampling budget filled: retained observations are exact and later ones were not sampled.'}]),
        ...[...samplePolicyFilterGapLabels].map(([reason, label]) => [reason, {label: `${label} excluded`, kind: 'policy',
          meaning: 'The sample policy excluded these executions: none was sampled or took a sample slot.'}]),
        ...[...moduleBacklogGapLabels].map(([reason, label]) => [reason, {label: `${label} module backlog`, kind: 'loss',
          meaning: `${moduleBacklogShortage} ${moduleBacklogUnits.get(reason)}`}]),
        ['native_wasm_module_backlog', {label: 'Wasm module backlog', kind: 'loss',
          meaning: 'The renderer\'s artifact credit had too little room left for each record\'s module copy, so it was not sent. Builds through v0.6.0 name each refused record: the count is records.'}],
        ['service_worker_end_lost', {label: 'Service worker end lost', kind: 'loss',
          meaning: 'A service worker request\'s end record was lost, so its row reads End lost instead of Pending.'}]
      ]));

      // Every class of missing or limited evidence the summaries count, one
      // entry per class and per named category, for the status bar's gap chip
      // and the Traffic and VM notices. A zero count is no entry, and a
      // saturated count is a lower bound.
      const namedGapClassDefinitions = [
        {kind: 'lost', tone: 'loss', noun: ['lost', 'lost'], label: 'Reported lost',
          matches: gap => !samplingBudgetGapLabels.has(gap.reason) && !samplePolicyFilterGapLabels.has(gap.reason) &&
            !moduleBacklogGapLabels.has(gap.reason),
          detail: 'A capture stage reported this evidence as lost.'},
        {kind: 'backlog', tone: 'loss', noun: ['module backlog', 'module backlogs'], label: 'Module backlog',
          matches: gap => moduleBacklogGapLabels.has(gap.reason),
          detail: 'The renderer\'s artifact credit had too little room left for Wasm records\' module copies, so they were not sent. Each count is one stream\'s sample window, or one guest adapter configuration, not a record.'},
        {kind: 'budget', tone: 'limit', noun: ['sampling budget', 'sampling budgets'], label: 'Sampling budgets',
          matches: gap => samplingBudgetGapLabels.has(gap.reason),
          detail: 'Retained observations are exact; later ones were not sampled.'},
        {kind: 'policy', tone: 'limit', noun: ['policy exclusion', 'policy exclusions'], label: 'Sample policy',
          matches: gap => samplePolicyFilterGapLabels.has(gap.reason),
          detail: 'The sample policy excluded these executions; none took a sample slot.'}
      ];
      function captureGapClasses({sequenceGaps = 0n, queueDrops = 0n, malformedLines = 0, namedGaps = [], brokerRefusals = []} = {}) {
        const classes = [];
        if (sequenceGaps > 0n) {
          classes.push({key: 'sequence', tone: 'loss', count: sequenceGaps, atLeast: state.sequenceGapsSaturated === true,
            noun: ['sequence gap', 'sequence gaps'], label: 'Sequence gaps',
            detail: 'Sequence IDs absent between the first and last record of a process; a late arrival can still close one.'});
        }
        if (queueDrops > 0n) {
          classes.push({key: 'drops', tone: 'loss', count: queueDrops, atLeast: state.queueDropsSaturated === true,
            noun: ['queue drop', 'queue drops'], label: 'Queue drops',
            detail: 'Records a full native queue dropped; they can overlap sequence gaps.'});
        }
        if (malformedLines > 0) {
          classes.push({key: 'unreadable', tone: 'loss', count: BigInt(malformedLines), atLeast: false,
            noun: ['unreadable line', 'unreadable lines'], label: 'Unreadable lines',
            detail: 'Stored lines that are not valid events were skipped; no count includes them.'});
        }
        for (const definition of namedGapClassDefinitions) {
          const matching = namedGaps.filter(definition.matches);
          for (const category of [...new Set(matching.map(gap => gap.category))]) {
            const gaps = matching.filter(gap => gap.category === category);
            classes.push({key: `${definition.kind}:${category}`, tone: definition.tone, count: namedGapTotal(gaps), atLeast: false,
              noun: definition.noun, suffix: `(${category})`, label: `${definition.label} · ${category}`, detail: definition.detail,
              reasons: gaps.map(gap => ({token: gap.reason, count: gap.count}))});
          }
        }
        // Each record the broker refused at validation is lost but for the
        // broker_refusal standing in for it (protocol/broker-refusal-v1.md).
        for (const category of [...new Set(brokerRefusals.map(refusal => refusal.category))]) {
          const refusals = brokerRefusals.filter(refusal => refusal.category === category);
          classes.push({key: `refused:${category}`, tone: 'loss', count: namedGapTotal(refusals), atLeast: false,
            noun: ['refused record', 'refused records'], suffix: `(${category})`, label: `Refused by the broker · ${category}`,
            detail: 'The broker refused these records at validation. A broker_refusal record stands in for each; the refused payload was not stored.',
            reasons: refusals.map(refusal => ({token: refusal.reason, count: refusal.count, kind: 'loss',
              ...brokerRefusalReasonLabels.get(refusal.reason)}))});
        }
        return classes;
      }

      // The summaries' scope as a panel heading.
      function eventCountScopeTitle() {
        return state.eventCountScope === 'bounded_tail' ? 'newest 64 MiB'
          : state.eventCountScope === 'store' ? 'stored capture' : 'visible events';
      }

      // A chip that opens one class: its scope, its meaning and its reasons.
      function captureGapClassChip(gapClass, extra = {}) {
        const scope = eventCountScopeLabel();
        const text = `${gapClass.atLeast ? '≥' : ''}${RebEvidenceChips.formatCount(gapClass.count)} ${gapClass.count === 1n ? gapClass.noun[0] : gapClass.noun[1]}${gapClass.suffix ? ` ${gapClass.suffix}` : ''}`;
        return {key: gapClass.key, tone: gapClass.tone, text, name: `${text} in ${scope}`,
          breakdown: {title: gapClass.label, scope: eventCountScopeTitle(), detail: gapClass.detail, reasons: gapClass.reasons ?? [],
            actions: extra.actions ?? []}};
      }

      // The status bar's one gap chip: the total of every class, in the tone
      // of the worst, opening one row per class. Nothing when every count is
      // zero. A single class keeps its own noun.
      function captureGapStatusChip(classes, actions = []) {
        if (!classes.length) return null;
        if (classes.length === 1) {
          const single = captureGapClassChip(classes[0], {actions});
          return {...single, key: 'gaps', prefer: 'above'};
        }
        const total = classes.reduce((sum, gapClass) => sum + gapClass.count, 0n);
        const atLeast = classes.some(gapClass => gapClass.atLeast);
        const text = `${atLeast ? '≥' : ''}${RebEvidenceChips.formatCount(total)} gaps`;
        const overlap = classes.some(gapClass => gapClass.key === 'drops') && classes.some(gapClass => gapClass.key === 'sequence');
        return {key: 'gaps', tone: classes.some(gapClass => gapClass.tone === 'loss') ? 'loss' : 'limit', text, prefer: 'above',
          name: `${text} in ${eventCountScopeLabel()}`,
          breakdown: {title: 'Capture gaps', scope: eventCountScopeTitle(),
            rows: classes.map(gapClass => ({label: gapClass.label, count: gapClass.count, atLeast: gapClass.atLeast, tone: gapClass.tone,
              detail: gapClass.detail, reasons: gapClass.reasons})),
            note: overlap ? 'Counts can overlap: a queue drop can also leave a sequence gap.' : '', actions}};
      }

      function isCaptureTotal(value) {
        return typeof value === 'string' && !/[^0-9]/.test(value) && /^(?:0|[1-9][0-9]{0,19})$/.test(value) && BigInt(value) <= uint64Max;
      }

      function captureWideTotal(value) {
        return isCaptureTotal(value) ? BigInt(value) : null;
      }

      function shownSequenceGaps() {
        return typeof state.sequenceGaps === 'bigint' ? state.sequenceGaps : countSequenceGaps(state.events);
      }

      function shownNamedGaps() {
        return Array.isArray(state.namedGaps) ? state.namedGaps : namedGapsFromEvents(state.events);
      }

      function shownBrokerRefusals() {
        return Array.isArray(state.brokerRefusals) ? state.brokerRefusals : brokerRefusalsFromEvents(state.events);
      }

      // queue_drops weighs each named marker as one (protocol/http-api.md). Those
      // markers are capture limits in their own category, so take them back out.
      function shownQueueDrops() {
        if (typeof state.queueDrops !== 'bigint') return countReportedQueueDrops(state.events);
        const named = namedGapTotal(shownNamedGaps());
        return state.queueDrops > named ? state.queueDrops - named : 0n;
      }

      function eventCountScopeLabel() {
        return state.eventCountScope === 'bounded_tail' ? 'the scanned tail'
          : state.eventCountScope === 'store' ? 'the stored capture' : 'the visible event window';
      }

      function acceptEventWindow(body) {
        // Missing optional summaries are unknown, not stale totals from a prior poll.
        state.sequenceGaps = captureWideTotal(body.sequence_gaps);
        state.queueDrops = captureWideTotal(body.queue_drops);
        state.sequenceGapsSaturated = body.sequence_gaps_saturated === true;
        state.queueDropsSaturated = body.queue_drops_saturated === true;
        state.namedGaps = Array.isArray(body.named_gaps)
          ? body.named_gaps.map(gap => ({category: gap.category, reason: gap.reason, count: BigInt(gap.count)})) : null;
        state.brokerRefusals = Array.isArray(body.broker_refusals)
          ? body.broker_refusals.map(refusal => ({category: refusal.category, reason: refusal.reason,
            count: BigInt(refusal.count)})) : null;
        state.eventCountScope = body.event_window?.scope ??
          (state.sequenceGaps !== null && state.queueDrops !== null ? 'store' : 'rendered_window');
        state.eventsLimited = body.event_window?.events_limited ?? body.count >= 5000;
        // Evidence reads older records from these cursors (protocol/http-api.md).
        state.eventNextBefore = body.event_window?.next_before ?? null;
        state.eventStoreEnd = body.event_window?.scan_end ?? null;
        state.networkEventsAvailable = Array.isArray(body.network_events);
        state.networkEventsLimited = body.event_window?.network_events_limited === true;
        state.eventMalformedLines = body.event_window?.malformed_lines ?? 0;
      }

      // namedGaps must already be limited to fingerprint categories.
      function fingerprintCoverageNotice(eventsLimited, displayLimited, displayLimit, gapCount, reportedDrops, scope = 'the stored capture', namedGaps = []) {
        const limits = [];
        if (eventsLimited) limits.push('the event window is capped');
        if (displayLimited) limits.push(`only the newest ${RebEvidenceChips.formatCount(displayLimit)} matching events are rendered`);
        if (scope === 'the scanned tail') limits.push('only the newest 64 MiB is scanned');
        if (gapCount > 0n) limits.push(`${state.sequenceGapsSaturated ? 'at least ' : ''}${RebEvidenceChips.formatCount(gapCount)} sequence-gap IDs were observed in ${scope}`);
        if (reportedDrops > 0n) limits.push(`${state.queueDropsSaturated ? 'at least ' : ''}${RebEvidenceChips.formatCount(reportedDrops)} queue drops were reported in ${scope} (may overlap sequence gaps)`);
        const filters = namedGaps.filter(gap => samplePolicyFilterGapLabels.has(gap.reason));
        const losses = namedGaps.filter(gap => !samplingBudgetGapLabels.has(gap.reason) && !samplePolicyFilterGapLabels.has(gap.reason));
        const budgets = namedGaps.filter(gap => samplingBudgetGapLabels.has(gap.reason));
        if (losses.length) limits.push(`capture reported lost evidence in ${scope}: ${namedGapItems(losses, gap => `${gap.category} ${gap.reason}`)}`);
        if (filters.length) limits.push(`a sample policy excluded observations in ${scope}: ${namedGapItems(filters, gap => gap.reason)}`);
        if (budgets.length) limits.push(`a sampling budget was reached in ${scope}: ${namedGapItems(budgets, gap => gap.reason)}`);
        return `Fingerprint activity is visible with partial coverage: ${limits.join('; ')}.`;
      }

      // A store scope comes from the event index and can span more than the
      // scan limit; a bounded tail is at most that limit and starts inside it.
      function isEventWindow(value) {
        return isPlainObject(value) && ['store', 'bounded_tail'].includes(value.scope) &&
          isCaptureTotal(value.scan_start) && isCaptureTotal(value.scan_end) &&
          BigInt(value.scan_start) <= BigInt(value.scan_end) && value.scan_limit === 64 * 1024 * 1024 &&
          (value.scope === 'store' || BigInt(value.scan_end) - BigInt(value.scan_start) <= BigInt(value.scan_limit)) &&
          (value.scope === 'store') === (value.scan_start === '0') &&
          (value.next_before === undefined || value.next_before === null ||
            (isCaptureTotal(value.next_before) && BigInt(value.next_before) <= BigInt(value.scan_end))) &&
          typeof value.events_limited === 'boolean' && typeof value.network_events_limited === 'boolean' &&
          (value.malformed_lines === undefined || (Number.isSafeInteger(value.malformed_lines) && value.malformed_lines >= 0));
      }
      // Rows sorted by renderer sequence, with their sequences for binary search.
      function vmSequenceSorted(rows) {
        const sorted = rows.map(row => ({row, sequence: BigInt(row.event.sequence_number)}))
          .sort((left, right) => (left.sequence < right.sequence ? -1 : 1));
        return {rows: sorted.map(entry => entry.row), sequences: sorted.map(entry => entry.sequence)};
      }
      // How many sorted sequences are below value.
      function vmSequencesBelow(sequences, value) {
        let low = 0, high = sequences.length;
        while (low < high) {
          const middle = (low + high) >> 1;
          if (sequences[middle] < value) low = middle + 1;
          else high = middle;
        }
        return low;
      }
      // An inner guest's opcodes and sample counts, ascending: every one since
      // producer 2.21.0, and the first 64 with the rest counted before.
      function vmInnerOpcodesValid(inner, expected) {
        const listed = inner.observed_opcodes;
        return Array.isArray(listed) && isSafeIntegerInRange(inner.omitted_opcode_count, 0, Number.MAX_SAFE_INTEGER) &&
          listed.length + inner.omitted_opcode_count === expected.length &&
          (inner.omitted_opcode_count === 0 || listed.length === 64) &&
          listed.every((entry, index) => vmWorkspaceExact(entry, ['opcode', 'sample_count']) &&
            entry.opcode === expected[index][0] && entry.sample_count === expected[index][1]);
      }
      // Producer 2.17.0 and later: a native JavaScript activation whose first
      // dispatch named a parent that dispatched first at another
      // interpreter-candidate site, neither site a threaded cycle.
      function isVmJavaScriptNestedGuests(workspace, nested) {
        const rows = workspace.native_js_observations ?? [];
        const byEvent = new Map(rows.map(row => [vmSampleEventKey(row.event), row]));
        const scope = row => `${row.event.session_id}:${row.event.process_id}:${row.thread_id}`;
        const grouped = vmGroupByKey(rows, row => `${scope(row)}:${row.activation_id}`);
        const activations = new Map();
        const activation = (sample, id) => {
          const key = `${scope(sample)}:${id}`;
          if (!activations.has(key)) activations.set(key, vmSequenceSorted(grouped.get(key) ?? []));
          return activations.get(key);
        };
        const siteMatches = (value, row) => {
          const site = vmNativeJsSite(workspace, row.anchor_offset, row.shape);
          return site && site.role === 'interpreter-candidate' && site.dispatch_kind !== 'threaded' &&
            vmWorkspaceExact(value, ['function_index', 'byte_offset', 'line', 'column', 'anchor_offset']) &&
            value.function_index === null && value.byte_offset === site.location.byte_offset && value.line === site.location.line &&
            value.column === site.location.column && value.anchor_offset === site.location.anchor_offset;
        };
        const inners = new Set();
        for (const row of nested) {
          if (!vmWorkspaceExact(row, ['confidence', 'runtime', 'outer', 'inner']) || row.confidence !== 'observed' || row.runtime !== 'javascript') return false;
          const {outer, inner} = row;
          if (!vmWorkspaceExact(outer, ['activation_id', 'site', 'dispatch_event', 'selector', 'selector_kind', 'handler', 'basis']) ||
            !vmWorkspaceExact(inner, ['activation_id', 'site', 'first_event', 'sample_count', 'events', 'observed_opcodes', 'omitted_opcode_count']) ||
            !['contiguous-sequence', 'nearest-retained'].includes(outer.basis) || !vmSampleEvent(outer.dispatch_event) ||
            !vmSampleEvent(inner.first_event)) return false;
          const driver = byEvent.get(vmSampleEventKey(outer.dispatch_event));
          const first = byEvent.get(vmSampleEventKey(inner.first_event));
          if (!driver || !first || driver.activation_id !== outer.activation_id || !siteMatches(outer.site, driver) ||
            !siteMatches(inner.site, first) || outer.site.anchor_offset === inner.site.anchor_offset ||
            outer.selector !== driver.selector || outer.selector_kind !== driver.selector_kind ||
            vmCanonicalJson(outer.handler) !== vmCanonicalJson(driver.selector === null ? null : vmNativeJsHandler(driver)) ||
            scope(driver) !== scope(first) || inner.activation_id !== first.activation_id ||
            first.parent_activation_id !== outer.activation_id || inners.has(`${scope(first)}:${inner.activation_id}`)) return false;
          const children = activation(first, inner.activation_id).rows;
          const parent = activation(first, outer.activation_id).sequences;
          const firstSequence = BigInt(first.event.sequence_number), driverSequence = BigInt(driver.event.sequence_number);
          // The parent dispatched before the child began, and the driver is
          // its last dispatch before then.
          if (children[0] !== first || driverSequence >= firstSequence ||
            vmSequencesBelow(parent, firstSequence) === 0 ||
            vmSequencesBelow(parent, firstSequence) !== vmSequencesBelow(parent, driverSequence + 1n) ||
            inner.sample_count !== children.length || !Array.isArray(inner.events) || inner.events.length !== Math.min(children.length, 8) ||
            inner.events.some((event, index) => !vmSampleEvent(event) || vmSampleEventKey(event) !== vmSampleEventKey(children[index].event))) return false;
          inners.add(`${scope(first)}:${inner.activation_id}`);
          const counts = new Map();
          for (const sample of children) if (sample.selector !== null) counts.set(sample.selector, (counts.get(sample.selector) ?? 0) + 1);
          if (!vmInnerOpcodesValid(inner, [...counts.entries()].sort(([left], [right]) => left - right))) return false;
        }
        return true;
      }
      // Every nested guest since producer 2.21.0; earlier ones kept 64 and named
      // the rest nested-guest-limit.
      function isVmNestedGuests(workspace) {
        const nested = workspace.nested_guests;
        if (nested === undefined) return true;
        if (Array.isArray(nested) && nested.length >= 1 && workspace.runtime === 'javascript') {
          return isVmJavaScriptNestedGuests(workspace, nested);
        }
        if (workspace.runtime !== 'webassembly' || !Array.isArray(nested) || nested.length < 1) return false;
        const guest = workspace.native_guest_samples ?? [];
        const byEvent = new Map(guest.map(row => [vmSampleEventKey(row.event), row]));
        const invocations = vmGroupByKey(guest, sample => sample.invocation_id);
        const side = ['invocation_id', 'invocation_event', 'function_index', 'module_byte_offset', 'memory_index', 'memory_base',
          'memory_length', 'bytecode_artifact_id'];
        const sameSide = (value, row) => side.every(key => key === 'invocation_event'
          ? vmSampleEvent(value[key]) && vmSampleEventKey(value[key]) === vmSampleEventKey(row[key]) : value[key] === row[key]);
        const inners = new Set();
        for (const row of nested) {
          if (!vmWorkspaceExact(row, ['confidence', 'instance_id', 'outer', 'inner']) || row.confidence !== 'observed' ||
            !isCanonicalInteger(row.instance_id, 1n, uint64Max)) return false;
          const {outer, inner} = row;
          if (!vmWorkspaceExact(outer, [...side, 'dispatch_event', 'selector', 'opcode', 'selected_arm', 'is_default', 'instruction_pointer', 'basis']) ||
            !vmWorkspaceExact(inner, [...side, 'sample_count', 'events', 'observed_opcodes', 'omitted_opcode_count']) ||
            !['exact-parent-dispatch', 'contiguous-sequence', 'nearest-retained'].includes(outer.basis) || !vmSampleEvent(outer.dispatch_event)) return false;
          const driver = byEvent.get(vmSampleEventKey(outer.dispatch_event));
          const children = invocations.get(inner.invocation_id) ?? [];
          if (!driver || !sameSide(outer, driver) || driver.instance_id !== row.instance_id ||
            !['selector', 'opcode', 'selected_arm', 'is_default', 'instruction_pointer'].every(key => outer[key] === driver[key]) ||
            children.length === 0 || !sameSide(inner, children[0]) || inners.has(inner.invocation_id) ||
            !children.every(sample => sample.parent_invocation_id === outer.invocation_id && sample.instance_id === row.instance_id) ||
            inner.sample_count !== children.length || !Array.isArray(inner.events) ||
            inner.events.length !== Math.min(children.length, 8) ||
            inner.events.some((event, index) => !vmSampleEvent(event) || vmSampleEventKey(event) !== vmSampleEventKey(children[index].event)) ||
            (outer.function_index === inner.function_index && outer.module_byte_offset === inner.module_byte_offset) ||
            (outer.memory_index === inner.memory_index && outer.memory_base === inner.memory_base && outer.memory_length === inner.memory_length) ||
            BigInt(outer.dispatch_event.sequence_number) >= BigInt(inner.invocation_event.sequence_number) ||
            !vmObservedInterpreterSite(workspace, outer.module_byte_offset) || !vmObservedInterpreterSite(workspace, inner.module_byte_offset)) return false;
          inners.add(inner.invocation_id);
          const counts = new Map();
          for (const sample of children) counts.set(sample.opcode, (counts.get(sample.opcode) ?? 0) + 1);
          if (!vmInnerOpcodesValid(inner, [...counts.entries()].sort(([left], [right]) => left - right))) return false;
        }
        return true;
      }

      function isVmOpcodeWorkspace(workspace, summed = false, claims = false) {
        vmWorkspaceIndexes.delete(workspace);
        try {
          return vmOpcodeWorkspaceValid(workspace, summed, claims);
        } finally {
          vmWorkspaceIndexes.delete(workspace);
        }
      }

      // Producers before 2.21.0 kept 1024 handlers, 16 snapshots and 256
      // unknowns; every one is kept since.
      function vmOpcodeWorkspaceValid(workspace, summed, claims) {
        if (!isPlainObject(workspace) || !hasOnlyKeys(workspace, new Set([
          'interpreter_artifact_id', 'bytecode_artifact_id', 'finding_id', 'model', 'handlers', 'snapshots', 'coverage',
          'unknowns', 'runtime', 'source_artifact_sha256', 'capture_mode', 'samples', 'sample_count', 'traversal', 'captured_module_preview', 'dispatch_inventory',
          'dispatch_classification', 'evidence_class', 'machine_state', 'handler_tables', 'native_wasm_observations', 'native_wasm_observation_count', 'native_guest_samples', 'native_guest_sample_count',
          'native_wasm_indirect_observations', 'native_wasm_indirect_observation_count',
          'observed_claims', 'nested_guests', 'native_js_observations', 'native_js_observation_count', 'js_dispatch_arming'
        ])) || !isCanonicalInteger(workspace.interpreter_artifact_id, 0n, uint64Max) ||
          (workspace.bytecode_artifact_id !== undefined && !isCanonicalInteger(workspace.bytecode_artifact_id, 0n, uint64Max)) ||
          typeof workspace.finding_id !== 'string' || !/^[0-9a-f]{24}$/.test(workspace.finding_id) ||
          !['stack', 'register', 'unknown'].includes(workspace.model) ||
          !['javascript', 'webassembly'].includes(workspace.runtime) || !vmWorkspaceDigest(workspace.source_artifact_sha256) ||
          !vmWorkspaceMode(workspace.capture_mode) || !Array.isArray(workspace.handlers) ||
          !workspace.handlers.every(handler => isVmOpcodeHandler(handler, summed)) || !Array.isArray(workspace.snapshots) ||
          !workspace.snapshots.every(isVmOpcodeSnapshot) ||
          (workspace.dispatch_inventory !== undefined && (workspace.runtime !== 'webassembly' ||
            !isVmDispatchInventory(workspace.dispatch_inventory))) ||
          (workspace.handler_tables !== undefined && (workspace.runtime !== 'webassembly' ||
            !isVmHandlerTables(workspace.handler_tables))) ||
          (workspace.dispatch_classification !== undefined &&
            !isVmDispatchClassification(workspace.dispatch_classification, workspace)) ||
          !vmMachineStateMatches(workspace) ||
          (workspace.evidence_class ?? null) !== vmWorkspaceEvidenceClass(workspace) ||
          (workspace.captured_module_preview !== undefined && !isVmCapturedModulePreview(workspace.captured_module_preview, workspace)) ||
          !Array.isArray(workspace.unknowns) ||
          !workspace.unknowns.every(value => isBoundedText(value, 240) && value.length > 0) ||
          new Set(workspace.unknowns).size !== workspace.unknowns.length ||
          !Array.isArray(workspace.samples) || workspace.samples.length > 4096 ||
          !workspace.samples.every(sample => isVmDispatchSample(sample, workspace)) ||
          new Set(workspace.samples.map(sample => vmSampleEventKey(sample.event))).size !== workspace.samples.length ||
          !isSafeIntegerInRange(workspace.sample_count, workspace.samples.length, Number.MAX_SAFE_INTEGER) ||
          !isVmByteCoverage(workspace.coverage, workspace.snapshots, workspace.handlers, workspace.unknowns) ||
          !isVmInstructionTraversal(workspace.traversal, workspace.snapshots, workspace.handlers)) return false;
        const guestRows = workspace.native_guest_samples ?? [];
        const guestCount = workspace.native_guest_sample_count ?? 0;
        if ((workspace.native_guest_samples === undefined) !== (workspace.native_guest_sample_count === undefined) ||
          (workspace.native_guest_samples !== undefined && workspace.runtime !== 'webassembly') ||
          !Array.isArray(guestRows) || guestRows.length > 4096 || !guestRows.every(row => isNativeGuestSample(row,workspace)) ||
          !isSafeIntegerInRange(guestCount,guestRows.length,summed ? workspace.sample_count : Number.MAX_SAFE_INTEGER)) return false;
        const guestTruncated = guestCount > guestRows.length;
        if (guestTruncated !== workspace.coverage.omissions.some(row => row.reason === 'native-guest-sample-limit') ||
          (guestTruncated && guestRows.length !== 4096)) return false;
        const jsRows = workspace.native_js_observations ?? [];
        const jsCount = workspace.native_js_observation_count ?? 0;
        if ((workspace.native_js_observations === undefined) !== (workspace.native_js_observation_count === undefined) ||
          (workspace.native_js_observations !== undefined && workspace.runtime !== 'javascript') ||
          !Array.isArray(jsRows) || jsRows.length > 4096 || !jsRows.every(isNativeJsObservation) ||
          !isSafeIntegerInRange(jsCount, jsRows.length, Number.MAX_SAFE_INTEGER) ||
          (jsCount > jsRows.length) !== workspace.coverage.omissions.some(row => row.reason === 'native-js-observation-limit') ||
          (jsCount > jsRows.length && jsRows.length !== 4096) ||
          (workspace.js_dispatch_arming !== undefined && (workspace.runtime !== 'javascript' ||
            !isVmJsDispatchArming(workspace.js_dispatch_arming, workspace)))) return false;
        const nativeRows = workspace.native_wasm_observations ?? [];
        const nativeCount = workspace.native_wasm_observation_count ?? 0;
        if ((workspace.native_wasm_observations === undefined) !== (workspace.native_wasm_observation_count === undefined) ||
          (workspace.native_wasm_observations !== undefined && workspace.runtime !== 'webassembly') ||
          !Array.isArray(nativeRows) || nativeRows.length > 4096 || !nativeRows.every(row => isNativeWasmObservation(row,workspace)) ||
          !isSafeIntegerInRange(nativeCount,nativeRows.length,summed ? workspace.sample_count : Number.MAX_SAFE_INTEGER) ||
          new Set([...workspace.samples,...nativeRows,...guestRows,...jsRows].map(row => vmSampleEventKey(row.event))).size !== workspace.samples.length + nativeRows.length + guestRows.length + jsRows.length) return false;
        const keyCounts = keys => {
          const counts = new Map();
          for (const key of keys) if (key !== null) counts.set(key, (counts.get(key) ?? 0) + 1);
          return counts;
        };
        const handlersOfKey = keyCounts(workspace.handlers.map(vmHandlerMatchKey));
        if (nativeRows.some(row => (handlersOfKey.get(vmNativeRowMatchKey(row)) ?? 0) > 1)) return false;
        const indirectRows = workspace.native_wasm_indirect_observations ?? [];
        const indirectCount = workspace.native_wasm_indirect_observation_count ?? 0;
        if ((workspace.native_wasm_indirect_observations === undefined) !== (workspace.native_wasm_indirect_observation_count === undefined) ||
          (workspace.native_wasm_indirect_observations !== undefined && workspace.runtime !== 'webassembly') ||
          !Array.isArray(indirectRows) || indirectRows.length > 4096 || !indirectRows.every(row => isNativeWasmIndirectObservation(row,workspace)) ||
          !isSafeIntegerInRange(indirectCount,indirectRows.length,Number.MAX_SAFE_INTEGER) ||
          new Set([...workspace.samples,...nativeRows,...guestRows,...indirectRows].map(row => vmSampleEventKey(row.event))).size !==
            workspace.samples.length + nativeRows.length + guestRows.length + indirectRows.length) return false;
        const indirectTruncated = indirectCount > indirectRows.length;
        if (indirectTruncated !== workspace.coverage.omissions.some(row => row.reason === 'native-wasm-indirect-observation-limit') ||
          (indirectTruncated && indirectRows.length !== 4096)) return false;
        const nativeTruncated = nativeCount > nativeRows.length;
        if (nativeTruncated !== workspace.coverage.omissions.some(row => row.reason === 'native-wasm-observation-limit') ||
          (nativeTruncated && nativeRows.length !== 4096)) return false;
        const legacyCount = summed ? workspace.sample_count - nativeCount - guestCount : workspace.sample_count;
        if (legacyCount < workspace.samples.length) return false;
        const truncated = legacyCount > workspace.samples.length;
        if (truncated !== workspace.coverage.omissions.some(row => row.reason === 'sample-limit') ||
          (truncated && workspace.samples.length !== 4096)) return false;
        const opcodeUses = new Map();
        for (const handler of workspace.handlers) {
          if (handler.opcode !== null) opcodeUses.set(handler.opcode, (opcodeUses.get(handler.opcode) ?? 0) + 1);
        }
        // The retained rows each handler matches, counted once by key.
        const samplesOf = keyCounts(workspace.samples.map(sample => sample.opcode));
        const unreportedOpcodes = new Set(workspace.samples.filter(sample => sample.provenance === undefined).map(sample => sample.opcode));
        const nativeOf = keyCounts(nativeRows.map(vmNativeRowMatchKey));
        const guestOf = keyCounts(guestRows.map(vmNativeRowMatchKey));
        const opcodes = new Set();
        let total = 0;
        for (const handler of workspace.handlers) {
          if (workspace.runtime === 'javascript' && handler.opcode !== null && opcodes.has(handler.opcode)) return false;
          if (handler.opcode !== null) opcodes.add(handler.opcode);
          const retained = samplesOf.get(handler.opcode) ?? 0;
          const matchKey = vmHandlerMatchKey(handler);
          const repeatedSelector = workspace.runtime === 'webassembly' && handler.opcode !== null &&
            opcodeUses.get(handler.opcode) > 1;
          // A br_table selector index is local to that instruction. One sample does not
          // prove that every site with the same number handled the guest opcode.
          const nativeRetained = nativeOf.get(matchKey) ?? 0;
          const handlerNative = handler.native_wasm_sample_count ?? 0;
          const guestRetained = guestOf.get(matchKey) ?? 0;
          const handlerGuest = handler.native_guest_sample_count ?? 0;
          if (handlerGuest > guestCount || handlerGuest < guestRetained || (!guestTruncated && handlerGuest !== guestRetained) ||
            (handlerGuest > 0 && (workspace.runtime !== 'webassembly' || handler.state !== 'observed'))) return false;
          if (handlerNative > nativeCount || handlerNative < nativeRetained || (!nativeTruncated && handlerNative !== nativeRetained) ||
            (handlerNative > 0 && (workspace.runtime !== 'webassembly' || handler.state !== 'observed'))) return false;
          const handlerLegacy = summed ? handler.sample_count - handlerNative - handlerGuest : handler.sample_count;
          if (repeatedSelector) {
            if (handlerLegacy !== 0 || (handlerNative === 0 && handlerGuest === 0 && handler.state === 'observed')) return false;
          } else if (handlerLegacy < retained || (!truncated && handlerLegacy !== retained)) return false;
          if (!truncated && handlerNative === 0 && handlerGuest === 0 && handler.state === 'observed' && retained > 0 &&
            !unreportedOpcodes.has(handler.opcode)) return false;
          total += handler.sample_count;
        }
        if (workspace.samples.some(sample => sample.provenance !== undefined) &&
          !workspace.coverage.omissions.some(row => row.reason === 'caller-samples-unverified')) return false;
        if (!truncated && nativeCount === 0 && guestCount === 0 && jsCount === 0 && workspace.samples.length > 0 && workspace.samples.every(sample => sample.provenance !== undefined) &&
          !workspace.coverage.omissions.some(row => ['sampler-unavailable', 'dispatch-sample-budget'].includes(row.reason))) return false;
        if (!isVmObservedClaims(workspace, claims) || !isVmNestedGuests(workspace)) return false;
        return total <= workspace.sample_count;
      }

      function isVmOpcodeWorkspaceDocument(document) {
        if (!vmWorkspaceExact(document, ['contract_version', 'document_kind', 'producer', 'profile_digest',
          'analysis_digest', 'inputs', 'workspaces', 'summary', 'document_digest', 'capture_mode']) ||
          document.contract_version !== 2 || document.document_kind !== 'vm-opcode-workspace' ||
          !vmWorkspaceExact(document.producer, ['id', 'version']) || document.producer.id !== 'origin-trace-vm-opcode' ||
          !isBoundedText(document.producer.version, 32) || document.producer.version.length === 0 ||
          !vmWorkspaceMode(document.capture_mode) || !vmWorkspaceDigest(document.profile_digest) ||
          !vmWorkspaceDigest(document.analysis_digest) || !vmWorkspaceDigest(document.document_digest) ||
          !vmWorkspaceExact(document.inputs, ['artifact_manifest_digest', 'event_store_digest', 'capture_provenance_digest']) ||
          !Object.values(document.inputs).every(value => value === null || vmWorkspaceDigest(value)) ||
          // Every workspace since producer 2.21.0; earlier ones kept 256.
          !Array.isArray(document.workspaces) || !document.workspaces.every(workspace => isVmOpcodeWorkspace(workspace, vmProducerSumsNativeCounts(document.producer.version),
            vmProducerEmitsObservedClaims(document.producer.version))) ||
          !vmWorkspaceExact(document.summary, ['workspace_count', 'handler_count', 'snapshot_count', 'sample_count', 'unknown_count'])) return false;
        const counts = {workspace_count: document.workspaces.length, handler_count: 0, snapshot_count: 0, sample_count: 0, unknown_count: 0};
        for (const workspace of document.workspaces) {
          counts.handler_count += workspace.handlers.length; counts.snapshot_count += workspace.snapshots.length;
          counts.sample_count += workspace.sample_count; counts.unknown_count += workspace.unknowns.length;
        }
        return Object.entries(counts).every(([key, value]) => Number.isSafeInteger(value) && document.summary[key] === value);
      }

      function vmOpcodeWorkspaceForFinding(document, finding) {
        if (!document || !finding) return null;
        const analysis = finding.analysis;
        const sourceHash = analysis?.artifact_sha256 ?? finding.sourceArtifactSha256;
        const matches = document.workspaces.filter(workspace =>
          workspace.interpreter_artifact_id === finding.sourceArtifactId &&
          (sourceHash === undefined || workspace.source_artifact_sha256 === sourceHash));
        if (analysis && analysis.runtime !== 'mixed') {
          if (analysis.artifact_id !== finding.sourceArtifactId) return null;
          const exact = matches.filter(workspace => workspace.finding_id === analysis.finding_id);
          return exact.length === 1 ? exact[0] : null;
        }
        if (analysis?.runtime === 'mixed') {
          // A mixed row explicitly selects its primary artifact, not the mixed finding hash.
          return analysis.artifact_ids?.[0] === finding.sourceArtifactId && matches.length === 1 ? matches[0] : null;
        }
        if (finding.findingId?.startsWith('analysis:')) {
          // Legacy authored projections may omit the analysis object; never fall back by hash alone.
          const key = /^analysis:([0-9a-f]{24})(?::artifact:([0-9]+))?$/.exec(finding.findingId);
          if (!key || (key[2] !== undefined && key[2] !== finding.sourceArtifactId)) return null;
          const exact = matches.filter(workspace => workspace.finding_id === key[1]);
          return exact.length === 1 ? exact[0] : null;
        }
        // Native findings carry an explicit source artifact but a separate finding identity.
        return matches.length === 1 ? matches[0] : null;
      }

      function vmNativeWasmPositionText(row) {
        const caller = row?.direct_caller?.kind === 'same-instance' ? `caller function ${row.direct_caller.function_index}`
          : row?.direct_caller?.kind === 'unknown' ? 'caller unknown' : '';
        return `Native Wasm byte ${row.module_byte_offset} · function ${row.function_index} · selector ${row.selector} · ${row.is_default ? 'default arm' : `arm ${row.selected_arm}`}${caller ? ` · ${caller}` : ''} · guest PC unknown`;
      }
      function vmNativeWasmIndirectPositionText(row) {
        const callee = row.callee_function_index === null ? `no callee (${row.resolution})` : `callee function ${row.callee_function_index}`;
        return `Native Wasm byte ${row.module_byte_offset} · function ${row.function_index} · ${row.instruction} table ${row.table_index} · slot ${row.slot} · ${callee} · guest PC unknown`;
      }
      function vmNativeGuestPositionText(row) {
        return `PC ${row.instruction_pointer} bytes · opcode ${row.opcode} · instance ${row.instance_id} · ${row.interpretation}`;
      }
      function vmNativeIsGuestRow(row) {
        return row?.instance_id !== undefined && row?.instruction_pointer !== undefined;
      }
      // Workspace rows carry the exact native event identity but not its time.
      // Time comes only from the same retained event; it is never estimated.
      function vmNativeRowIdentityText(row, events = []) {
        const operation = vmNativeIsGuestRow(row) ? 'wasm_guest_dispatch'
          : row?.slot !== undefined && row?.instruction !== undefined ? 'wasm_indirect_observation' : 'wasm_dispatch_observation';
        const event = row?.event;
        if (!isPlainObject(event)) return `native probe · vm/${operation} · event identity unavailable`;
        const key = [event.session_id, event.process_id, event.sequence_number].map(String);
        const retained = Array.isArray(events) ? events.find(candidate => candidate &&
          [candidate.session_id, candidate.process_id, candidate.sequence_number].map(String).every((value, index) => value === key[index])) : null;
        // Prefer the producer-recorded time; older documents only have it while
        // the event is still in the retained window.
        const time = typeof row.monotonic_time_ns === 'string' ? row.monotonic_time_ns : retained?.monotonic_time_ns;
        return `${time === undefined ? 'time outside retained event window' : `time ${time} ns`} · session ${key[0]} · process ${key[1]} · seq ${key[2]} · native probe · vm/${operation}${vmNativeInvocationText(row)}`;
      }
      // The JavaScript invocation a Wasm record ran in, when it observed one.
      // None or unknown is a coverage limit, never evidence of unrelated work.
      function vmNativeInvocationText(row) {
        const context = row?.js_invocation;
        if (!isPlainObject(context)) return '';
        return context.state === 'inside' ? ` · inside JS invocation ${context.invocation_id}`
          : context.state === 'unknown' ? ' · JS invocation unknown' : ' · outside any armed JS invocation';
      }
      // Older documents may omit a per-kind count; never subtract a malformed one.
      function vmNativeAcceptedCount(value, retained) {
        return Number.isSafeInteger(value) && value >= retained ? value : retained;
      }
      function vmOpcodeSamplePositions(samples) {
        return samples.slice(0, 4).map(sample => sample.instruction_pointer_units === 'byte-offset' && sample.instance_id !== undefined ? `PC ${sample.instruction_pointer} bytes · instance ${sample.instance_id}` : sample.module_byte_offset !== undefined ? vmNativeWasmPositionText(sample) :
          `${sample.provenance ? 'Caller-reported ' : ''}PC ${sample.instruction_pointer} (${sample.instruction_pointer_units}) · handler ${sample.handler_index} · bytecode ${sample.bytecode_artifact_id}`);
      }

      // Physical and guest records can describe the same execution, so the
      // displayed count is the largest single stream, never their sum.
      function vmHandlerExecutionCount(handler) {
        return Math.max(handler.sample_count, handler.native_wasm_sample_count ?? 0, handler.native_guest_sample_count ?? 0);
      }

      // Retained rows by what they match, built once per listing so each listed
      // row costs its own matches rather than a scan of every retained row.
      function vmOpcodeRowIndex(workspace) {
        const positions = (rows, key) => {
          const groups = new Map();
          rows.forEach((row, index) => {
            const value = key(row);
            const group = groups.get(value);
            if (group) group.push(index);
            else groups.set(value, [index]);
          });
          return groups;
        };
        const guest = workspace.native_guest_samples ?? [], native = workspace.native_wasm_observations ?? [];
        return {guest, native, samples: positions(workspace.samples, sample => sample.opcode),
          guestOf: positions(guest, vmNativeRowMatchKey), nativeOf: positions(native, vmNativeRowMatchKey)};
      }
      // The rows of every listed key, each once and in list order.
      function vmRowsOfKeys(rows, groups, keys) {
        const indexes = [...new Set(keys)].flatMap(key => groups.get(key) ?? []);
        if (keys.length > 1) indexes.sort((left, right) => left - right);
        return indexes.map(index => rows[index]);
      }

      function vmOpcodeHandlerRow(workspace, handler, index = vmOpcodeRowIndex(workspace)) {
        const matchKey = vmHandlerMatchKey(handler);
        const retainedSamples = [...vmRowsOfKeys(workspace.samples, index.samples, [handler.opcode]),
          ...vmRowsOfKeys(index.guest, index.guestOf, [matchKey]),
          ...vmRowsOfKeys(index.native, index.nativeOf, [matchKey])];
        return {
          key: `${handler.opcode}:${handler.handler_index ?? ''}:${handler.source.byte_offset}`,
          opcode: handler.opcode === null ? 'unknown' : `0x${handler.opcode.toString(16).padStart(2, '0')}`,
          label: handler.label || (handler.opcode === null ? 'Unbound dispatch arm' : `handler ${handler.handler_index ?? handler.opcode}`),
          state: handler.state,
          samples: vmHandlerExecutionCount(handler),
          operandWidth: handler.operand_width,
          retainedSamples,
          positions: vmOpcodeSamplePositions(retainedSamples),
          retainedPositions: retainedSamples.length,
          notes: handler.notes || 'No handler notes recorded.',
          source: `${handler.source.byte_offset} + ${handler.source.byte_size} bytes`,
          range: {start: handler.source.byte_offset, end: handler.source.byte_offset + handler.source.byte_size}
        };
      }

      // Several WASM selectors can cite one dispatch instruction. The workspace
      // still keeps every selector; only the visible row collapses.
      function vmSharedDispatchRow(workspace, handlers, index = vmOpcodeRowIndex(workspace)) {
        const first = handlers[0];
        const offset = first.source.byte_offset;
        const size = first.source.byte_size;
        const opcodes = handlers.map(handler => handler.opcode);
        const matchKeys = handlers.map(vmHandlerMatchKey);
        const retainedSamples = [...vmRowsOfKeys(workspace.samples, index.samples, opcodes),
          ...vmRowsOfKeys(index.guest, index.guestOf, matchKeys),
          ...vmRowsOfKeys(index.native, index.nativeOf, matchKeys)];
        const notes = first.notes || 'No handler notes recorded.';
        const sameWidth = handlers.every(handler => handler.operand_width === first.operand_width);
        const brTable = handlers.every(handler => typeof handler.label === 'string' && handler.label.startsWith('br_table'));
        const selectorCount = handlers.filter(handler => handler.opcode !== null).length;
        const defaultCount = handlers.length - selectorCount;
        const countLabel = brTable && defaultCount ? `${selectorCount} selectors + default` : `${handlers.length} selectors`;
        return {
          key: `span:${offset}:${size}`,
          opcode: 'shared',
          label: `${brTable ? 'br_table' : 'Shared dispatch'} · ${countLabel}`,
          state: handlers.every(handler => handler.state === 'inferred') ? 'inferred' : 'unknown',
          samples: handlers.reduce((total, handler) => total + vmHandlerExecutionCount(handler), 0),
          operandWidth: sameWidth ? first.operand_width : 0,
          retainedSamples,
          positions: vmOpcodeSamplePositions(retainedSamples),
          retainedPositions: retainedSamples.length,
          notes: `${notes} ${countLabel} share this instruction and are not separate handler bodies.`,
          source: `${offset} + ${size} bytes`,
          range: {start: offset, end: offset + size}
        };
      }

      function vmOpcodeRows(workspace) {
        const index = vmOpcodeRowIndex(workspace);
        if (workspace.runtime !== 'webassembly') return workspace.handlers.map(handler => vmOpcodeHandlerRow(workspace, handler, index));
        const groups = new Map();
        for (const handler of workspace.handlers) {
          const span = `${handler.source.byte_offset}:${handler.source.byte_size}`;
          const group = groups.get(span);
          if (group) group.push(handler);
          else groups.set(span, [handler]);
        }
        return [...groups.values()].map(handlers =>
          handlers.length > 1 ? vmSharedDispatchRow(workspace, handlers, index) : vmOpcodeHandlerRow(workspace, handlers[0], index));
      }

      function retainVmOpcodeWorkspaceOnFailure(targetState, status, errorMessage) {
        targetState.vmOpcodeWorkspaceStatus = status;
        targetState.vmOpcodeWorkspaceError = errorMessage;
        targetState.vmOpcodeWorkspace = targetState.lastValidVmOpcodeWorkspace;
      }
