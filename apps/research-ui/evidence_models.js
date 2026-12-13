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
          return `Wasm ${label} overflow omitted ${omitted} identities past the ring. Not a full observation.`;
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
        // Version 2 has a u32 site ordinal at 44 and any one-byte slot. Version
        // 1, from earlier builds, had 8 slots and u16 indexes below 64 and 256.
        const version = view.getUint16(0, true);
        const row = {shape, kind, slot, flags, script: u32(8), anchor: u32(12), length: u32(16), selector: u32(20),
          handler_script: u32(24), handler_start: u32(28), handler_end: u32(32), activation: u32(36), parent: u32(40),
          site_sample: version === 1 ? view.getUint16(44, true) : u32(44),
          sample: version === 1 ? view.getUint16(46, true) : null};
        const handler = (flags & 8) !== 0;
        if (![1, 2].includes(version) || view.getUint16(2, true) !== 128 || bytes.slice(80).some(byte => byte !== 0) ||
          (version === 1 && (slot > 7 || row.site_sample >= 64 || row.sample >= 256)) ||
          ![1, 2].includes(shape) || kind < 1 || kind > 9 || (flags & ~0x0f) !== 0 || row.script === 0 ||
          row.length === 0 || row.anchor >= row.length || row.activation === 0 ||
          (kind === 7 && row.selector > 1) || (kind !== 1 && kind !== 7 && row.selector !== 0) ||
          (handler ? shape !== 2 || row.handler_script === 0 || row.handler_start >= row.handler_end
            : row.handler_script !== 0 || row.handler_start !== 0 || row.handler_end !== 0) ||
          (row.parent !== 0 && (row.parent >= row.activation || (flags & 6) !== 0))) return null;
        return row;
      }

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
        'not_captured_transfer_refused', 'not_captured_session_budget', 'not_captured_disk_reserve'];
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
        // keeps every body whole and every media type.
        const version = view.getUint16(0, true);
        const limited = version < 3;
        if (![1, 2, 3].includes(version) || view.getUint16(2, true) !== 128 || view.getUint16(30, true) !== 0 ||
            stateCode < 1 || stateCode > 13 || (flags & ~(version === 1 ? 0x7f : 0xff)) !== 0 || typeLength > 64 ||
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
          10: !retained, 11: !retained, 12: limited && !retained, 13: !limited && !retained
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

      function attachRequestDetails(requests, events, browserRequestKeys) {
        const byId = new Map(requests.map(request => [request.id, request]));
        for (const event of events) {
          if (event.category !== 'network' || !networkRequestDetailTypes.has(event.type)) continue;
          // A child whose lifecycle record left the retained window stays unattached.
          byId.get(requestIdentity(event, browserRequestKeys))?.details.push(event);
        }
        for (const request of requests) {
          const start = request.events.find(event => event.type === 'request_started') ?? null;
          const bodyEvent = requestChildOf(request.details, start, 'request_body');
          request.body = bodyEvent ? decodeRequestBodyRecord(bodyEvent) ?? {malformed: true} : null;
          // The final response's newest body record: a later end supersedes partial snapshots.
          const newest = (latest, event) => !latest || BigInt(event.sequence_number) > BigInt(latest.sequence_number) ? event : latest;
          const response = request.events.filter(event => event.type === 'response_started').reduce(newest, null);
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
          const targetEvent = requestChildOf(request.details, request.targetEvent, 'request_target');
          const target = targetEvent ? decodeRequestTargetRecord(targetEvent) : null;
          request.targetMalformed = Boolean(targetEvent) && !target;
          if (!target || request.targetKind !== 'host') continue;
          if (request.schemeOnly) {
            request.host = request.path;
            request.target = target.target;
            request.urlTruncated = target.truncated;
            request.targetLength = target.targetLength;
            request.path = `${request.path}${target.target}`;
            request.targetKind = 'url';
            request.hostOnly = false;
            continue;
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
          (body.named_gaps === undefined || (isNamedGapList(body.named_gaps) &&
            // Each listed marker is inside queue_drops, so an honest total covers them.
            (body.queue_drops === undefined || body.queue_drops_saturated === true ||
              BigInt(body.queue_drops) >= body.named_gaps.reduce((total, gap) => total + BigInt(gap.count), 0n)))) &&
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

      function isArtifact(artifact) {
        if (!isPlainObject(artifact) ||
          (Object.hasOwn(artifact, 'execution_context_id') !== Object.hasOwn(artifact, 'capture_origin'))) {
          return false;
        }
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
            (['dynamic_javascript', 'runtime_allocating_script', 'stack_script', 'compiled_script']
              .includes(artifact.capture_origin) &&
              (artifact.kind !== 'javascript' || artifact.execution_context_id === '0')) ||
            ((artifact.kind === 'stack') !== (artifact.capture_origin === 'request_stack')) ||
            (artifact.capture_origin.startsWith('webassembly_') &&
              (artifact.kind !== 'wasm' || artifact.execution_context_id === '0')) ||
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
          artifact.sensitive === (['response_body', 'canvas_data_url'].includes(artifact.kind) ||
            networkRequestArtifactKinds.has(artifact.kind));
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

      function requestIdentity(event, browserRequestKeys) {
        const session = integerText(event, 'session_id');
        if (event.protocol_version === 1) {
          return `S${session}:P${event.process_id}:E${integerText(event, 'sequence_number')}`;
        }

        const requestId = integerText(event, 'request_id');
        if (['request_initiated', 'request_initiator_stack', 'memory_cache_reuse'].includes(event.type)) {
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

      // Blink ResourceType at the pin, from a memory_cache_reuse record.
      function memoryCacheTypeFilter(resourceType) {
        return {1: 'img', 2: 'css', 3: 'js', 4: 'font', 10: 'media', 11: 'media'}[resourceType] ?? 'other';
      }

      function resourceTypeFilter(event, previous, payload, response) {
        if (event.type === 'memory_cache_reuse') {
          return memoryCacheTypeFilter(decodeMemoryCacheReuse(event)?.resourceType);
        }
        if (/^application\/wasm(?:;|$)/i.test(payload)) return 'wasm';
        if (event.protocol_version >= 2 && event.type === 'request_started') {
          return resourceTypeFilters.get(event.resource_type) ?? 'other';
        }
        const type = previous?.type ?? 'other';
        return type === 'other' && response?.mimeType ? mimeTypeFilter(response.mimeType) : type;
      }

      // response_started carries "mime; protocol=alpn", or "synthetic_shields; mime"
      // for a Shields-synthesized response (the browser network sink).
      function responseMetadata(payload) {
        const synthetic = payload.startsWith('synthetic_shields; ');
        const text = synthetic ? payload.slice(19) : payload;
        const at = synthetic ? -1 : text.indexOf('; protocol=');
        const essence = (at < 0 ? text : text.slice(0, at)).split(';')[0].trim();
        const protocol = at < 0 ? '' : text.slice(at + 11).trim();
        return {mimeType: /^[a-z0-9!#$%&'*+.^_`|~-]+\/[a-z0-9!#$%&'*+.^_`|~-]+$/i.test(essence) ? essence.toLowerCase() : null,
          protocol: /^[\x21-\x7e]{1,32}$/.test(protocol) ? protocol : null};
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

      // Hostless URLs (data:, blob:) and browser schemes name their scheme, so
      // a row never reads as a bare host of the web.
      function scopedNetworkTarget(target, payload, event) {
        const scheme = requestSchemeClassNames.get(event.scheme_class);
        if (!scheme || event.scheme_class <= 4 || !['request_initiated', 'request_started'].includes(event.type)) return target;
        if (target?.kind === 'host' && target.method) return {...target, value: `${scheme}://${target.value}`};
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
        lifecycleEvents.forEach(event => {
          const payload = decodePayload(event);
          const target = event.type === 'memory_cache_reuse' ? memoryCacheTarget(event)
            : scopedNetworkTarget(networkTargetFromPayload(payload, event.type), payload, event);
          const id = requestIdentity(event, browserRequestKeys);
          const previous = requests.get(id);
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
          const ended = versioned && incomingRank === 5;
          // A renderer completion carries the response's cache and service-worker
          // flags, and a service worker's end without a response its own.
          const answered = response !== null || (versioned && ['request_completed', 'request_failed'].includes(event.type));
          // A memory-cache reuse is the renderer's own row; no loader made it.
          const rendererRow = event.type === 'request_initiated' || event.type === 'memory_cache_reuse';
          // Initiator inputs: 1 renderer record, 2 service-worker start, 4 versioned record.
          const initiatorBits = (previous?.initiatorBits ?? 0) |
            (rendererRow || (versioned && event.initiator_process_id > 0) ? 1 : 0) |
            (versioned && event.type === 'request_started' && (event.flags & 4) !== 0 ? 2 : 0) | (versioned ? 4 : 0);
          const loaderObserved = Boolean(previous?.loaderObserved) || !rendererRow;
          // A renderer completion with from_service_worker is what the page
          // received; the browser's records on such a row are a race network
          // request (protocol/native-network-v3.md).
          const workerAnswer = versioned && ['request_completed', 'request_failed'].includes(event.type) &&
            (event.flags & 4) !== 0 && event.initiator_process_id === 0 && !browserContextToken(event)
            ? {failed: event.type === 'request_failed', code: numericStatus, errorCode: event.error_code}
            : previous?.workerAnswer ?? null;
          requests.set(id, {
            id,
            path: updatesTarget ? target.value : previous?.path ?? 'Unidentified network event',
            method: updatesTarget && target.method ? target.method : previous?.method ?? 'EVENT',
            status,
            time: terminal ? formatMilliseconds(lastTimestamp - firstTimestamp) : 'pending',
            type: resourceTypeFilter(event, previous, payload, response),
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
            mimeType: response ? response.mimeType : previous?.mimeType ?? null,
            protocol: response ? response.protocol : previous?.protocol ?? null,
            responseTimestamp: previous?.responseTimestamp ?? (response ? timestamp : null),
            errorCode: versioned && event.error_code !== 0 ? event.error_code : previous?.errorCode ?? 0,
            loaderObserved,
            initiatorBits,
            initiator: initiatorBits & 2 ? 'worker' : initiatorBits & 1 ? 'renderer' : initiatorBits & 4 && loaderObserved ? 'browser' : null,
            mainFrame: Boolean(previous?.mainFrame) || (versioned && event.type === 'request_started' && event.resource_type === 0)
          });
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
        for (const row of rows) row.watch = requestWatchMatch(row.details);
        // A walked initiator stack tells script starts from parser starts (protocol/native-network-v3.md).
        for (const row of rows) {
          // A navigation script started names its renderer stack.
          if (row.details.some(event => event.type === 'navigation_initiator_link')) {
            row.initiator = 'script';
            continue;
          }
          if (row.initiator !== 'renderer') continue;
          const stack = row.details.find(event => event.type === 'request_initiator_stack');
          const stackState = typeof stack?.payload === 'string' ? Number.parseInt(stack.payload.slice(8, 10), 16) : 0;
          // Version 3 names the thread whose isolate walked it: 2-4 are workers.
          const thread = typeof stack?.payload === 'string' && stack.payload.startsWith('03')
            ? Number.parseInt(stack.payload.slice(160, 162), 16) : 0;
          if (thread >= 2 && thread <= 4 && stackState !== 3) {
            row.initiator = stackState === 2 ? 'worker_loader' : stackState === 6 ? 'worker_unwalked' : 'worker_script';
          }
          else if ([1, 4, 5].includes(stackState)) row.initiator = 'script';
          else if (stackState === 2) row.initiator = 'parser';
        }
        return rows;
      }

      function decodeVmFinding(event) {
        if (event.protocol_version < 2 || event.category !== 'vm' ||
            event.type !== 'vm_finding' || event.payload_size !== 128 ||
            event.payload_truncated) return null;
        const bytes = bytesFromHex(event.payload);
        if (bytes.length !== 128) return null;
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const kindCode = bytes[4];
        const runtimeCode = bytes[5];
        const confidenceCode = bytes[6];
        const flags = bytes[7];
        const labelSize = view.getUint16(8, true);
        const observedCount = view.getUint32(12, true);
        const totalCount = view.getUint32(16, true);
        const sourceOffset = view.getBigUint64(56, true);
        const sourceSize = view.getBigUint64(64, true);
        const findingId = view.getBigUint64(24, true);
        const investigationId = view.getBigUint64(32, true);
        if (view.getUint16(0, true) !== 1 || view.getUint16(2, true) !== 128 ||
            !vmKinds.has(kindCode) || !vmHostRuntimes.has(runtimeCode) ||
            !vmConfidences.has(confidenceCode) || (flags & ~0x0f) !== 0 ||
            labelSize === 0 || labelSize > 40 || view.getUint16(10, true) !== 0 ||
            view.getUint32(20, true) !== 0 || findingId === 0n || investigationId === 0n) return null;
        const isCoverage = kindCode === 6;
        if (isCoverage ? totalCount === 0 || observedCount > totalCount : observedCount !== 0 || totalCount !== 0) return null;
        const hasSourceRange = Boolean(flags & 1);
        if (hasSourceRange ? sourceSize === 0n : sourceOffset !== 0n || sourceSize !== 0n) return null;
        if (hasSourceRange && sourceOffset + sourceSize > uint64Max) return null;
        if (hasSourceRange && integerText(event, 'artifact_id') === '0') return null;
        const labelBytes = bytes.slice(72, 72 + labelSize);
        if ([...labelBytes].some(byte => byte < 0x20 || byte > 0x7e) ||
            bytes.slice(72 + labelSize, 112).some(byte => byte !== 0) ||
            bytes.slice(112).some(byte => byte !== 0)) return null;
        const flagNames = [
          [1, 'source range'], [2, 'partial'], [4, 'dynamic'], [8, 'nested']
        ].filter(([mask]) => flags & mask).map(([, name]) => name);
        return {
          findingId: String(findingId),
          investigationId: String(investigationId),
          subjectId: String(view.getBigUint64(40, true)),
          relatedSubjectId: String(view.getBigUint64(48, true)),
          kind: vmKinds.get(kindCode),
          hostRuntime: vmHostRuntimes.get(runtimeCode),
          confidence: vmConfidences.get(confidenceCode),
          flags: flagNames,
          label: String.fromCharCode(...labelBytes),
          observedCount,
          totalCount,
          sourceOffset: String(sourceOffset),
          sourceSize: String(sourceSize),
          sourceArtifactId: integerText(event, 'artifact_id'),
          sequenceNumber: integerText(event, 'sequence_number'),
          parentEventId: integerText(event, 'parent_event_id'),
          monotonicTimeNs: integerText(event, 'monotonic_time_ns'),
          processId: event.process_id,
          threadId: event.thread_id
        };
      }

      function vmFindingsFromEvents(events) {
        const findings = [];
        let malformedCount = 0;
        events.filter(event => event.category === 'vm' && event.type === 'vm_finding').forEach(event => {
          const finding = decodeVmFinding(event);
          if (finding) findings.push(finding); else malformedCount += 1;
        });
        return { findings, malformedCount };
      }

      function isVmExactEventReference(reference) {
        return vmWorkspaceExact(reference, ['session_id', 'process_id', 'sequence_number']) &&
          isCanonicalInteger(reference.session_id, 1n, uint64Max) &&
          isSafeIntegerInRange(reference.process_id, 1, 0xffffffff) &&
          isCanonicalInteger(reference.sequence_number, 1n, uint64Max);
      }

      function isVmRequestSelection(selection) {
        return vmWorkspaceExact(selection, ['kind', 'request_id', 'root_event', 'edge_semantics']) &&
          selection.kind === 'request' && selection.edge_semantics === 'exact-captured-response-body' &&
          isCanonicalInteger(selection.request_id, 1n, uint64Max) && isVmExactEventReference(selection.root_event);
      }

      function vmRequestSelectionKey(selection) {
        return selection ? JSON.stringify([selection.request_id, selection.root_event.session_id,
          selection.root_event.process_id, selection.root_event.sequence_number]) : null;
      }

      function vmRequestSelection(requests, selectedId) {
        const candidates = requests.filter(request => request.id === selectedId);
        const request = candidates.length === 1 ? candidates[0] : null;
        if (request?.origin !== 'live') return null;
        // Only the actual retained row's unique native start establishes a root.
        // Latest lifecycle events and bare row IDs do not.
        const roots = (request.events ?? []).filter(event => event.type === 'request_started');
        if (roots.length !== 1) return null;
        const root = roots[0];
        if (![2, 3].includes(root.protocol_version) || root.category !== 'network') return null;
        const selection = {kind: 'request', request_id: root.request_id,
          root_event: {session_id: root.session_id, process_id: root.process_id, sequence_number: root.sequence_number},
          edge_semantics: 'exact-captured-response-body'};
        return isVmRequestSelection(selection) ? selection : null;
      }

      function isVmExactRequestLink(link) {
        if (!vmWorkspaceExact(link, ['request_id', 'root_event', 'response_event', 'capture_event', 'relation']) ||
            link.relation !== 'captured-response-body' || !isCanonicalInteger(link.request_id, 1n, uint64Max) ||
            ![link.root_event, link.response_event, link.capture_event].every(isVmExactEventReference)) return false;
        return [link.response_event, link.capture_event].every(event =>
          event.session_id === link.root_event.session_id && event.process_id === link.root_event.process_id) &&
          BigInt(link.root_event.sequence_number) < BigInt(link.response_event.sequence_number) &&
          BigInt(link.response_event.sequence_number) < BigInt(link.capture_event.sequence_number);
      }

      function vmAnalysisMatchesSelection(document, selection) {
        if (!selection) return document.selection === undefined;
        if (!isVmRequestSelection(document.selection) ||
            vmRequestSelectionKey(document.selection) !== vmRequestSelectionKey(selection)) return false;
        // Mixed-runtime conclusions cannot inherit an exact join from one constituent.
        return document.mixed_findings.length === 0 && document.results.every(result =>
          vmWorkspaceDigest(result.artifact_sha256) && result.exact_request_links?.some(link => link.request_id === selection.request_id &&
            vmRequestSelectionKey({request_id: link.request_id, root_event: link.root_event}) === vmRequestSelectionKey(selection)));
      }

      function vmSourceArtifactForFinding(artifacts, finding, selection = null) {
        if (!finding) return null;
        // Sources navigation resolves by artifact ID, so an ID collision must
        // fail before filtering by session/hash could hide the other record.
        const candidates = artifacts.filter(artifact => artifact.artifact_id === finding.sourceArtifactId);
        const artifact = candidates.length === 1 ? candidates[0] : null;
        return artifact && (!selection || (artifact.session_id === selection.root_event.session_id &&
          artifact.sha256 === finding.analysis?.artifact_sha256)) ? artifact : null;
      }

      function vmVisibleFindings(targetState) {
        return [...targetState.lastValidAnalysisFindings,
          ...(targetState.vmAnalysisSelection ? [] : targetState.eventVmFindings)];
      }

      function isVmAnalysisObservation(observation) {
        return isPlainObject(observation) &&
          typeof observation.rule_id === 'string' && observation.rule_id.length > 0 &&
          typeof observation.family === 'string' && observation.family.length > 0 &&
          isSafeIntegerInRange(observation.weight, 0, 100) &&
          isPlainObject(observation.coordinate) &&
          isSafeIntegerInRange(observation.coordinate.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
          isSafeIntegerInRange(observation.coordinate.byte_size, 1, Number.MAX_SAFE_INTEGER) &&
          typeof observation.detail === 'string';
      }

      // Frame context is counted, never listed: get_events with events_filter
      // lists the records, so a busy frame never grows a result.
      function isVmRuntimeContext(context) {
        const id = value => isCanonicalInteger(value, 0n, uint64Max);
        const count = value => isSafeIntegerInRange(value, 0, Number.MAX_SAFE_INTEGER);
        const filter = context?.events_filter;
        return isPlainObject(context) && id(context.session_id) && id(context.navigation_id) && id(context.frame_id) &&
          ['available', 'unavailable'].includes(context.frame_attribution) &&
          (context.frame_attribution === 'unavailable') === (context.frame_id === '0') &&
          count(context.request_records) && Array.isArray(context.signal_records) &&
          context.signal_records.every(signal => isPlainObject(signal) && typeof signal.rule_id === 'string' &&
            signal.rule_id.length > 0 && count(signal.observed) && count(signal.correlated)) &&
          isPlainObject(filter) && id(filter.session_id) && Object.entries(filter).every(([key, value]) =>
            ['session_id', 'navigation_id', 'frame_id', 'artifact_id'].includes(key) && id(value));
      }

      function isVmAnalysisResult(result) {
        if (!isPlainObject(result) || !isCanonicalInteger(result.artifact_id, 0n, uint64Max) ||
            (result.artifact_sha256 !== undefined && !vmWorkspaceDigest(result.artifact_sha256)) ||
            (result.exact_request_links !== undefined && (!Array.isArray(result.exact_request_links) ||
              result.exact_request_links.length > 1 || !result.exact_request_links.every(isVmExactRequestLink))) ||
            !['javascript', 'webassembly', 'unknown'].includes(result.runtime) ||
            !['complete', 'partial', 'failed'].includes(result.status)) return false;
        if (result.status === 'failed') {
          return isPlainObject(result.error) && typeof result.error.code === 'string' &&
            isPlainObject(result.coverage) && result.coverage.complete === false;
        }
        if (!['javascript', 'webassembly'].includes(result.runtime)) return false;
        return typeof result.finding_id === 'string' && /^[0-9a-f]{24}$/.test(result.finding_id) &&
          ['none', 'candidate', 'likely-vm'].includes(result.tier) &&
          isSafeIntegerInRange(result.vm_score, 0, 500) &&
          isSafeIntegerInRange(result.anti_bot_score, 0, 100) &&
          Array.isArray(result.evidence_families) && result.evidence_families.every(value => typeof value === 'string') &&
          Array.isArray(result.observations) && result.observations.every(isVmAnalysisObservation) &&
          isVmRuntimeContext(result.runtime_context) &&
          isPlainObject(result.coverage) && typeof result.coverage.complete === 'boolean';
      }

      // A findings view lists failures and VM-like tiers and counts the rest.
      function isVmResultsView(view, results) {
        return isPlainObject(view) && Object.keys(view).length === 3 && view.kind === 'findings' &&
          view.listed_results === results.length && isSafeIntegerInRange(view.omitted_results, 0, Number.MAX_SAFE_INTEGER) &&
          results.every(result => result.tier !== 'none');
      }

      function isVmAnalysisDocument(document) {
        return isPlainObject(document) && document.contract_version === 1 &&
          document.document_kind === 'vm-analysis' &&
          (document.selection === undefined || isVmRequestSelection(document.selection)) &&
          (document.results_view === undefined ||
            (Array.isArray(document.results) && isVmResultsView(document.results_view, document.results))) &&
          (document.capture_mode === undefined || vmWorkspaceMode(document.capture_mode)) &&
          (document.inputs?.capture_provenance_digest === undefined ||
            document.inputs.capture_provenance_digest === null ||
            (typeof document.inputs.capture_provenance_digest === 'string' &&
             /^[0-9a-f]{64}$/.test(document.inputs.capture_provenance_digest))) &&
          typeof document.document_digest === 'string' && /^[0-9a-f]{64}$/.test(document.document_digest) &&
          typeof document.profile_digest === 'string' && /^[0-9a-f]{64}$/.test(document.profile_digest) &&
          isPlainObject(document.profile) && document.profile.profile_id === 'anti-bot-vm-detection-v1' &&
          isPlainObject(document.input_coverage) && typeof document.input_coverage.complete === 'boolean' &&
          Array.isArray(document.input_coverage.omissions) &&
          Array.isArray(document.results) && document.results.every(isVmAnalysisResult) &&
          Array.isArray(document.mixed_findings) &&
          document.mixed_findings.every(finding => isPlainObject(finding) &&
            typeof finding.finding_id === 'string' && /^[0-9a-f]{24}$/.test(finding.finding_id) &&
            finding.runtime === 'mixed' && ['candidate', 'likely-vm'].includes(finding.tier) &&
            Array.isArray(finding.artifact_ids) && finding.artifact_ids.length === 2 &&
            finding.artifact_ids.every(id => isCanonicalInteger(id, 0n, uint64Max)));
      }

      function vmFindingsFromAnalysis(document) {
        const investigationId = `analysis:${document.document_digest.slice(0, 12)}`;
        const findings = document.results
          .filter(result => result.status !== 'failed' && result.tier !== 'none')
          .map(result => ({
            findingId: `analysis:${result.finding_id}:artifact:${result.artifact_id}`,
            investigationId,
            kind: 'hypothesis',
            hostRuntime: result.runtime === 'javascript' ? 'JavaScript' : 'WebAssembly',
            confidence: result.tier,
            label: result.tier === 'likely-vm' ? 'Likely VM from deterministic analysis' : 'VM candidate from deterministic analysis',
            sourceArtifactId: result.artifact_id,
            sourceOffset: '0', sourceSize: '0', flags: result.status === 'partial' ? ['partial'] : [],
            subjectId: '0', relatedSubjectId: '0', sequenceNumber: 'derived', parentEventId: '0',
            monotonicTimeNs: 'cold path', processId: 0, threadId: 0,
            analysis: result
          }));
        document.mixed_findings.forEach(result => findings.push({
          findingId: `analysis:${result.finding_id}:artifacts:${JSON.stringify(result.artifact_ids)}`,
          investigationId,
          kind: 'hypothesis', hostRuntime: 'mixed', confidence: result.tier,
          label: result.tier === 'likely-vm' ? 'Likely mixed JavaScript/WASM VM' : 'Mixed runtime VM candidate',
          sourceArtifactId: result.artifact_ids[0], sourceOffset: '0', sourceSize: '0', flags: [],
          subjectId: '0', relatedSubjectId: '0', sequenceNumber: 'derived', parentEventId: '0',
          monotonicTimeNs: 'cold path', processId: 0, threadId: 0,
          analysis: result
        }));
        return findings.sort((left, right) => (right.analysis?.vm_score ?? 0) - (left.analysis?.vm_score ?? 0));
      }

      // A failed analysis is listed in every view but is never a finding, so
      // VM Lab counts failures by error code. Counted once per document.
      const vmAnalysisFailureNotices = new WeakMap();
      function vmAnalysisFailureNotice(document) {
        if (!document) return '';
        if (!vmAnalysisFailureNotices.has(document)) {
          const codes = new Map();
          for (const result of document.results) {
            if (result.status === 'failed') codes.set(result.error.code, (codes.get(result.error.code) ?? 0) + 1);
          }
          let total = 0;
          for (const count of codes.values()) total += count;
          const byCode = [...codes].sort((left, right) => right[1] - left[1] || (left[0] < right[0] ? -1 : 1))
            .map(([code, count]) => `${code} ${RebEvidenceChips.formatCount(count)}`).join(', ');
          vmAnalysisFailureNotices.set(document, total === 0 ? ''
            : `${RebEvidenceChips.formatCount(total)} ${total === 1 ? 'artifact' : 'artifacts'} could not be analyzed (${byCode}).`);
        }
        return vmAnalysisFailureNotices.get(document);
      }

      function hasOnlyKeys(value, allowed) {
        return Object.keys(value).every(key => allowed.has(key));
      }

      function isVmOpcodeCoordinate(coordinate) {
        return isPlainObject(coordinate) &&
          hasOnlyKeys(coordinate, new Set(['byte_offset', 'byte_size'])) &&
          isSafeIntegerInRange(coordinate.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
          isSafeIntegerInRange(coordinate.byte_size, 1, Number.MAX_SAFE_INTEGER);
      }

      // Closed, inert declarations. No string is evaluated or loaded as code.
      function vmWorkspaceExact(value, keys) {
        return isPlainObject(value) && Object.keys(value).length === keys.length &&
          hasOnlyKeys(value, new Set(keys));
      }

      function vmEffectIdentifier(value) {
        return typeof value === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(value);
      }

      function isVmOpcodeEffect(effect) {
        if (!vmWorkspaceExact(effect, ['effect_id', 'evidence_class', 'operation', 'instruction_size',
          'operand_layout', 'reads', 'writes', 'flow', 'atomic_group', 'superoperator']) ||
          !vmEffectIdentifier(effect.effect_id) ||
          !['inferred', 'observed', 'contradicted', 'unknown'].includes(effect.evidence_class) ||
          !['constant', 'add_modulo_2_64', 'add', 'load', 'store', 'branch_zero', 'branch_nonzero',
            'jump', 'call', 'return', 'halt', 'unknown'].includes(effect.operation) ||
          !(effect.instruction_size === null || isSafeIntegerInRange(effect.instruction_size, 1, 65)) ||
          !Array.isArray(effect.operand_layout) || effect.operand_layout.length > 8) return false;
        const operands = new Map();
        for (const operand of effect.operand_layout) {
          if (!vmWorkspaceExact(operand, ['name', 'kind', 'byte_offset', 'byte_size']) ||
            !vmEffectIdentifier(operand.name) || operands.has(operand.name) ||
            !['immediate', 'register', 'stack', 'address', 'target'].includes(operand.kind) ||
            !((operand.byte_offset === null && operand.byte_size === null) ||
              (isSafeIntegerInRange(operand.byte_offset, 1, 64) && [1, 2, 4, 8].includes(operand.byte_size) &&
                effect.instruction_size !== null && operand.byte_offset + operand.byte_size <= effect.instruction_size))) return false;
          operands.set(operand.name, operand);
        }
        const used = new Set();
        for (const operand of operands.values()) {
          if (operand.byte_offset === null) continue;
          for (let offset = operand.byte_offset; offset < operand.byte_offset + operand.byte_size; offset++) {
            if (used.has(offset)) return false;
            used.add(offset);
          }
        }
        const nullableU64 = value => value === null || isCanonicalInteger(value, 0n, uint64Max);
        const cell = value => vmWorkspaceExact(value, ['space', 'index', 'operand', 'value']) &&
          ['register', 'stack', 'memory'].includes(value.space) && nullableU64(value.index) && nullableU64(value.value) &&
          (value.operand === null || operands.has(value.operand)) && !(value.index !== null && value.operand !== null);
        if (![effect.reads, effect.writes].every(rows => Array.isArray(rows) && rows.length <= 16 && rows.every(cell))) return false;
        const flow = effect.flow;
        if (!vmWorkspaceExact(flow, ['kind', 'target_operand', 'target_offset']) ||
          !['next', 'branch', 'jump', 'call', 'return', 'halt', 'unknown'].includes(flow.kind) ||
          !(flow.target_offset === null || isSafeIntegerInRange(flow.target_offset, 0, 0xffffffff)) ||
          !(flow.target_operand === null || ['address', 'target'].includes(operands.get(flow.target_operand)?.kind)) ||
          (flow.target_offset !== null && flow.target_operand !== null) ||
          (!['branch', 'jump', 'call'].includes(flow.kind) && (flow.target_offset !== null || flow.target_operand !== null))) return false;
        const expectedFlow = {constant: 'next', add_modulo_2_64: 'next', add: 'next', load: 'next', store: 'next',
          branch_zero: 'branch', branch_nonzero: 'branch', jump: 'jump', call: 'call', return: 'return', halt: 'halt'};
        if (expectedFlow[effect.operation] && expectedFlow[effect.operation] !== flow.kind) return false;
        const span = value => value === null || (vmWorkspaceExact(value, ['byte_offset', 'byte_size']) &&
          isSafeIntegerInRange(value.byte_offset, 0, 65535) && isSafeIntegerInRange(value.byte_size, 1, 65536) &&
          value.byte_offset + value.byte_size <= 65536);
        return span(effect.atomic_group) && span(effect.superoperator);
      }

      function isVmOpcodeEffects(effects) {
        return Array.isArray(effects) && effects.length <= 8 && effects.every(isVmOpcodeEffect) &&
          new Set(effects.map(effect => effect.effect_id)).size === effects.length;
      }

      function vmUniqueWorkspaceEffect(handler) {
        const effects = handler.effects ?? [];
        const canonical = value => value && typeof value === 'object'
          ? Array.isArray(value) ? value.map(canonical)
            : Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])])) : value;
        const meaning = effect => {
          const {effect_id: ignoredId, evidence_class: ignoredClass, ...body} = effect;
          return JSON.stringify(canonical(body));
        };
        if (effects.some(effect => effect.evidence_class === 'contradicted')) return null;
        const known = effects.filter(effect => ['inferred', 'observed'].includes(effect.evidence_class) && effect.operation !== 'unknown');
        return known.length && known.every(effect => meaning(effect) === meaning(known[0])) ? known[0] : null;
      }

      // Validation looks rows up by key once per row, handler or claim. These
      // lookups are built once per workspace on first use, so validation stays
      // linear however many handlers, sites, rows and claims a workspace lists.
      // isVmOpcodeWorkspace drops them before and after it runs, so they never
      // outlive the document state they were built from.
      const vmWorkspaceIndexes = new WeakMap();
      function vmIndexed(workspace, name, build) {
        let index = vmWorkspaceIndexes.get(workspace);
        if (index === undefined) {
          index = new Map();
          vmWorkspaceIndexes.set(workspace, index);
        }
        if (!index.has(name)) index.set(name, build());
        return index.get(name);
      }
      // The first row of each key, as Array.find would return it.
      function vmFirstByKey(rows, key) {
        const first = new Map();
        for (const row of rows) {
          const value = key(row);
          if (!first.has(value)) first.set(value, row);
        }
        return first;
      }
      // Every row of each key, in list order.
      function vmGroupByKey(rows, key) {
        const groups = new Map();
        for (const row of rows) {
          const value = key(row);
          const group = groups.get(value);
          if (group) group.push(row);
          else groups.set(value, [row]);
        }
        return groups;
      }
      function vmHandlersOfOpcode(workspace, opcode) {
        return vmIndexed(workspace, 'handlers-by-opcode', () => vmGroupByKey(workspace.handlers, handler => handler.opcode)).get(opcode) ?? [];
      }
      function vmInventorySite(workspace, offset) {
        const candidates = workspace.dispatch_inventory?.candidates;
        return candidates && vmIndexed(workspace, 'inventory-sites', () => vmFirstByKey(candidates, site => site.byte_offset)).get(offset);
      }
      function vmClassifiedSite(workspace, offset) {
        const sites = workspace.dispatch_classification?.sites;
        return sites && vmIndexed(workspace, 'classified-sites', () => vmFirstByKey(sites, site => site.location.byte_offset)).get(offset);
      }

      function isVmByteCoverage(coverage, snapshots, handlers, unknowns) {
        if (!vmWorkspaceExact(coverage, ['complete', 'handler_count', 'retained_snapshot_bytes', 'characterized_bytes',
          'uncharacterized_bytes', 'attributions', 'omissions']) || typeof coverage.complete !== 'boolean' ||
          coverage.handler_count !== handlers.length ||
          // Producers before 2.21.0 counted at most 16 snapshot windows, 4096
          // attributions and 256 omissions; every one is kept since.
          !['retained_snapshot_bytes', 'characterized_bytes', 'uncharacterized_bytes'].every(key =>
            isSafeIntegerInRange(coverage[key], 0, Number.MAX_SAFE_INTEGER)) || !Array.isArray(coverage.attributions) ||
          !Array.isArray(coverage.omissions) ||
          !coverage.omissions.every(row => isPlainObject(row) && hasOnlyKeys(row, new Set(['reason', 'detail'])) &&
            isBoundedText(row.reason, 80) && row.reason.length > 0 &&
            (row.detail === undefined || (isBoundedText(row.detail, 240) && row.detail.length > 0)))) return false;
        const previews = new Map();
        let truncated = false;
        for (const snapshot of snapshots) {
          if (previews.has(snapshot.artifact_id)) return false;
          const count = typeof snapshot.preview_hex === 'string' ? snapshot.preview_hex.length / 2 : 0;
          if (count > snapshot.byte_count) return false;
          previews.set(snapshot.artifact_id, {mask: new Uint8Array(count), hex: snapshot.preview_hex});
          truncated ||= snapshot.truncated === true || snapshot.byte_count > count || snapshot.preview_hex === null;
        }
        const starts = new Map(), occupied = new Map();
        const position = (artifact, offset) => `${artifact}:${offset}`;
        const handlerOf = vmFirstByKey(handlers.filter(row => row.state !== 'unknown'), row => row.opcode);
        for (const range of coverage.attributions) {
          if (!vmWorkspaceExact(range, ['artifact_id', 'byte_offset', 'byte_size', 'opcode', 'kind', 'evidence_class'])) return false;
          const image = previews.get(range.artifact_id);
          const handler = handlerOf.get(range.opcode);
          const effect = handler && vmUniqueWorkspaceEffect(handler);
          if (!image || !effect || !isSafeIntegerInRange(range.byte_offset, 0, 4095) ||
            !isSafeIntegerInRange(range.byte_size, 1, 4096) || range.byte_offset + range.byte_size > image.mask.length ||
            !isSafeIntegerInRange(range.opcode, 0, 255) || !['opcode', 'operand'].includes(range.kind) ||
            range.evidence_class !== effect.evidence_class || effect.instruction_size === null) return false;
          if (range.kind !== 'opcode') continue;
          const start = position(range.artifact_id, range.byte_offset);
          if (range.byte_size !== 1 || range.byte_offset + effect.instruction_size > image.mask.length ||
            parseInt(image.hex.slice(range.byte_offset * 2, range.byte_offset * 2 + 2), 16) !== range.opcode) return false;
          if (starts.has(start) && starts.get(start).opcode !== range.opcode) return false;
          starts.set(start, {opcode: range.opcode, effect});
          for (let offset = range.byte_offset; offset < range.byte_offset + effect.instruction_size; offset++) {
            const cell = position(range.artifact_id, offset);
            if (occupied.has(cell) && occupied.get(cell) !== start) return false;
            occupied.set(cell, start);
          }
        }
        for (const range of coverage.attributions) {
          const image = previews.get(range.artifact_id);
          if (range.kind === 'operand') {
            const effect = vmUniqueWorkspaceEffect(handlerOf.get(range.opcode));
            if (!effect.operand_layout.some(operand => operand.byte_size === range.byte_size && operand.byte_offset !== null &&
                starts.get(position(range.artifact_id, range.byte_offset - operand.byte_offset))?.opcode === range.opcode)) return false;
          }
          image.mask.fill(1, range.byte_offset, range.byte_offset + range.byte_size);
        }
        let retained = 0, characterized = 0;
        for (const {mask} of previews.values()) {
          retained += mask.length;
          for (const byte of mask) characterized += byte;
        }
        return coverage.retained_snapshot_bytes === retained && coverage.characterized_bytes === characterized &&
          coverage.uncharacterized_bytes === retained - characterized &&
          (!coverage.complete || (retained > 0 && retained === characterized && coverage.omissions.length === 0 &&
            unknowns.length === 0 && !truncated));
      }

      function vmInstructionSuccessors(effect, hex, offset) {
        let target = effect.flow.target_offset;
        if (effect.flow.target_operand !== null) {
          const operand = effect.operand_layout.find(row => row.name === effect.flow.target_operand);
          target = null;
          if (operand?.byte_offset !== null && operand?.byte_size !== null) {
            let value = 0n;
            for (let index = operand.byte_size - 1; index >= 0; index--) {
              const byte = parseInt(hex.slice((offset + operand.byte_offset + index) * 2,
                (offset + operand.byte_offset + index) * 2 + 2), 16);
              if (!Number.isInteger(byte)) return null;
              value = value * 256n + BigInt(byte);
            }
            if (value <= 0xffffffffn) target = Number(value);
          }
        }
        const next = offset + effect.instruction_size;
        switch (effect.flow.kind) {
          case 'next': return [['fallthrough', next]];
          case 'branch': return [['branch_taken', target], ['branch_not_taken', next]];
          case 'jump': return [['jump', target]];
          case 'call': return [['call', target], ['call_continuation', next]];
          case 'halt': return [];
          case 'return': return [['return', null]];
          default: return [['unknown', null]];
        }
      }

      function isVmInstructionTraversal(traversal, snapshots, handlers) {
        // Producers before 2.21.0 walked at most 16 snapshots and kept 4096
        // instructions, 8192 edges and 256 frontier rows; every one is kept since.
        if (!vmWorkspaceExact(traversal, ['entry_offsets', 'instructions', 'edges', 'frontier', 'complete']) ||
          typeof traversal.complete !== 'boolean' || !Array.isArray(traversal.entry_offsets) ||
          !Array.isArray(traversal.instructions) || !Array.isArray(traversal.edges) || !Array.isArray(traversal.frontier)) return false;
        const images = new Map(snapshots.map(snapshot => [snapshot.artifact_id, snapshot.preview_hex]));
        const key = (artifact, offset) => `${artifact}:${offset}`;
        const instructions = new Map(), occupied = new Set(), expectedEdges = new Set();
        const handlersOf = vmGroupByKey(handlers, handler => handler.opcode);
        for (const row of traversal.instructions) {
          if (!vmWorkspaceExact(row, ['artifact_id', 'byte_offset', 'byte_size', 'opcode', 'effect_id'])) return false;
          const preview = images.get(row.artifact_id);
          const effect = (handlersOf.get(row.opcode) ?? [])
            .map(vmUniqueWorkspaceEffect).find(candidate => candidate?.effect_id === row.effect_id);
          if (typeof preview !== 'string' || !isSafeIntegerInRange(row.byte_offset, 0, 4095) ||
            !isSafeIntegerInRange(row.byte_size, 1, 65) || row.byte_offset + row.byte_size > preview.length / 2 ||
            !isSafeIntegerInRange(row.opcode, 0, 255) || parseInt(preview.slice(row.byte_offset * 2, row.byte_offset * 2 + 2), 16) !== row.opcode ||
            !effect || effect.instruction_size !== row.byte_size || instructions.has(key(row.artifact_id, row.byte_offset))) return false;
          for (let offset = row.byte_offset; offset < row.byte_offset + row.byte_size; offset++) {
            const cell = key(row.artifact_id, offset);
            if (occupied.has(cell)) return false;
            occupied.add(cell);
          }
          instructions.set(key(row.artifact_id, row.byte_offset), row);
          const successors = vmInstructionSuccessors(effect, preview, row.byte_offset);
          if (successors === null) return false;
          for (const [kind, target] of successors) expectedEdges.add(JSON.stringify([row.artifact_id, row.byte_offset, target, kind]));
        }
        const entries = new Set();
        for (const row of traversal.entry_offsets) {
          if (!vmWorkspaceExact(row, ['artifact_id', 'byte_offset']) || !images.has(row.artifact_id) ||
            !isSafeIntegerInRange(row.byte_offset, 0, 0xffffffff) || entries.has(key(row.artifact_id, row.byte_offset))) return false;
          entries.add(key(row.artifact_id, row.byte_offset));
        }
        const outgoing = new Map();
        for (const row of traversal.edges) {
          if (!vmWorkspaceExact(row, ['artifact_id', 'from_offset', 'to_offset', 'kind']) ||
            !instructions.has(key(row.artifact_id, row.from_offset)) ||
            !(row.to_offset === null || isSafeIntegerInRange(row.to_offset, 0, 0xffffffff)) ||
            !expectedEdges.delete(JSON.stringify([row.artifact_id, row.from_offset, row.to_offset, row.kind]))) return false;
          const from = key(row.artifact_id, row.from_offset);
          if (!outgoing.has(from)) outgoing.set(from, []);
          if (row.to_offset !== null) outgoing.get(from).push(key(row.artifact_id, row.to_offset));
        }
        if (expectedEdges.size) return false;
        const reachable = new Set(), pending = [...entries];
        while (pending.length) {
          const current = pending.pop();
          if (reachable.has(current)) continue;
          reachable.add(current);
          pending.push(...(outgoing.get(current) ?? []));
        }
        if ([...instructions.keys()].some(instruction => !reachable.has(instruction))) return false;
        const reasons = ['snapshot-unavailable', 'static-module-only', 'entry-unavailable', 'effect-unavailable', 'effect-contradiction',
          'unknown-opcode', 'unknown-target', 'snapshot-gap', 'past-snapshot', 'truncated-instruction',
          'overlapping-instruction', 'instruction-limit', 'frontier-limit', 'unsupported-layout'];
        if (!traversal.frontier.every(row => vmWorkspaceExact(row, ['artifact_id', 'byte_offset', 'reason']) &&
          (row.artifact_id === null || isCanonicalInteger(row.artifact_id, 0n, uint64Max)) &&
          (row.byte_offset === null || isSafeIntegerInRange(row.byte_offset, 0, 0xffffffff)) && reasons.includes(row.reason))) return false;
        const entered = new Set(traversal.entry_offsets.map(entry => entry.artifact_id));
        return !traversal.complete || (entries.size > 0 && traversal.frontier.length === 0 &&
          snapshots.every(snapshot => !snapshot.truncated && typeof snapshot.preview_hex === 'string' &&
            snapshot.byte_count === snapshot.preview_hex.length / 2 && entered.has(snapshot.artifact_id)) &&
          [...entries].every(entry => instructions.has(entry)) && traversal.edges.every(row =>
            row.to_offset !== null && instructions.has(key(row.artifact_id, row.to_offset))));
      }

      // Producers before 2.7.0 added physical and guest native counts into
      // sample_count. One br_table execution at an adapter site emits both, so
      // later producers keep each stream separate and sample_count holds only
      // dispatch report records.
      function vmProducerSumsNativeCounts(version) {
        const match = /^([0-9]+)\.([0-9]+)\.[0-9]+$/.exec(version);
        return match !== null && (Number(match[1]) < 2 || (Number(match[1]) === 2 && Number(match[2]) < 7));
      }

      function isVmOpcodeHandler(handler, summed = false) {
        if (!isPlainObject(handler) || !hasOnlyKeys(handler, new Set([
          'opcode', 'handler_index', 'state', 'source', 'label', 'operand_width', 'sample_count', 'notes', 'effects', 'native_wasm_sample_count', 'native_guest_sample_count'
        ])) || !(handler.opcode === null || isSafeIntegerInRange(handler.opcode, 0, 0xffffffff)) ||
          !['observed', 'inferred', 'correlated', 'unknown'].includes(handler.state) ||
          !isVmOpcodeCoordinate(handler.source) || !isVmOpcodeEffects(handler.effects)) return false;
        return (handler.handler_index === undefined || isSafeIntegerInRange(handler.handler_index, 0, 0xffffffff)) &&
          (handler.label === undefined || isBoundedText(handler.label, 80)) &&
          isSafeIntegerInRange(handler.operand_width, 0, 8) &&
          isSafeIntegerInRange(handler.sample_count, 0, Number.MAX_SAFE_INTEGER) && isBoundedText(handler.notes, 240) &&
          (handler.native_guest_sample_count === undefined || isSafeIntegerInRange(handler.native_guest_sample_count,1,summed ? handler.sample_count : Number.MAX_SAFE_INTEGER)) &&
          (handler.native_wasm_sample_count === undefined || isSafeIntegerInRange(handler.native_wasm_sample_count, 1, summed ? handler.sample_count : Number.MAX_SAFE_INTEGER)) &&
          (handler.opcode !== null || (handler.handler_index === undefined && handler.effects.length === 0 &&
            ((handler.state === 'unknown' && handler.sample_count === 0 && handler.native_wasm_sample_count === undefined) ||
             (handler.state === 'observed' && (handler.native_wasm_sample_count ?? 0) + (handler.native_guest_sample_count ?? 0) > 0 &&
              (summed ? (handler.native_wasm_sample_count ?? 0) + (handler.native_guest_sample_count ?? 0) === handler.sample_count : handler.sample_count === 0) &&
              /^br_table(?: f[0-9]+)? default$/.test(handler.label)))));
      }

      function isVmOpcodeSnapshot(snapshot) {
        return isPlainObject(snapshot) && hasOnlyKeys(snapshot, new Set([
          'artifact_id', 'origin', 'sha256', 'byte_count', 'preview_hex', 'truncated', 'unavailable_reason'
        ])) && isCanonicalInteger(snapshot.artifact_id, 0n, uint64Max) && ['runtime-typed-array','native-wasm-guest'].includes(snapshot.origin) &&
          (snapshot.sha256 === undefined || vmWorkspaceDigest(snapshot.sha256)) &&
          isSafeIntegerInRange(snapshot.byte_count, 0, Number.MAX_SAFE_INTEGER) &&
          (snapshot.preview_hex === null || (typeof snapshot.preview_hex === 'string' &&
            /^(?:[0-9a-f]{2})*$/.test(snapshot.preview_hex) && snapshot.preview_hex.length <= 8192)) &&
          typeof snapshot.truncated === 'boolean' && (snapshot.unavailable_reason === null ||
            (isBoundedText(snapshot.unavailable_reason, 240) && snapshot.unavailable_reason.length > 0));
      }

      function isVmCapturedModulePreview(preview, workspace) {
        return workspace.runtime === 'webassembly' && vmWorkspaceExact(preview, [
          'artifact_id', 'byte_offset', 'byte_count', 'preview_hex', 'truncated'
        ]) && preview.artifact_id === workspace.interpreter_artifact_id &&
          isSafeIntegerInRange(preview.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
          isSafeIntegerInRange(preview.byte_count, 1, Number.MAX_SAFE_INTEGER) &&
          Number.isSafeInteger(preview.byte_offset + preview.byte_count) &&
          workspace.handlers.some(handler => handler.source.byte_offset === preview.byte_offset && handler.source.byte_size === preview.byte_count) &&
          // The whole instruction since producer 2.21.0; earlier ones kept 4096 bytes.
          typeof preview.preview_hex === 'string' && /^(?:[0-9a-f]{2})+$/.test(preview.preview_hex) &&
          preview.preview_hex.length / 2 <= preview.byte_count &&
          preview.truncated === (preview.preview_hex.length / 2 < preview.byte_count);
      }

      function vmWorkspaceDigest(value) { return typeof value === 'string' && /^[0-9a-f]{64}$/.test(value); }
      function vmWorkspaceMode(value) { return ['native-stealth', 'cdp-attached', 'unknown'].includes(value); }
      function vmSampleEvent(value, caller = false) {
        return vmWorkspaceExact(value, ['session_id', 'process_id', 'sequence_number']) &&
          isCanonicalInteger(value.session_id, 1n, uint64Max) &&
          isCanonicalInteger(value.sequence_number, 1n, uint64Max) && (caller ? value.process_id === 0 : isSafeIntegerInRange(value.process_id, 1, 0xffffffff));
      }
      function vmSampleEventKey(value) { return `${value.session_id}:${value.process_id}:${value.sequence_number}`; }
      function isVmDispatchSample(sample, workspace) {
        const provenance = sample?.provenance;
        return vmWorkspaceExact(sample, ['event', 'instruction_pointer', 'instruction_pointer_units', 'opcode',
          'handler_index', 'sample_index', 'operand_count', 'finding_id', 'investigation_id',
          'interpreter_artifact_id', 'bytecode_artifact_id', 'invocation_id', 'invocation_event',
          ...(provenance === undefined ? [] : ['provenance'])]) &&
          (provenance === undefined || (vmWorkspaceExact(provenance, ['source', 'source_artifact_sha256', 'input_sha256']) &&
            provenance.source === 'caller-supplied' && provenance.source_artifact_sha256 === workspace.source_artifact_sha256 &&
            vmWorkspaceDigest(provenance.input_sha256) && sample.instruction_pointer_units === 'unknown' &&
            sample.invocation_id === null && sample.invocation_event === null && sample.bytecode_artifact_id === '0')) &&
          vmSampleEvent(sample.event, provenance !== undefined) && ['instruction_pointer', 'opcode', 'handler_index', 'sample_index']
            .every(key => isSafeIntegerInRange(sample[key], 0, 0xffffffff)) &&
          isSafeIntegerInRange(sample.operand_count, 0, 255) &&
          ['finding_id', 'investigation_id', 'interpreter_artifact_id'].every(key => isCanonicalInteger(sample[key], 1n, uint64Max)) &&
          isCanonicalInteger(sample.bytecode_artifact_id, 0n, uint64Max) &&
          sample.interpreter_artifact_id === workspace.interpreter_artifact_id &&
          ['byte-offset', 'instruction-index', 'unknown'].includes(sample.instruction_pointer_units) &&
          ((sample.invocation_id === null && sample.invocation_event === null && sample.instruction_pointer_units === 'unknown') ||
            (isCanonicalInteger(sample.invocation_id, 1n, uint64Max) && vmSampleEvent(sample.invocation_event) &&
              sample.invocation_event.session_id === sample.event.session_id && sample.invocation_event.process_id === sample.event.process_id &&
              BigInt(sample.invocation_event.sequence_number) < BigInt(sample.event.sequence_number)));
      }

      function vmStaticSiteEvidenceClass(site) {
        if (site.kind === 'call_indirect') return 'call-indirect-table';
        if (site.kind === 'br_table' && site.arm_count >= 32) return 'handler-table-candidate';
        if (site.kind === 'br_table') return 'cff-helper';
        return null;
      }

      // Samples prove a guest ISA only with real PC units and one handler.
      // Owned effects prove it only when the model is stack or register and a
      // known effect exists. Static arms and identifier spelling do not.
      // Producer 2.9.0 and later: a Wasm arm proves a guest opcode only at a
      // site the structural classification calls an interpreter candidate.
      function vmInterpreterArm(workspace, handler) {
        const classification = workspace.runtime === 'webassembly' ? workspace.dispatch_classification : undefined;
        if (classification === undefined) return true;
        return vmIndexed(workspace, 'interpreter-offsets', () => new Set(classification.sites
          .filter(site => site.role === 'interpreter-candidate').map(site => site.location.byte_offset)))
          .has(handler.source.byte_offset);
      }

      function vmGuestOpcodeIsaProven(workspace) {
        const uses = new Map();
        for (const handler of workspace.handlers) {
          if (handler.opcode !== null) uses.set(handler.opcode, (uses.get(handler.opcode) ?? 0) + 1);
        }
        if (workspace.samples.some(sample =>
          ['instruction-index', 'byte-offset'].includes(sample.instruction_pointer_units) &&
          uses.get(sample.opcode) === 1 &&
          vmHandlersOfOpcode(workspace, sample.opcode).some(handler => handler.state === 'observed' &&
            handler.sample_count > 0 && vmInterpreterArm(workspace, handler)))) return true;
        return ['stack', 'register'].includes(workspace.model) &&
          workspace.handlers.some(handler => vmUniqueWorkspaceEffect(handler));
      }

      function vmWorkspaceEvidenceClass(workspace) {
        if (vmGuestOpcodeIsaProven(workspace)) return 'guest-opcode-isa';
        const candidates = workspace.dispatch_inventory?.candidates;
        if (Array.isArray(candidates)) {
          const classes = candidates.map(site => site.evidence_class);
          if (classes.includes('handler-table-candidate')) return 'handler-table-candidate';
          if (classes.includes('call-indirect-table')) return 'call-indirect-table';
          if (classes.includes('cff-helper')) return 'cff-helper';
        }
        if (workspace.handlers.some(handler => handler.opcode !== null)) return 'handler-table-candidate';
        return null;
      }

      function vmSupportedMachineState(workspace) {
        let stack = false;
        let maxRegister = null;
        for (const handler of workspace.handlers) {
          for (const effect of handler.effects ?? []) {
            for (const cell of [...(effect.reads ?? []), ...(effect.writes ?? [])]) {
              if (cell.space === 'stack') stack = true;
              if (cell.space === 'register' && cell.index !== null && isCanonicalInteger(cell.index, 0n, 65535n)) {
                const index = Number(cell.index);
                if (maxRegister === null || index > maxRegister) maxRegister = index;
              }
            }
          }
        }
        if (!stack && maxRegister === null) return null;
        return {register_count: maxRegister === null ? null : maxRegister + 1, stack_observed: stack ? true : null};
      }

      function vmMachineStateMatches(workspace) {
        const supported = vmSupportedMachineState(workspace);
        if (supported === null) return workspace.machine_state === undefined;
        return vmWorkspaceExact(workspace.machine_state, ['register_count', 'stack_observed']) &&
          workspace.machine_state.register_count === supported.register_count &&
          workspace.machine_state.stack_observed === supported.stack_observed;
      }

      function isVmHandlerCluster(cluster) {
        return vmWorkspaceExact(cluster, ['target', 'selector_count', 'selectors']) &&
          isSafeIntegerInRange(cluster.target, 0, 4294967295) &&
          isSafeIntegerInRange(cluster.selector_count, 1, 4294967295) &&
          // Every selector since producer 2.21.0; earlier ones listed 32.
          Array.isArray(cluster.selectors) && cluster.selectors.length <= cluster.selector_count &&
          cluster.selectors.every(value => isSafeIntegerInRange(value, 0, 4294967295)) &&
          new Set(cluster.selectors).size === cluster.selectors.length;
      }

      // Every ranked table since producer 2.21.0; earlier ones kept 12.
      function isVmHandlerTables(tables) {
        if (!Array.isArray(tables) || tables.length === 0 || !tables.every(isVmHandlerTable)) return false;
        return true;
      }

      // Element rows from producer 2.9.0 and later list each active segment
      // with its evaluated placement, every one since 2.21.0 and at most 64
      // before; older documents omit the field.
      function isVmElementSegments(segments) {
        return Array.isArray(segments) && segments.every(segment =>
          vmWorkspaceExact(segment, ['segment_index', 'placement', 'offset', 'global_index', 'entry_count']) &&
          isSafeIntegerInRange(segment.segment_index, 0, 4294967295) &&
          ['placed', 'relative', 'out-of-range', 'unreached', 'unresolved'].includes(segment.placement) &&
          (['placed', 'out-of-range', 'unreached'].includes(segment.placement) ? isSafeIntegerInRange(segment.offset, 0, 4294967295) : segment.offset === null) &&
          (segment.placement === 'relative' ? isSafeIntegerInRange(segment.global_index, 0, 4294967295) : segment.global_index === null) &&
          isSafeIntegerInRange(segment.entry_count, 0, 4294967295));
      }

      function isVmHandlerTable(table) {
        const keys = ['kind', 'evidence_class', 'function_index', 'byte_offset', 'byte_size',
          'table_index', 'arm_count', 'entry_count', 'unique_target_count', 'default_target', 'clusters',
          'omitted_cluster_count'];
        if (isPlainObject(table) && table.segments !== undefined) {
          if (table.kind !== 'element' || !isVmElementSegments(table.segments)) return false;
          keys.push('segments');
          // Producers before 2.21.0 listed 64 segments and counted the rest.
          if (table.omitted_segment_count !== undefined) {
            if (!isSafeIntegerInRange(table.omitted_segment_count, 0, 4294967295) ||
              (table.omitted_segment_count > 0 && table.segments.length !== 64)) return false;
            keys.push('omitted_segment_count');
          }
        }
        if (!vmWorkspaceExact(table, keys) || !['br_table', 'call_indirect', 'element'].includes(table.kind) ||
          !isSafeIntegerInRange(table.omitted_cluster_count, 0, 4294967295) ||
          // Every cluster since producer 2.21.0; earlier ones listed 1024.
          !Array.isArray(table.clusters) || !table.clusters.every(isVmHandlerCluster)) return false;
        const counted = table.clusters.reduce((sum, cluster) => sum + cluster.selector_count, 0);
        if (table.kind === 'br_table') {
          const expected = table.arm_count >= 32 ? 'handler-table-candidate' : 'cff-helper';
          return table.evidence_class === expected &&
            isSafeIntegerInRange(table.function_index, 0, Number.MAX_SAFE_INTEGER) &&
            isSafeIntegerInRange(table.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
            isSafeIntegerInRange(table.byte_size, 1, 16777216) &&
            table.table_index === null &&
            isSafeIntegerInRange(table.arm_count, 0, 4294967295) &&
            table.entry_count === table.arm_count &&
            isSafeIntegerInRange(table.unique_target_count, 0, 4294967295) &&
            isSafeIntegerInRange(table.default_target, 0, 4294967295) &&
            table.clusters.length + table.omitted_cluster_count === table.unique_target_count &&
            (table.omitted_cluster_count === 0 ? counted === table.arm_count : counted <= table.arm_count);
        }
        if (table.kind === 'call_indirect') {
          return table.evidence_class === 'call-indirect-table' &&
            isSafeIntegerInRange(table.function_index, 0, Number.MAX_SAFE_INTEGER) &&
            isSafeIntegerInRange(table.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
            isSafeIntegerInRange(table.byte_size, 1, 16777216) &&
            (table.table_index === null || isSafeIntegerInRange(table.table_index, 0, 4294967295)) &&
            table.arm_count === null && table.entry_count === null && table.unique_target_count === null &&
            table.default_target === null && table.clusters.length === 0 && table.omitted_cluster_count === 0;
        }
        return table.evidence_class === 'call-indirect-table' &&
          table.function_index === null && table.byte_offset === null && table.byte_size === null &&
          isSafeIntegerInRange(table.table_index, 0, 4294967295) &&
          table.arm_count === null &&
          isSafeIntegerInRange(table.entry_count, 0, 4294967295) &&
          isSafeIntegerInRange(table.unique_target_count, 0, 4294967295) &&
          table.default_target === null &&
          table.clusters.length + table.omitted_cluster_count === table.unique_target_count &&
          (table.omitted_cluster_count === 0 ? counted === table.entry_count : counted <= table.entry_count);
      }

      const vmDispatchKinds = ['switch_on_value', 'handler_table', 'compare_chain', 'export_per_role', 'threaded', 'unknown'];
      const vmSelectorSources = ['cursor_index', 'cursor_pointer', 'frame_slot', 'call_argument', 'handler_address', 'constant', 'unknown'];
      const vmDispatchInstructions = ['br_table', 'call_indirect', 'return_call_indirect', 'i32.eq ladder', 'export', 'switch', 'indexed call', 'aliased call', 'if ladder', 'self call'];

      // The role is derived from the three axes; a document cannot assert it.
      function vmDispatchRole(site) {
        const selects = ['switch_on_value', 'handler_table', 'compare_chain'].includes(site.dispatch_kind);
        // A threaded dispatch interprets when its next-handler index is a
        // cursor fetch re-derived each step.
        const interprets = selects || site.dispatch_kind === 'threaded';
        // A text or argument scan reads characters, and a switch on a
        // second-level lookup is a walk; neither fetches opcodes. A handler
        // table, threaded or not, reads its handler through one lookup.
        const text = ['string', 'arguments'].includes(site.buffer_kind);
        const lookup = site.selector?.through_lookup === true &&
          !['handler_table', 'threaded'].includes(site.dispatch_kind);
        if (interprets && site.repeats === 'loop' && ['cursor_index', 'cursor_pointer', 'frame_slot'].includes(site.selector_source) &&
          !text && !lookup) return 'interpreter-candidate';
        if (selects && site.repeats === 'once' && site.selector_source === 'call_argument') return 'multiplexer';
        return 'other';
      }

      // Producers since detector 1.10.0 record where the native JavaScript
      // dispatch probe anchors a site: the switch keyword, or the [ of the
      // callee's computed member inside the call. Other shapes have none.
      function vmDispatchAnchorValid(site, javascript) {
        const anchor = site.location?.anchor_offset;
        if (anchor === null) return true;
        if (!javascript || !isSafeIntegerInRange(anchor, 0, Number.MAX_SAFE_INTEGER)) return false;
        if (site.instruction === 'switch') return anchor === site.location.byte_offset;
        return site.instruction === 'indexed call' && anchor > site.location.byte_offset &&
          anchor < site.location.byte_offset + site.location.byte_size;
      }
      function isVmDispatchClassificationSite(site, artifactId, runtime) {
        if (!vmWorkspaceExact(site, ['artifact_id', 'dispatch_kind', 'selector_source', 'repeats', 'role', 'confidence',
          'instruction', 'location', 'selector', 'arm_count', 'loop', 'buffer_kind', 'table']) ||
          site.artifact_id !== artifactId || !vmDispatchKinds.includes(site.dispatch_kind) ||
          !vmSelectorSources.includes(site.selector_source) || !['loop', 'once', 'unknown'].includes(site.repeats) ||
          site.role !== vmDispatchRole(site) || site.confidence !== 'structural' ||
          !vmDispatchInstructions.includes(site.instruction) ||
          !(site.arm_count === null || isSafeIntegerInRange(site.arm_count, 0, 4294967295)) ||
          ![null, 'string', 'typed-array', 'array', 'arguments', 'unknown'].includes(site.buffer_kind)) return false;
        const location = site.location;
        const javascript = runtime === 'javascript';
        if (!vmWorkspaceExact(location, ['function_index', 'function_body_offset', 'byte_offset', 'byte_size', 'line', 'column', 'anchor_offset']) ||
          !vmDispatchAnchorValid(site, javascript) ||
          !isSafeIntegerInRange(location.byte_offset, 0, Number.MAX_SAFE_INTEGER) ||
          !isSafeIntegerInRange(location.byte_size, 1, Number.MAX_SAFE_INTEGER) ||
          !(location.function_body_offset === null || isSafeIntegerInRange(location.function_body_offset, 0, Number.MAX_SAFE_INTEGER)) ||
          (javascript ? location.function_index !== null || !isSafeIntegerInRange(location.line, 1, Number.MAX_SAFE_INTEGER) ||
            !isSafeIntegerInRange(location.column, 1, Number.MAX_SAFE_INTEGER)
            : !(location.function_index === null || isSafeIntegerInRange(location.function_index, 0, 4294967295)) ||
              location.line !== null || location.column !== null)) return false;
        if (!vmWorkspaceExact(site.selector, ['expression', 'byte_offset', 'through_lookup', 'through_helper']) ||
          typeof site.selector.through_lookup !== 'boolean' || typeof site.selector.through_helper !== 'boolean' ||
          typeof site.selector.expression !== 'string' || site.selector.expression.length === 0 ||
          !isBoundedText(site.selector.expression, 160) ||
          !(site.selector.byte_offset === null || isSafeIntegerInRange(site.selector.byte_offset, 0, Number.MAX_SAFE_INTEGER))) return false;
        if (site.loop !== null && (!vmWorkspaceExact(site.loop, ['byte_offset', 'byte_size']) ||
          !isSafeIntegerInRange(site.loop.byte_offset, 0, Number.MAX_SAFE_INTEGER) ||
          !isSafeIntegerInRange(site.loop.byte_size, 1, Number.MAX_SAFE_INTEGER))) return false;
        if (site.table === null) return true;
        const table = site.table;
        const count = value => value === null || isSafeIntegerInRange(value, 0, Number.MAX_SAFE_INTEGER);
        return vmWorkspaceExact(table, ['table_index', 'type_index', 'populated_slot_count', 'matching_slot_count', 'matching_slots']) &&
          isSafeIntegerInRange(table.table_index, 0, 4294967295) && isSafeIntegerInRange(table.type_index, 0, 4294967295) &&
          count(table.populated_slot_count) && count(table.matching_slot_count) &&
          (table.matching_slots === null || (Array.isArray(table.matching_slots) && table.matching_slots.length <= 32 &&
            table.matching_slots.every(slot => isSafeIntegerInRange(slot, 0, 4294967295)) &&
            new Set(table.matching_slots).size === table.matching_slots.length));
      }

      // VM detector 1.15.0 lists each table and call type a site uses once,
      // whole; a site's table carries the first 32 of those slots and the
      // same counts. Earlier documents have no list and only a site prefix.
      function vmIndirectTablesValid(classification) {
        const tables = classification.indirect_tables;
        if (tables === undefined) return true;
        if (!Array.isArray(tables)) return false;
        const count = value => value === null || isSafeIntegerInRange(value, 0, Number.MAX_SAFE_INTEGER);
        const byKey = new Map();
        let previous = null;
        for (const table of tables) {
          if (!vmWorkspaceExact(table, ['table_index', 'type_index', 'populated_slot_count', 'matching_slot_count', 'matching_slots']) ||
            !isSafeIntegerInRange(table.table_index, 0, 4294967295) || !isSafeIntegerInRange(table.type_index, 0, 4294967295) ||
            !count(table.populated_slot_count) || !count(table.matching_slot_count)) return false;
          if (previous !== null && (table.table_index < previous.table_index ||
            (table.table_index === previous.table_index && table.type_index <= previous.type_index))) return false;
          previous = table;
          const slots = table.matching_slots;
          if (slots === null ? table.matching_slot_count !== null
            : !Array.isArray(slots) || slots.length !== table.matching_slot_count ||
              !slots.every((slot, index) => isSafeIntegerInRange(slot, 0, 4294967295) && (index === 0 || slot > slots[index - 1]))) return false;
          byKey.set(`${table.table_index}:${table.type_index}`, {table, used: false});
        }
        for (const site of classification.sites) {
          if (site.table === null) continue;
          const entry = byKey.get(`${site.table.table_index}:${site.table.type_index}`);
          if (entry === undefined) return false;
          entry.used = true;
          const {table} = entry;
          if (site.table.populated_slot_count !== table.populated_slot_count ||
            site.table.matching_slot_count !== table.matching_slot_count) return false;
          if (table.matching_slots === null ? site.table.matching_slots !== null
            : site.table.matching_slots === null || site.table.matching_slots.length !== Math.min(32, table.matching_slots.length) ||
              !site.table.matching_slots.every((slot, index) => slot === table.matching_slots[index])) return false;
        }
        return [...byKey.values()].every(entry => entry.used);
      }

      function isVmDispatchClassification(classification, workspace) {
        const keys = ['classification_version', 'site_count', 'omitted_site_count', 'role_counts', 'kind_counts', 'sites', 'omissions'];
        if (!vmWorkspaceExact(classification, classification?.indirect_tables === undefined ? keys : [...keys, 'indirect_tables']) ||
          !Array.isArray(classification.omissions) || classification.omissions.length > 16 ||
          !classification.omissions.every(omission => isPlainObject(omission) &&
            hasOnlyKeys(omission, new Set(['reason', 'detail', 'omitted_records'])) &&
            ['classification-work-limit', 'classification-trace-limit', 'classification-region-limit', 'classification-unavailable',
              'parse-failed', 'analysis-worker-failed', 'handler-binding-unproven'].includes(omission.reason) &&
            typeof omission.detail === 'string' && omission.detail.length > 0 && isBoundedText(omission.detail, 240) &&
            (omission.omitted_records === undefined || isSafeIntegerInRange(omission.omitted_records, 1, Number.MAX_SAFE_INTEGER))) ||
          classification.classification_version !== 1 ||
          !isSafeIntegerInRange(classification.site_count, 0, 4294967295) ||
          // Producers before VM detector 1.13.0 listed at most 256 sites; every site is listed since.
          !Array.isArray(classification.sites) ||
          classification.omitted_site_count !== classification.site_count - classification.sites.length ||
          !vmWorkspaceExact(classification.role_counts, ['interpreter-candidate', 'multiplexer', 'other']) ||
          !vmWorkspaceExact(classification.kind_counts, vmDispatchKinds)) return false;
        const sum = counts => Object.values(counts).reduce((total, value) =>
          isSafeIntegerInRange(value, 0, 4294967295) && total !== null ? total + value : null, 0);
        if (sum(classification.role_counts) !== classification.site_count ||
          sum(classification.kind_counts) !== classification.site_count) return false;
        return classification.sites.every(site =>
          isVmDispatchClassificationSite(site, workspace.interpreter_artifact_id, workspace.runtime)) &&
          vmIndirectTablesValid(classification);
      }

      function isVmDispatchInventory(inventory) {
        if (!vmWorkspaceExact(inventory, ['ranking_version', 'site_count', 'br_table_count', 'call_indirect_count',
          'omitted_site_count', 'selected_byte_offset', 'candidates']) || inventory.ranking_version !== 1 ||
          !['site_count', 'br_table_count', 'call_indirect_count', 'omitted_site_count'].every(key =>
            isSafeIntegerInRange(inventory[key], 0, Number.MAX_SAFE_INTEGER)) ||
          inventory.site_count !== inventory.br_table_count + inventory.call_indirect_count ||
          // Producers before VM detector 1.13.0 listed at most 256 sites; every site is listed since.
          !Array.isArray(inventory.candidates) ||
          inventory.site_count !== inventory.candidates.length + inventory.omitted_site_count) return false;
        const offsets = new Set();
        for (const site of inventory.candidates) {
          if (!vmWorkspaceExact(site, ['kind', 'function_index', 'byte_offset', 'byte_size', 'function_body_offset',
            'function_body_size', 'arm_count', 'unique_target_count', 'element_fanout', 'loop_depth', 'ip_like',
            'structural_score', 'classification', 'evidence_class']) ||
            !['br_table', 'call_indirect'].includes(site.kind) || typeof site.ip_like !== 'boolean' ||
            !['function_index', 'byte_offset', 'function_body_offset', 'loop_depth', 'structural_score'].every(key =>
              isSafeIntegerInRange(site[key], 0, Number.MAX_SAFE_INTEGER)) ||
            !['byte_size', 'function_body_size'].every(key => isSafeIntegerInRange(site[key], 1, 16777216)) ||
            site.byte_offset < site.function_body_offset ||
            !Number.isSafeInteger(site.byte_offset + site.byte_size) ||
            !Number.isSafeInteger(site.function_body_offset + site.function_body_size) ||
            site.byte_offset + site.byte_size > site.function_body_offset + site.function_body_size ||
            (site.kind === 'br_table'
              ? !isSafeIntegerInRange(site.arm_count, 0, 4294967295) || site.element_fanout !== null ||
                !isSafeIntegerInRange(site.unique_target_count, 1, site.arm_count + 1)
              : site.arm_count !== null || site.unique_target_count !== null ||
                (site.element_fanout !== null && !isSafeIntegerInRange(site.element_fanout, 0, 4294967295))) ||
            site.classification !== (site.kind === 'call_indirect' ? 'indirect-handler-candidate'
              : site.kind === 'br_table' && site.arm_count < 32 ? 'cff-helper-candidate' : 'dispatch-candidate') ||
            site.evidence_class !== vmStaticSiteEvidenceClass(site) ||
            offsets.has(site.byte_offset)) return false;
          offsets.add(site.byte_offset);
        }
        return inventory.selected_byte_offset === null ||
          inventory.candidates.some(site => site.byte_offset === inventory.selected_byte_offset && site.loop_depth > 0);
      }

      // Producers since 2.8.0 copy the accepted event's monotonic time onto each
      // native row; older documents omit it. A row of any of the three kinds
      // also names its JavaScript invocation when invocation sites were armed.
      function vmNativeRowKeys(row, keys) {
        return [...keys, ...['monotonic_time_ns', 'js_invocation'].filter(key => row?.[key] !== undefined)];
      }
      function vmNativeRowTimeValid(row) {
        return row.monotonic_time_ns === undefined || isCanonicalInteger(row.monotonic_time_ns, 0n, uint64Max);
      }
      function vmNativeInvocationValid(row) {
        if (row.js_invocation === undefined) return true;
        const context = row.js_invocation;
        return isPlainObject(context) && Object.keys(context).length === 2 &&
          ['none', 'inside', 'unknown'].includes(context.state) && typeof context.invocation_id === 'string' &&
          (context.state === 'inside' ? /^[1-9][0-9]{0,9}$/.test(context.invocation_id)
            : context.invocation_id === '0');
      }
      function vmNativeDirectCallerValid(row) {
        if (row.direct_caller === undefined) return true;
        const caller = row.direct_caller;
        if (!isPlainObject(caller) || Object.keys(caller).length !== 2 ||
          !['unknown', 'same-instance'].includes(caller.kind)) return false;
        return caller.kind === 'unknown' ? caller.function_index === null
          : isSafeIntegerInRange(caller.function_index, 0, 16777215);
      }
      function isNativeWasmObservation(row, workspace) {
        const keys = ['event','function_index','module_byte_offset','selector','table_count','sample_index','selected_arm','is_default'];
        if (row?.direct_caller !== undefined) keys.push('direct_caller');
        if (!vmWorkspaceExact(row, vmNativeRowKeys(row, keys)) ||
          !vmSampleEvent(row.event) || !vmNativeRowTimeValid(row) || !vmNativeInvocationValid(row) ||
          !vmNativeDirectCallerValid(row) || !isSafeIntegerInRange(row.function_index,0,16777215) ||
          !isSafeIntegerInRange(row.module_byte_offset,8,WASM_MODULE_OFFSET_LIMIT - 1) || !isSafeIntegerInRange(row.selector,0,0xffffffff) ||
          !isSafeIntegerInRange(row.table_count,0,16777215) || !isSafeIntegerInRange(row.sample_index,0,0xfffffffe) ||
          row.selected_arm !== Math.min(row.selector,row.table_count) || row.is_default !== (row.selector >= row.table_count)) return false;
        const site = vmInventorySite(workspace, row.module_byte_offset);
        return site ? site.kind === 'br_table' && site.function_index === row.function_index && site.arm_count === row.table_count
          : (workspace.dispatch_inventory?.omitted_site_count ?? 0) > 0;
      }
      const vmIndirectResolutions = ['resolved', 'null', 'out-of-bounds', 'foreign', 'unresolved'];
      // A listed inventory or classification site must be this exact call
      // site; an unlisted one cannot contradict the row.
      function isNativeWasmIndirectObservation(row, workspace) {
        if (!vmWorkspaceExact(row, vmNativeRowKeys(row, ['event','function_index','module_byte_offset','instruction','table_index',
          'slot','resolution','callee_function_index','sample_index'])) ||
          !vmSampleEvent(row.event) || !vmNativeRowTimeValid(row) || !vmNativeInvocationValid(row) || !isSafeIntegerInRange(row.function_index,0,16777215) ||
          !isSafeIntegerInRange(row.module_byte_offset,8,WASM_MODULE_OFFSET_LIMIT - 1) || !['call_indirect','return_call_indirect'].includes(row.instruction) ||
          !isSafeIntegerInRange(row.table_index,0,16777215) || !isSafeIntegerInRange(row.slot,0,0xffffffff) ||
          !vmIndirectResolutions.includes(row.resolution) || !isSafeIntegerInRange(row.sample_index,0,0xfffffffe) ||
          (row.resolution === 'resolved' ? !isSafeIntegerInRange(row.callee_function_index,0,16777215) : row.callee_function_index !== null)) return false;
        const site = vmInventorySite(workspace, row.module_byte_offset);
        if (site && (site.kind !== 'call_indirect' || row.instruction !== 'call_indirect' || site.function_index !== row.function_index)) return false;
        const classified = vmClassifiedSite(workspace, row.module_byte_offset);
        return !classified || (classified.instruction === row.instruction && classified.location.function_index === row.function_index &&
          (classified.table === null || classified.table.table_index === row.table_index));
      }
      const vmNativeJsSelectorKinds = ['integer', 'number', 'string', 'symbol', 'undefined', 'null', 'boolean', 'bigint', 'object'];
      // Producer 2.17.0 and later: native JavaScript dispatch rows of this
      // artifact's script text. Offsets are artifact bytes.
      function isNativeJsObservation(row) {
        if (!vmWorkspaceExact(row, ['event', 'monotonic_time_ns', 'thread_id', 'shape', 'site_slot', 'script_id', 'anchor_offset',
          'selector_kind', 'selector', 'selector_bits', 'handler', 'activation_id', 'parent_activation_id', 'new_activation',
          'parent_unknown', 'parent_search_truncated', 'site_sample_index', 'sample_index']) ||
          !vmSampleEvent(row.event) || !isCanonicalInteger(row.monotonic_time_ns, 1n, uint64Max) ||
          !isSafeIntegerInRange(row.thread_id, 1, 0xffffffff) || !['switch', 'indexed-call'].includes(row.shape) ||
          !isSafeIntegerInRange(row.site_slot, 0, 255) || !isSafeIntegerInRange(row.script_id, 1, 0xffffffff) ||
          !isSafeIntegerInRange(row.anchor_offset, 0, Number.MAX_SAFE_INTEGER) ||
          !vmNativeJsSelectorKinds.includes(row.selector_kind) || !isSafeIntegerInRange(row.selector_bits, 0, 0xffffffff) ||
          !isSafeIntegerInRange(row.activation_id, 1, 0xffffffff) ||
          !['new_activation', 'parent_unknown', 'parent_search_truncated'].every(key => typeof row[key] === 'boolean') ||
          // A version 2 record has a u32 site ordinal and no sample index;
          // a version 1 record keeps its 8 slots and 64 and 256 indexes.
          !isSafeIntegerInRange(row.site_sample_index, 0, 0xffffffff) ||
          (row.sample_index !== null && (!isSafeIntegerInRange(row.sample_index, 0, 255) ||
            row.site_slot > 7 || row.site_sample_index > 63))) return false;
        if (row.selector_kind === 'integer' ? row.selector !== row.selector_bits
          : row.selector !== null || row.selector_bits > (row.selector_kind === 'boolean' ? 1 : 0)) return false;
        if (row.parent_activation_id !== null && (!isSafeIntegerInRange(row.parent_activation_id, 1, row.activation_id - 1) ||
          row.parent_unknown || row.parent_search_truncated)) return false;
        if (row.handler === null) return true;
        const handler = row.handler;
        return row.shape === 'indexed-call' && vmWorkspaceExact(handler, ['script_id', 'start', 'end', 'byte_offset', 'byte_size']) &&
          isSafeIntegerInRange(handler.script_id, 1, 0xffffffff) && isSafeIntegerInRange(handler.start, 0, 0xffffffff) &&
          isSafeIntegerInRange(handler.end, handler.start + 1, 0xffffffff) &&
          ((handler.byte_offset === null && handler.byte_size === null && handler.script_id !== row.script_id) ||
            (handler.script_id === row.script_id && isSafeIntegerInRange(handler.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
              isSafeIntegerInRange(handler.byte_size, 1, Number.MAX_SAFE_INTEGER)));
      }
      // The listed classification site a native JavaScript row names, by
      // probe anchor and shape; undefined when no listed site has it.
      function vmNativeJsSite(workspace, anchor, shape) {
        const instruction = shape === 'switch' ? 'switch' : 'indexed call';
        const sites = workspace.dispatch_classification?.sites;
        return sites && vmIndexed(workspace, 'anchored-sites', () => vmFirstByKey(sites,
          site => `${site.location.anchor_offset}:${site.instruction}`)).get(`${anchor}:${instruction}`);
      }
      function vmNativeJsHandler(row) {
        if (row.shape === 'switch') return {kind: 'switch-case', case_value: row.selector};
        return {kind: 'handler-span', byte_offset: row.handler?.byte_offset ?? null, byte_size: row.handler?.byte_size ?? null};
      }
      function vmNativeJsHandlerKey(handler) {
        return handler.kind === 'switch-case' ? `case:${handler.case_value}` : `span:${handler.byte_offset}:${handler.byte_size}`;
      }
      function vmCanonicalJson(value) {
        if (Array.isArray(value)) return `[${value.map(vmCanonicalJson).join(',')}]`;
        if (isPlainObject(value)) return `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${vmCanonicalJson(value[key])}`).join(',')}}`;
        return JSON.stringify(value);
      }
      // Producer 2.17.0 and later: the native-js-dispatch-sites-v1 file for
      // this artifact's armable interpreter-candidate sites.
      function isVmJsDispatchArming(arming, workspace) {
        if (!vmWorkspaceExact(arming, ['version', 'source_sha256', 'source_length', 'sites', 'refused', 'omitted_refused_count', 'file']) ||
          arming.version !== 1 || !(arming.source_sha256 === null || vmWorkspaceDigest(arming.source_sha256)) ||
          !(arming.source_length === null || isSafeIntegerInRange(arming.source_length, 0, 0xffffffff)) ||
          (arming.source_sha256 === null) !== (arming.source_length === null) ||
          // A site file arms at most 256 sites, its record's one-byte slot. Every refused site is
          // listed since producer 2.20.0; earlier ones listed 64 and counted the rest.
          !Array.isArray(arming.sites) || arming.sites.length > 256 || !Array.isArray(arming.refused) ||
          !isSafeIntegerInRange(arming.omitted_refused_count, 0, Number.MAX_SAFE_INTEGER) ||
          (arming.omitted_refused_count > 0 && arming.refused.length !== 64)) return false;
        const seen = new Set();
        for (const site of arming.sites) {
          if (!vmWorkspaceExact(site, ['anchor_offset', 'artifact_id', 'artifact_sha256', 'byte_offset', 'shape', 'source_length', 'source_sha256']) ||
            site.artifact_id !== workspace.interpreter_artifact_id || site.artifact_sha256 !== workspace.source_artifact_sha256 ||
            site.source_sha256 !== arming.source_sha256 || site.source_length !== arming.source_length ||
            !['switch', 'indexed-call'].includes(site.shape) || !isSafeIntegerInRange(site.anchor_offset, 0, site.source_length - 1) ||
            !isSafeIntegerInRange(site.byte_offset, 0, Number.MAX_SAFE_INTEGER) || seen.has(site.anchor_offset)) return false;
          seen.add(site.anchor_offset);
          const listed = workspace.dispatch_classification?.sites.find(entry => entry.location.byte_offset === site.byte_offset &&
            entry.instruction === (site.shape === 'switch' ? 'switch' : 'indexed call') && entry.location.anchor_offset !== null);
          if (listed && listed.role !== 'interpreter-candidate') return false;
        }
        if (!arming.refused.every(row => vmWorkspaceExact(row, ['byte_offset', 'instruction', 'reason']) &&
          isSafeIntegerInRange(row.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
          ['switch', 'indexed call', 'aliased call', 'if ladder', 'self call'].includes(row.instruction) &&
          ['js-dispatch-shape-unobservable', 'js-dispatch-anchor-unresolved', 'js-dispatch-site-limit', 'js-dispatch-source-not-utf8'].includes(row.reason) &&
          // A full list: 256 sites, or 8 from a producer before 2.18.0.
          (row.reason !== 'js-dispatch-site-limit' || [8, 256].includes(arming.sites.length)))) return false;
        if (arming.sites.length === 0) return arming.file === null;
        // The file is the canonical rendering of its sites, so its size follows
        // from their count: 256 sites stay inside the 128 KiB a site file holds.
        return typeof arming.file === 'string' &&
          arming.file === vmCanonicalJson({sites: arming.sites, version: 1});
      }
      function isNativeGuestSample(row, workspace) {
        const keys = ['event','invocation_event','invocation_id','instance_id','parent_invocation_id','function_index',
          'module_byte_offset','selector','table_count','selected_arm','is_default','sample_index','instruction_pointer',
          'instruction_pointer_units','raw_pc_bits','pc_local_index','pc_adjustment','pc_value_type','pc_subtract_memory_base',
          'memory_index','memory_base','memory_length','opcode','opcode_width','opcode_endian','adapter_artifact_id',
          'adapter_sha256','bytecode_artifact_id','bytecode_sha256','interpretation','host_import_call_offsets'];
        if (!vmWorkspaceExact(row,vmNativeRowKeys(row,keys)) || !vmNativeRowTimeValid(row) || !vmNativeInvocationValid(row) || !vmSampleEvent(row.event) || !vmSampleEvent(row.invocation_event) ||
          row.event.session_id !== row.invocation_event.session_id || row.event.process_id !== row.invocation_event.process_id ||
          BigInt(row.invocation_event.sequence_number) >= BigInt(row.event.sequence_number) ||
          !['instance_id','invocation_id','adapter_artifact_id','bytecode_artifact_id'].every(k => isCanonicalInteger(row[k],1n,uint64Max)) ||
          !isCanonicalInteger(row.parent_invocation_id,0n,uint64Max) || row.parent_invocation_id === row.invocation_id ||
          !isCanonicalInteger(row.raw_pc_bits,0n,uint64Max) || !isCanonicalInteger(row.memory_base,0n,uint64Max) ||
          !isCanonicalInteger(row.pc_adjustment,int64Min,int64Max,true) ||
          !['i32','i64'].includes(row.pc_value_type) || typeof row.pc_subtract_memory_base !== 'boolean' ||
          !['pc_local_index','memory_index','selector','opcode'].every(k => isSafeIntegerInRange(row[k],0,0xffffffff)) ||
          !isSafeIntegerInRange(row.function_index,0,16777215) || !isSafeIntegerInRange(row.module_byte_offset,8,WASM_MODULE_OFFSET_LIMIT - 1) ||
          !isSafeIntegerInRange(row.table_count,0,16777215) || !isSafeIntegerInRange(row.sample_index,0,WASM_GUEST_SAMPLE_INDEX_LIMIT - 1) ||
          row.selected_arm !== Math.min(row.selector,row.table_count) || row.is_default !== (row.selector >= row.table_count) ||
          !isSafeIntegerInRange(row.memory_length,1,65536) || !isSafeIntegerInRange(row.instruction_pointer,0,65535) ||
          row.instruction_pointer_units !== 'byte-offset' || ![1,2,4].includes(row.opcode_width) ||
          !['little','big'].includes(row.opcode_endian) || row.opcode > 2 ** (8 * row.opcode_width) - 1 || row.instruction_pointer + row.opcode_width > row.memory_length ||
          !vmWorkspaceDigest(row.adapter_sha256) || !vmWorkspaceDigest(row.bytecode_sha256) ||
          !['explicit-adapter','verified-dataflow'].includes(row.interpretation) ||
          new Set([row.adapter_artifact_id,row.bytecode_artifact_id,workspace.interpreter_artifact_id]).size !== 3 ||
          !Array.isArray(row.host_import_call_offsets) || row.host_import_call_offsets.length > 64 ||
          !row.host_import_call_offsets.every(n => isSafeIntegerInRange(n,8,WASM_MODULE_OFFSET_LIMIT - 1)) ||
          new Set(row.host_import_call_offsets).size !== row.host_import_call_offsets.length) return false;
        const raw = BigInt(row.raw_pc_bits), base = BigInt(row.memory_base), adjusted = raw + BigInt(row.pc_adjustment);
        if ((row.pc_value_type === 'i32' && raw > 0xffffffffn) || adjusted < 0n || adjusted > uint64Max ||
          base + BigInt(row.memory_length) > uint64Max ||
          adjusted - (row.pc_subtract_memory_base ? base : 0n) !== BigInt(row.instruction_pointer) ||
          (row.interpretation === 'verified-dataflow' && row.selector !== row.opcode)) return false;
        const site = vmInventorySite(workspace, row.module_byte_offset);
        return site ? site.kind === 'br_table' && site.function_index === row.function_index && site.arm_count === row.table_count
          : (workspace.dispatch_inventory?.omitted_site_count ?? 0) > 0;
      }

      function nativeWasmMatchesHandler(row, handler) {
        return row.module_byte_offset === handler.source.byte_offset &&
          (row.is_default ? handler.opcode === null && /^br_table(?: f[0-9]+)? default$/.test(handler.label)
            : handler.opcode === row.selector);
      }
      // nativeWasmMatchesHandler as keys: a row and a handler match exactly when
      // their keys are equal, so matches are counted by grouping, not by pairs.
      function vmNativeRowMatchKey(row) {
        return `${row.module_byte_offset}:${row.is_default ? 'default' : row.selector}`;
      }
      function vmHandlerMatchKey(handler) {
        if (handler.opcode !== null) return `${handler.source.byte_offset}:${handler.opcode}`;
        return /^br_table(?: f[0-9]+)? default$/.test(handler.label) ? `${handler.source.byte_offset}:default` : null;
      }

      // Producers since 2.12.0 derive observed claims from every qualifying
      // retained runtime row; older documents never carry them.
      function vmProducerEmitsObservedClaims(version) {
        const match = /^([0-9]+)\.([0-9]+)\.[0-9]+$/.exec(version);
        return match !== null && (Number(match[1]) > 2 || (Number(match[1]) === 2 && Number(match[2]) >= 12));
      }
      function vmObservedInterpreterSite(workspace, offset) {
        const classification = workspace.dispatch_classification;
        if (!classification) return false;
        const listed = vmClassifiedSite(workspace, offset);
        return listed ? listed.role === 'interpreter-candidate' : classification.omitted_site_count > 0;
      }
      function vmObservedRowKey(stream, row) {
        if (stream === 'native-wasm-indirect') return `${stream}:${row.function_index}:${row.module_byte_offset}:${row.slot}:null:${row.callee_function_index}`;
        if (stream === 'native-js') return `${stream}:${row.anchor_offset}:${row.selector}:${vmNativeJsHandlerKey(vmNativeJsHandler(row))}`;
        return stream === 'dispatch-sample' ? `${stream}:${row.opcode}:${row.handler_index}`
          : `${stream}:${row.function_index}:${row.module_byte_offset}:${row.selector}:${stream === 'native-guest' ? row.opcode : 'null'}:${row.selected_arm}`;
      }
      function vmObservedClaimKey(claim) {
        if (claim.stream === 'native-wasm-indirect') return `${claim.stream}:${claim.site.function_index}:${claim.site.byte_offset}:${claim.selector}:${claim.opcode}:${claim.handler.callee_function_index}`;
        if (claim.stream === 'native-js') return `${claim.stream}:${claim.site.anchor_offset}:${claim.selector}:${vmNativeJsHandlerKey(claim.handler)}`;
        return claim.stream === 'dispatch-sample' ? `${claim.stream}:${claim.opcode}:${claim.handler.handler_index}`
          : `${claim.stream}:${claim.site.function_index}:${claim.site.byte_offset}:${claim.selector}:${claim.opcode}:${claim.handler.arm}`;
      }
      // Rows a claim of each stream may name. Caller reports never become claims.
      function vmObservedStreamRows(workspace) {
        return {
          'dispatch-sample': workspace.runtime === 'javascript' ? workspace.samples.filter(sample => sample.provenance === undefined) : [],
          'native-guest': workspace.native_guest_samples ?? [],
          'native-wasm': workspace.native_wasm_observations ?? [],
          // Only a resolved entry names a callee; other rows supply no claim.
          'native-wasm-indirect': (workspace.native_wasm_indirect_observations ?? []).filter(row => row.resolution === 'resolved'),
          'native-js': workspace.runtime === 'javascript' ? workspace.native_js_observations ?? [] : [],
        };
      }
      // A native JavaScript claim compares with this site's own static claim:
      // a case of this switch outside every switch nested in it, or the table
      // entry for the opcode, which agrees only when it spans the invoked function.
      function vmNativeJsStaticClaim(workspace, claim, site) {
        const opcode = claim.opcode;
        const inside = (offset, entry) => offset >= entry.location.byte_offset && offset < entry.location.byte_offset + entry.location.byte_size;
        let row;
        if (claim.handler.kind === 'switch-case') {
          const nested = vmIndexed(workspace, `nested-switches:${site.location.byte_offset}:${site.location.byte_size}`, () =>
            (workspace.dispatch_classification?.sites ?? []).filter(entry => entry.instruction === 'switch' &&
              entry.location.byte_offset > site.location.byte_offset && entry.location.byte_offset < site.location.byte_offset + site.location.byte_size));
          row = vmHandlersOfOpcode(workspace, opcode).find(handler => handler.handler_index === undefined &&
            inside(handler.source.byte_offset, site) && !nested.some(entry => inside(handler.source.byte_offset, entry)));
        } else {
          row = vmHandlersOfOpcode(workspace, opcode).find(handler => handler.handler_index !== undefined);
        }
        if (row) {
          const span = claim.handler;
          const agrees = span.kind === 'switch-case' || (span.byte_offset !== null && row.source.byte_offset <= span.byte_offset &&
            span.byte_offset + span.byte_size <= row.source.byte_offset + row.source.byte_size);
          return {state: agrees ? 'agrees' : 'disagrees', opcode, handler_index: row.handler_index ?? null, byte_offset: row.source.byte_offset};
        }
        if (workspace.coverage.omissions.some(entry => entry.reason === 'handler-withheld')) return {state: 'withheld-or-absent', opcode};
        return {state: 'absent', opcode: null, handler_index: null, byte_offset: null};
      }
      function vmObservedSoleSite(workspace) {
        const classification = workspace.dispatch_classification;
        if (!classification || classification.role_counts['interpreter-candidate'] !== 1 ||
          !classification.omissions.every(row => row.reason === 'handler-binding-unproven')) return null;
        return classification.sites.find(site => site.role === 'interpreter-candidate') ?? null;
      }
      // Static and observed claims stay separate; the comparison is recomputed
      // from the unchanged handler rows, never trusted from the document.
      function vmObservedStaticClaimMatches(workspace, claim) {
        const comparison = claim.static_claim;
        if (!vmWorkspaceExact(comparison, ['state', 'opcode', 'handler_index', 'byte_offset'])) return false;
        const empty = state => comparison.state === state && comparison.handler_index === null && comparison.byte_offset === null;
        if (claim.stream === 'native-js') {
          const site = vmNativeJsSite(workspace, claim.site.anchor_offset, claim.handler.kind === 'switch-case' ? 'switch' : 'indexed-call');
          if (!site) return false;
          const expected = vmNativeJsStaticClaim(workspace, claim, site);
          if (expected.state === 'withheld-or-absent') return (empty('withheld') && comparison.opcode === claim.opcode) ||
            (empty('absent') && comparison.opcode === null);
          return comparison.state === expected.state && comparison.opcode === expected.opcode &&
            comparison.handler_index === expected.handler_index && comparison.byte_offset === expected.byte_offset;
        }
        if (claim.stream === 'dispatch-sample') {
          const row = vmHandlersOfOpcode(workspace, claim.opcode)[0];
          if (row) {
            const named = row.handler_index ?? claim.opcode;
            return comparison.state === (named === claim.handler.handler_index ? 'agrees' : 'disagrees') &&
              comparison.opcode === claim.opcode && comparison.handler_index === (row.handler_index ?? null) &&
              comparison.byte_offset === row.source.byte_offset;
          }
          if (comparison.state === 'withheld') return empty('withheld') && comparison.opcode === claim.opcode &&
            workspace.coverage.omissions.some(row => row.reason === 'handler-withheld');
          return empty('absent') && comparison.opcode === null;
        }
        if (claim.stream === 'native-wasm-indirect') return vmIndirectStaticClaimMatches(workspace, claim);
        const row = claim.handler.is_default ? undefined : vmIndexed(workspace, 'handlers-at-site', () =>
          vmFirstByKey(workspace.handlers, handler => `${handler.source.byte_offset}:${handler.opcode}`))
          .get(`${claim.site.byte_offset}:${claim.selector}`);
        if (!row) return empty('absent') && comparison.opcode === null;
        return comparison.state === (claim.stream === 'native-guest' && claim.opcode !== claim.selector ? 'disagrees' : 'agrees') &&
          comparison.opcode === claim.selector && comparison.handler_index === null && comparison.byte_offset === row.source.byte_offset;
      }
      // The element layout behind a slot claim is only partly listed, so the
      // comparison is checked for internal consistency, and against every
      // element cluster that lists the slot.
      function vmIndirectStaticClaimMatches(workspace, claim) {
        const comparison = claim.static_claim;
        const slot = claim.selector;
        // The first element cluster, in table and cluster order, that lists each slot.
        const listed = vmIndexed(workspace, 'element-slots', () => {
          const clusters = new Map();
          for (const table of workspace.handler_tables ?? []) {
            if (table.kind !== 'element') continue;
            for (const cluster of table.clusters) {
              for (const selector of cluster.selectors) {
                const key = `${table.table_index}:${selector}`;
                if (!clusters.has(key)) clusters.set(key, cluster);
              }
            }
          }
          return clusters;
        }).get(`${claim.handler.table_index}:${slot}`);
        if (comparison.state === 'absent') return !listed && comparison.opcode === null &&
          comparison.handler_index === null && comparison.byte_offset === null;
        if (comparison.opcode !== slot) return false;
        if (comparison.state === 'withheld') return !listed && comparison.handler_index === null && comparison.byte_offset === null;
        if (comparison.byte_offset !== claim.site.byte_offset || (comparison.handler_index !== null &&
          !isSafeIntegerInRange(comparison.handler_index, 0, 16777215))) return false;
        if (listed && comparison.handler_index !== listed.target) return false;
        return comparison.state === (comparison.handler_index === claim.handler.callee_function_index ? 'agrees' : 'disagrees');
      }
      function isVmObservedClaims(workspace, complete) {
        const claims = workspace.observed_claims;
        const streams = vmObservedStreamRows(workspace);
        const rowsByKey = new Map();
        for (const [stream, rows] of Object.entries(streams)) {
          for (const row of rows) {
            let qualifies;
            if (stream === 'native-js') {
              const site = vmNativeJsSite(workspace, row.anchor_offset, row.shape);
              qualifies = row.selector !== null && (site ? site.role === 'interpreter-candidate'
                : (workspace.dispatch_classification?.omitted_site_count ?? 0) > 0);
            } else {
              qualifies = stream === 'dispatch-sample'
                ? (workspace.dispatch_classification?.role_counts['interpreter-candidate'] ?? 0) > 0
                : vmObservedInterpreterSite(workspace, row.module_byte_offset);
            }
            if (!qualifies) continue;
            const key = vmObservedRowKey(stream, row);
            if (!rowsByKey.has(key)) rowsByKey.set(key, []);
            rowsByKey.get(key).push(row);
          }
        }
        const limited = workspace.coverage.omissions.some(row => row.reason === 'observed-claim-limit');
        if (claims === undefined) return !complete || rowsByKey.size === 0;
        // Every claim since producer 2.21.0; earlier ones kept 256 and named the
        // rest observed-claim-limit.
        if (!Array.isArray(claims) || claims.length < 1 || !workspace.dispatch_classification) return false;
        const sole = vmObservedSoleSite(workspace);
        const seen = new Set();
        let disagreements = 0;
        for (const claim of claims) {
          if (!vmWorkspaceExact(claim, ['stream', 'confidence', 'site', 'site_attribution', 'selector', 'opcode', 'handler',
            'sample_count', 'events', 'static_claim']) || !Object.hasOwn(streams, claim.stream) || claim.confidence !== 'observed' ||
            !isSafeIntegerInRange(claim.sample_count, 1, Number.MAX_SAFE_INTEGER) || !Array.isArray(claim.events) ||
            claim.events.length !== Math.min(claim.sample_count, 8) || !claim.events.every(event => vmSampleEvent(event))) return false;
          if (claim.stream === 'dispatch-sample') {
            if (workspace.runtime !== 'javascript' || !vmWorkspaceExact(claim.handler, ['kind', 'handler_index']) ||
              claim.handler.kind !== 'handler-index' || !isSafeIntegerInRange(claim.handler.handler_index, 0, 0xffffffff) ||
              claim.selector !== null || !isSafeIntegerInRange(claim.opcode, 0, 0xffffffff)) return false;
            if (sole ? claim.site_attribution !== 'sole-interpreter-candidate' || !vmWorkspaceExact(claim.site, ['function_index', 'byte_offset', 'line', 'column']) ||
              claim.site.function_index !== null || claim.site.byte_offset !== sole.location.byte_offset ||
              claim.site.line !== sole.location.line || claim.site.column !== sole.location.column
              : claim.site_attribution !== 'artifact' || claim.site !== null) return false;
          } else if (claim.stream === 'native-wasm-indirect') {
            if (workspace.runtime !== 'webassembly' || claim.site_attribution !== 'exact' ||
              !vmWorkspaceExact(claim.site, ['function_index', 'byte_offset', 'line', 'column']) || claim.site.line !== null ||
              claim.site.column !== null || !isSafeIntegerInRange(claim.site.function_index, 0, 16777215) ||
              !isSafeIntegerInRange(claim.site.byte_offset, 8, WASM_MODULE_OFFSET_LIMIT - 1) || !vmObservedInterpreterSite(workspace, claim.site.byte_offset) ||
              !vmWorkspaceExact(claim.handler, ['kind', 'table_index', 'callee_function_index']) || claim.handler.kind !== 'table-entry' ||
              !isSafeIntegerInRange(claim.handler.table_index, 0, 16777215) ||
              !isSafeIntegerInRange(claim.handler.callee_function_index, 0, 16777215) ||
              !isSafeIntegerInRange(claim.selector, 0, 0xffffffff) || claim.opcode !== null) return false;
          } else if (claim.stream === 'native-js') {
            const site = isPlainObject(claim.site) && isPlainObject(claim.handler) ? vmNativeJsSite(workspace, claim.site.anchor_offset,
              claim.handler.kind === 'switch-case' ? 'switch' : 'indexed-call') : undefined;
            if (workspace.runtime !== 'javascript' || claim.site_attribution !== 'exact' || !site || site.role !== 'interpreter-candidate' ||
              !vmWorkspaceExact(claim.site, ['function_index', 'byte_offset', 'line', 'column', 'anchor_offset']) ||
              claim.site.function_index !== null || claim.site.byte_offset !== site.location.byte_offset ||
              claim.site.line !== site.location.line || claim.site.column !== site.location.column ||
              !isSafeIntegerInRange(claim.selector, 0, 0xffffffff) || claim.opcode !== claim.selector ||
              !(claim.handler.kind === 'switch-case'
                ? vmWorkspaceExact(claim.handler, ['kind', 'case_value']) && claim.handler.case_value === claim.selector
                : claim.handler.kind === 'handler-span' && vmWorkspaceExact(claim.handler, ['kind', 'byte_offset', 'byte_size']) &&
                  ((claim.handler.byte_offset === null && claim.handler.byte_size === null) ||
                    (isSafeIntegerInRange(claim.handler.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
                      isSafeIntegerInRange(claim.handler.byte_size, 1, Number.MAX_SAFE_INTEGER))))) return false;
          } else {
            if (workspace.runtime !== 'webassembly' || claim.site_attribution !== 'exact' ||
              !vmWorkspaceExact(claim.site, ['function_index', 'byte_offset', 'line', 'column']) || claim.site.line !== null ||
              claim.site.column !== null || !isSafeIntegerInRange(claim.site.function_index, 0, 16777215) ||
              !isSafeIntegerInRange(claim.site.byte_offset, 8, WASM_MODULE_OFFSET_LIMIT - 1) || !vmObservedInterpreterSite(workspace, claim.site.byte_offset) ||
              !vmWorkspaceExact(claim.handler, ['kind', 'arm', 'is_default']) || claim.handler.kind !== 'br-table-arm' ||
              typeof claim.handler.is_default !== 'boolean' || !isSafeIntegerInRange(claim.handler.arm, 0, 16777215) ||
              !isSafeIntegerInRange(claim.selector, 0, 0xffffffff) ||
              (claim.stream === 'native-guest' ? !isSafeIntegerInRange(claim.opcode, 0, 0xffffffff) : claim.opcode !== null)) return false;
          }
          const key = vmObservedClaimKey(claim);
          const rows = rowsByKey.get(key) ?? [];
          if (seen.has(key) || rows.length !== claim.sample_count ||
            claim.events.some((event, index) => vmSampleEventKey(event) !== vmSampleEventKey(rows[index].event)) ||
            (claim.handler.kind === 'br-table-arm' && rows.some(row => row.is_default !== claim.handler.is_default)) ||
            (claim.handler.kind === 'table-entry' && rows.some(row => row.table_index !== claim.handler.table_index)) ||
            !vmObservedStaticClaimMatches(workspace, claim)) return false;
          seen.add(key);
          if (claim.static_claim.state === 'disagrees') disagreements += 1;
        }
        if (disagreements > 0 && !workspace.unknowns.some(text => text.startsWith(`${disagreements} observed dispatch claim`))) return false;
        return !complete || limited || [...rowsByKey.keys()].every(key => seen.has(key));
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

      function retainVmAnalysisOnFailure(targetState, status, errorMessage) {
        targetState.vmAnalysisStatus = status;
        targetState.vmAnalysisError = errorMessage;
        targetState.vmFindings = vmVisibleFindings(targetState);
      }

      function isVmOwnedExperimentRecord(row) {
        const exact = vmWorkspaceExact;
        const dec = value => isCanonicalInteger(value, 0n, uint64Max);
        const id = value => typeof value === 'string' && /^[A-Za-z0-9_:-]{1,128}$/.test(value);
        const digest = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
        const inputs = value => exact(value, ['left','right']) && dec(value.left) && dec(value.right);
        const effect = value => exact(value,['operation','value','next_pc','branch_taken']) &&
          ['constant','add_modulo_2_64','load','store','branch_zero','branch_nonzero','jump','halt','unknown'].includes(value.operation) &&
          dec(value.value) && dec(value.next_pc) && (value.branch_taken === null || typeof value.branch_taken === 'boolean');
        if (!exact(row,['request','effect_digest','fixture_revision','status','independent','observed','reason']) ||
            !digest(row.effect_digest) || row.fixture_revision !== 1 ||
            !['pending','confirmed','mismatch','unsupported','unknown'].includes(row.status) ||
            !['execution-not-yet-complete','completion-unverified','fixed-owned-inputs-only','agreement-for-listed-inputs-only',
              'expected-or-observed-effect-differs','native-execution-or-disposal-unconfirmed'].includes(row.reason)) return false;
        const r=row.request;
        if (!exact(r,['command_id','fixture','workspace_digest','source_artifact_sha256','interpreter_artifact_id','finding_id','opcode','effect_id','inputs','expected']) ||
            !id(r.command_id) || !['stack','register'].includes(r.fixture) || !digest(r.workspace_digest) || !digest(r.source_artifact_sha256) ||
            !isCanonicalInteger(r.interpreter_artifact_id,1n,uint64Max) || !id(r.finding_id) || ![2,7].includes(r.opcode) || !id(r.effect_id) || !inputs(r.inputs) || !effect(r.expected)) return false;
        const same = (a,b) => a && b && a.operation === b.operation && a.value === b.value && a.next_pc === b.next_pc && a.branch_taken === b.branch_taken;
        const prediction = r.inputs.left === '7' && r.inputs.right === '5' ? {operation:r.opcode===2?'add_modulo_2_64':'branch_nonzero',value:'12',next_pc:r.opcode===2?'3':'10',branch_taken:r.opcode===2?null:true} : null;
        if (prediction === null ? row.independent !== null : !effect(row.independent) || !same(prediction,row.independent)) return false;
        const o=row.observed;
        if (o !== null && (!exact(o,['backend_instance_id','session_id','run_id','run_generation','invocation_id','record_sequence','build_id','program_sha256','opcode','handler_index','pc_before','instruction_pointer_units','inputs','effect']) ||
            !['backend_instance_id','session_id','run_id'].every(k=>id(o[k])) || !['run_generation','invocation_id','record_sequence','pc_before'].every(k=>dec(o[k])) ||
            !digest(o.build_id) || !digest(o.program_sha256) || o.opcode!==r.opcode || o.handler_index!==r.opcode ||
            o.pc_before!==(r.opcode===2?'2':'8') || o.instruction_pointer_units!=='instruction-index' || !inputs(o.inputs) || !effect(o.effect))) return false;
        return row.status !== 'confirmed' || Boolean(o && same(r.expected,prediction) && same(o.effect,prediction) && o.inputs.left===r.inputs.left && o.inputs.right===r.inputs.right);
      }

      function sameVmOwnedExperimentRequest(left, right) {
        const fields=['command_id','fixture','workspace_digest','source_artifact_sha256','interpreter_artifact_id','finding_id','opcode','effect_id'];
        return Boolean(left && right && fields.every(key=>left[key]===right[key]) && left.inputs && right.inputs &&
          ['left','right'].every(key=>left.inputs[key]===right.inputs[key]) && left.expected && right.expected &&
          ['operation','value','next_pc','branch_taken'].every(key=>left.expected[key]===right.expected[key]));
      }

      function isVmHostLinksDocument(document, workspaceDocument) {
        if (!vmWorkspaceExact(document, ['contract_version', 'document_kind', 'workspace_document_digest', 'workspaces', 'document_digest']) ||
          document.contract_version !== 1 || document.document_kind !== 'vm-host-links' ||
          !vmWorkspaceDigest(document.document_digest) || !vmWorkspaceDigest(document.workspace_document_digest) ||
          document.workspace_document_digest !== workspaceDocument?.document_digest ||
          // Every workspace since producer 2.21.0 of the workspace document; earlier ones kept 256.
          !Array.isArray(document.workspaces)) return false;
        const categories = ['canvas', 'webgl', 'web_audio', 'navigator', 'permissions', 'storage', 'webrtc', 'network', 'runtime'];
        const types = ['api_call', 'property_read', 'request_started', 'request_initiated', 'request_redirected', 'response_started', 'response_completed', 'request_completed', 'request_failed'];
        const omissions = ['dispatch-samples-unavailable', 'dispatch-sample-retention-limit', 'host-events-unavailable'];
        const count = value => isSafeIntegerInRange(value, 0, Number.MAX_SAFE_INTEGER);
        const id = value => isCanonicalInteger(value, 0n, uint64Max);
        const sources = new Set();
        const workspaces = vmFirstByKey(workspaceDocument.workspaces, item => `${item.interpreter_artifact_id}:${item.source_artifact_sha256}`);
        for (const row of document.workspaces) {
          if (!vmWorkspaceExact(row, ['interpreter_artifact_id', 'source_artifact_sha256', 'links', 'frame_host_records',
            'attributed_host_records', 'events_filter', 'omissions']) ||
            sources.has(row.interpreter_artifact_id) || !Array.isArray(row.links) ||
            !count(row.frame_host_records) || !count(row.attributed_host_records) ||
            row.attributed_host_records > row.frame_host_records || row.links.length > row.attributed_host_records ||
            !vmWorkspaceExact(row.events_filter, ['session_id', 'navigation_id', 'frame_id']) ||
            !Object.values(row.events_filter).every(id) ||
            !Array.isArray(row.omissions) || row.omissions.length > 3 || new Set(row.omissions).size !== row.omissions.length ||
            !row.omissions.every(reason => omissions.includes(reason))) return false;
          sources.add(row.interpreter_artifact_id);
          const workspace = workspaces.get(`${row.interpreter_artifact_id}:${row.source_artifact_sha256}`);
          if (!workspace) return false;
          // The workspace's samples by their own event, which a position names.
          const samplesAt = vmGroupByKey([...workspace.samples, ...(workspace.native_guest_samples ?? [])], sample => vmSampleEventKey(sample.event));
          const hosts = new Set();
          for (const link of row.links) {
            if (!vmWorkspaceExact(link, ['host_event', 'category', 'type', 'state', 'reason', 'guest_position']) ||
              !vmSampleEvent(link.host_event) || !categories.includes(link.category) || !types.includes(link.type) ||
              !['observed', 'correlated', 'unknown'].includes(link.state)) return false;
            const key = vmSampleEventKey(link.host_event);
            if (hosts.has(key)) return false;
            hosts.add(key);
            const position = link.guest_position;
            if (link.state !== 'observed') {
              if (position !== null || !['dispatch-samples-unavailable', 'guest-position-unproven'].includes(link.reason)) return false;
              continue;
            }
            if (link.reason !== 'direct-dispatch-parent' || !vmWorkspaceExact(position, ['sample_event', 'invocation_event',
              'invocation_id', 'instruction_pointer', 'instruction_pointer_units']) || !vmSampleEvent(position.sample_event) ||
              !vmSampleEvent(position.invocation_event) || !isCanonicalInteger(position.invocation_id, 1n, uint64Max) ||
              !['byte-offset', 'instruction-index'].includes(position.instruction_pointer_units) ||
              !isSafeIntegerInRange(position.instruction_pointer, 0, 0xffffffff) ||
              position.sample_event.session_id !== link.host_event.session_id || position.sample_event.process_id !== link.host_event.process_id ||
              BigInt(position.sample_event.sequence_number) >= BigInt(link.host_event.sequence_number) ||
              !(samplesAt.get(vmSampleEventKey(position.sample_event)) ?? []).some(sample => sample.provenance === undefined && (sample.interpretation === undefined || sample.interpretation === 'verified-dataflow') && (sample.host_import_call_offsets === undefined || sample.host_import_call_offsets.length > 0) && vmSampleEventKey(sample.event) === vmSampleEventKey(position.sample_event) &&
                sample.invocation_event && vmSampleEventKey(sample.invocation_event) === vmSampleEventKey(position.invocation_event) &&
                sample.invocation_id === position.invocation_id && sample.instruction_pointer === position.instruction_pointer &&
                sample.instruction_pointer_units === position.instruction_pointer_units)) return false;
          }
        }
        return true;
      }

      function vmBrowserInternalSourceUrl(url) {
        return typeof url === 'string' && /^(?:about|brave|chrome|chrome-extension|chrome-search|chrome-untrusted|devtools|edge):/i.test(url);
      }

      function vmBoundedSourceUrl(url) {
        return typeof url === 'string' ? url.slice(0, 2048) : '';
      }

      function vmHostLinkOmissionText(reason) {
        return {
          'dispatch-samples-unavailable': 'No retained native dispatch samples. guest_position stays null. Static handlers can still be listed. This is the missing sampler, not an empty workspace.',
          'dispatch-sample-retention-limit': 'Accepted samples were dropped from the retained set, so those samples cannot prove a guest position.',
          'host-events-unavailable': 'No host event shared this interpreter session, navigation, and frame.'
        }[reason] ?? String(reason ?? '');
      }

      function vmHostLinkLine(link) {
        const event = link?.host_event ?? {};
        const position = link?.guest_position;
        const positionText = position && typeof position === 'object' && Number.isInteger(position.instruction_pointer)
          ? `guest_position PC ${position.instruction_pointer} (${position.instruction_pointer_units})`
          : 'guest_position null';
        return `${link?.category}/${link?.type} · event ${event.session_id}:${event.process_id}:${event.sequence_number} · state ${link?.state} · reason ${link?.reason} · ${positionText}`;
      }

      // Rows are the host events a retained VM record directly parents; the
      // rest of the frame is a count the Events API lists with events_filter.
      function vmHostRecordCountText(row) {
        const frame = Number.isSafeInteger(row?.frame_host_records) ? row.frame_host_records : 0;
        const named = Number.isSafeInteger(row?.attributed_host_records) ? row.attributed_host_records : 0;
        const listed = Array.isArray(row?.links) ? row.links.length : 0;
        const records = value => `${value.toLocaleString('en-US')} host event${value === 1 ? '' : 's'}`;
        if (frame === 0) return null;
        const share = frame === 1 ? 'shares' : 'share', name = named === 1 ? 'names' : 'name';
        return `${records(frame)} ${share} this frame and ${named.toLocaleString('en-US')} ${name} this interpreter. ` +
          `${listed.toLocaleString('en-US')} with a VM-record parent ${listed === 1 ? 'is' : 'are'} listed; the others have no guest position to show.`;
      }

      function vmHostLinksView(row) {
        if (!row) {
          return {
            bound: false,
            staticOnly: false,
            headline: 'Guest position unknown: no proven host-to-dispatch link is available.',
            omissionLines: [],
            lines: []
          };
        }
        const omissions = Array.isArray(row.omissions) ? row.omissions : [];
        const links = Array.isArray(row.links) ? row.links : [];
        const staticOnly = omissions.includes('dispatch-samples-unavailable') && links.every(link =>
          link?.state === 'unknown' && link?.reason === 'dispatch-samples-unavailable' &&
          (link.guest_position === null || link.guest_position === undefined));
        const frameHosts = Number.isSafeInteger(row.frame_host_records) ? row.frame_host_records : 0;
        let headline;
        if (staticOnly && frameHosts > 0) {
          headline = 'Static only. Reason dispatch-samples-unavailable. guest_position is null on every listed row and unknown for every counted host event. Same session, navigation, and frame is correlation, not a proven Wasm loader and not request-value provenance. Static handlers stay listed. This is the missing sampler, not an empty workspace. Session sources lists stored artifacts only.';
        } else if (staticOnly) {
          headline = 'Static only. Reason dispatch-samples-unavailable. guest_position is null because no native dispatch samples were retained, and no host event shared this session, navigation, and frame (host-events-unavailable). This is not an empty workspace.';
        } else if (links.length === 0) {
          headline = 'Guest position unknown: no proven host-to-dispatch link is available.';
        } else {
          headline = 'A guest position is shown only for an exact retained dispatch parent. Other rows stay guest_position null. Shared scope is correlation, not request-value provenance.';
        }
        return {
          bound: true,
          staticOnly,
          headline,
          countLine: vmHostRecordCountText(row),
          omissionLines: omissions.map(reason => ({reason, detail: vmHostLinkOmissionText(reason)})),
          lines: links.map(vmHostLinkLine)
        };
      }

      function vmStaticSampleNoticeText(workspace) {
        if (!workspace || !Array.isArray(workspace.coverage?.omissions)) return null;
        if (workspace.coverage.omissions.some(row => row?.reason === 'caller-samples-unverified')) {
          return 'Caller-supplied dispatch reports are unverified, not native runtime observations. They do not confirm handlers, guest PC units or host-call causality. Native sampler omissions remain where no native samples were retained.';
        }
        if ((workspace.native_guest_sample_count ?? 0) > 0) return 'Native guest state observed. Actual local values and bytecode snapshots are interpreted by the retained adapter. Only verified guest semantics and exact synchronous host parents resolve guest positions; asynchronous causality and request-value provenance remain unproven.';
        if ((workspace.native_wasm_observation_count ?? 0) > 0) return 'Native Wasm dispatch observed. Exact physical br_table site and selector are retained; guest PC, guest opcode ISA and host-call causality remain unknown.';
        if (workspace.sample_count !== 0) return null;
        if (!workspace.coverage.omissions.some(row => row?.reason === 'sampler-unavailable')) return null;
        return 'Static only. sampler-unavailable. No dispatch samples were retained, so host links stay reason dispatch-samples-unavailable and guest_position null. Static handlers remain listed. This is the missing sampler, not an empty workspace. Real samples without rebuilding the browser come from reb-native-vm-fixture --emit-dispatch-events-v1.';
      }

      function vmSessionSourceGapText() {
        return 'No page or challenge JavaScript artifact is stored for this session. /api/artifacts lists receiver blobs only. A response is stored as JavaScript when the network tee sees a script resource type or a JavaScript MIME type. application/wasm and compile, module, or instantiate hooks store Wasm, often at a synthetic wasm:// URL, without copying the loader script. Fetch or XHR bodies with another MIME type, and generated source that misses the allocating-script hook, stay out of the store. chrome:// and other browser-UI scripts are noise, not the challenge loader.';
      }

      function vmSessionSourceJoin({artifacts, interpreterArtifactId, sessionId} = {}) {
        const scoped = sessionId !== undefined && sessionId !== null && String(sessionId).length > 0;
        const wanted = String(sessionId ?? '');
        const stored = [];
        if (scoped && Array.isArray(artifacts)) {
          for (const artifact of artifacts) {
            if (!artifact || String(artifact.session_id) !== wanted || typeof artifact.artifact_id !== 'string' || artifact.artifact_id.length === 0) continue;
            const url = vmBoundedSourceUrl(artifact.url);
            const kind = typeof artifact.kind === 'string' ? artifact.kind : 'unknown';
            const internal = kind === 'javascript' && vmBrowserInternalSourceUrl(url);
            const role = artifact.artifact_id === interpreterArtifactId ? 'interpreter'
              : kind === 'wasm' ? 'wasm'
              : kind === 'javascript' && !internal ? 'page-javascript'
              : internal ? 'browser-noise'
              : 'other';
            stored.push({
              record: 'artifact',
              role,
              artifact_id: artifact.artifact_id,
              kind,
              url,
              capture_origin: typeof artifact.capture_origin === 'string' ? artifact.capture_origin.slice(0, 64) : 'unknown',
              byte_size: artifact.byte_size,
              relation: role === 'interpreter'
                ? 'Selected interpreter module. Stored artifact bytes. Not a guest position.'
                : 'Same evidence session. Shared session is correlation, not proof this file loaded or called the interpreter, and not a guest position.'
            });
          }
        }
        const pageJavaScriptCount = stored.filter(row => row.role === 'page-javascript' ||
          (row.role === 'interpreter' && row.kind === 'javascript' && !vmBrowserInternalSourceUrl(row.url))).length;
        return {
          scoped,
          stored,
          pageJavaScriptCount,
          omission: scoped && pageJavaScriptCount === 0 ? 'no-page-javascript-artifact' : null,
          gapText: scoped && pageJavaScriptCount === 0 ? vmSessionSourceGapText() : null
        };
      }
