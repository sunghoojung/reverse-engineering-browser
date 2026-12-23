// Evidence models: the event vocabulary and field ranges, payload and integer
// checks, sequence gaps and queue drops, named gaps and their chip glossary,
// the capture gap classes and the event window. Its evidence_models_*.js
// parts load right after it in index.html and share one page scope. No DOM
// or network access.

      const eventCategories = new Set([
        'unknown', 'canvas', 'webgl', 'web_audio', 'navigator', 'permissions',
        'storage', 'webrtc', 'wasm', 'network', 'vm', 'artifact', 'runtime'
      ]);
      const fingerprintSignalCategories = new Set([
        'canvas', 'webgl', 'web_audio', 'navigator', 'permissions', 'storage', 'webrtc',
        'runtime'
      ]);
      // What the page did to a surface: a call or a property read. The same
      // categories also carry the browser's own records (capture_stream_end,
      // gaps, broker refusals) and debugger watches, whose payloads are not an
      // operation name.
      const fingerprintSignalTypes = new Set(['api_call', 'property_read']);
      // A named gap limits only the surface that shows its own category.
      const networkGapCategories = new Set(['network']);
      const vmGapCategories = new Set(['vm', 'wasm']);
      // V8's largest Wasm module (kV8MaxWasmModuleSize) bounds a byte offset in
      // one; include/reb/wasm_dispatch.hpp kWasmModuleByteOffsetLimit.
      const WASM_MODULE_OFFSET_LIMIT = 2 ** 30;
      // A guest sample's index is below its recipe's limit, a Chromium JSON
      // integer; include/reb/wasm_guest.hpp kWasmGuestSampleIndexLimit.
      const WASM_GUEST_SAMPLE_INDEX_LIMIT = 2 ** 31 - 1;

      function fingerprintEventsFromEvents(events) {
        return events.filter(event => fingerprintSignalCategories.has(event.category) && fingerprintSignalTypes.has(event.type));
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
          'capture_stream_end',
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
        'cookie_list', 'stack', 'wasm_error'
      ]);
      // Every kind Sources lists, plus Canvas images. Traffic reads a request's other
      // records by ID, so only these need the artifact catalog past its unfiltered prefix.
      const catalogOnlyArtifactKinds = [...artifactKinds].filter(kind => !networkRequestArtifactKinds.has(kind) && kind !== 'stack' && kind !== 'wasm_error');
      const artifactCaptureOrigins = new Set([
        'unknown', 'network_response', 'dynamic_javascript', 'webassembly_compile',
        'webassembly_module', 'webassembly_instantiate', 'canvas_to_data_url',
        'runtime_typed_array',
        'runtime_allocating_script', 'native_wasm_guest', 'network_request', 'request_stack', 'stack_script',
        'compiled_script', 'webassembly_streaming', 'webassembly_embedder_compile',
        'webassembly_imported', 'webassembly_deserialized', 'webassembly_validate',
        'shields_injected'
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

      // Why a store refused a save, or null while its outcome is unknown: no
      // error document came, or the store says it replaced the file and only
      // the disk did not confirm it.
      function saveRefusal(response, body) {
        return !response.ok && typeof body?.error === 'string' && body.code !== 'command_outcome_unknown'
          ? body.error.replace(/\.$/u, '') : null;
      }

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

      // Orders two canonical unsigned decimals exactly, and without the two
      // BigInts per comparison that a sort of a whole session cannot afford.
      function compareDecimalFields(left, right, field) {
        const a = String(left[field]), b = String(right[field]);
        return a.length - b.length || (a < b ? -1 : a > b ? 1 : 0);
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
      // The browser's own ceilings. It names each record it refused in that
      // record's sequence slot, so these count lost records, not filled limits.
      const browserLimitRefusalReasons = new Set([
        'native_wasm_dispatch_browser_budget_incomplete', 'native_wasm_indirect_browser_budget_incomplete',
        'native_wasm_dispatch_browser_function_budget_incomplete', 'native_wasm_indirect_browser_function_budget_incomplete',
        'native_wasm_indirect_browser_site_budget_incomplete', 'native_guest_browser_sample_budget'
      ]);
      // Allow and deny decisions. They are not capacity losses and they do not
      // spend a sample slot. The reason string stays in the sentence.
      const samplePolicyFilterGapLabels = new Map([
        ['native_wasm_dispatch_filtered', 'Wasm br_table'],
        ['native_wasm_indirect_filtered', 'Wasm call_indirect'],
        ['native_wasm_dispatch_browser_filtered', 'Wasm br_table (browser)'],
        ['native_wasm_indirect_browser_filtered', 'Wasm call_indirect (browser)']
      ]);
      // The rule the backend uses (excluded_by_filter in session_summary/meanings.rs),
      // so a filter reason without a label here is no loss either.
      const isSamplePolicyReason = reason => reason.endsWith('_filtered');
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
          matches: gap => !samplingBudgetGapLabels.has(gap.reason) && !isSamplePolicyReason(gap.reason) &&
            !moduleBacklogGapLabels.has(gap.reason),
          detail: 'A capture stage reported this evidence as lost.'},
        {kind: 'backlog', tone: 'loss', noun: ['module backlog', 'module backlogs'], label: 'Module backlog',
          matches: gap => moduleBacklogGapLabels.has(gap.reason),
          detail: 'The renderer\'s artifact credit had too little room left for Wasm records\' module copies, so they were not sent. Each count is one stream\'s sample window, or one guest adapter configuration, not a record.'},
        {kind: 'browser_limit', tone: 'loss', noun: ['record past a browser limit', 'records past a browser limit'], label: 'Past a browser limit',
          matches: gap => browserLimitRefusalReasons.has(gap.reason),
          detail: 'The browser refused each of these records for passing its own sampling limit.'},
        {kind: 'budget', tone: 'limit', noun: ['sampling budget', 'sampling budgets'], label: 'Sampling budgets',
          matches: gap => samplingBudgetGapLabels.has(gap.reason) && !browserLimitRefusalReasons.has(gap.reason),
          detail: 'Retained observations are exact; later ones were not sampled. Each count is one time a limit filled, not a lost record.'},
        {kind: 'policy', tone: 'limit', noun: ['policy exclusion', 'policy exclusions'], label: 'Sample policy',
          matches: gap => isSamplePolicyReason(gap.reason),
          detail: 'The sample policy excluded these executions; none took a sample slot.'}
      ];
      function captureGapClasses({sequenceGaps = 0n, queueDrops = 0n, malformedLines = 0, namedGaps = [], brokerRefusals = []} = {}) {
        const classes = [];
        if (sequenceGaps > 0n) {
          classes.push({key: 'sequence', tone: 'loss', count: sequenceGaps, atLeast: state.sequenceGapsSaturated === true,
            noun: ['sequence gap', 'sequence gaps'], label: 'Sequence gaps',
            detail: 'Sequence IDs absent between the first and last record of a process; a late arrival can still close one. Browsers through v0.6.0 also skip one ID for each request body they read, and nothing is lost there.'});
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
            const windows = definition.kind === 'budget' && gaps.some(gap => wasmWindowBudgetReasons.has(gap.reason));
            classes.push({key: `${definition.kind}:${category}`, tone: definition.tone, count: namedGapTotal(gaps), atLeast: false,
              noun: definition.noun, suffix: `(${category})`, label: `${definition.label} · ${category}`,
              detail: windows ? `${definition.detail} A session started with Every Wasm record has no Wasm window to fill.` : definition.detail,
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

      // The status bar's one gap chip, in the tone of the worst class, opening
      // one row per class. Its total is lost evidence only: a sampling budget
      // counts times a limit filled and a policy exclusion the session's own
      // choice, so neither is a lost record. Both are named beside the total and
      // keep their counts in the breakdown. Nothing when every count is zero. A
      // single class keeps its own noun.
      function captureGapStatusChip(classes, actions = []) {
        if (!classes.length) return null;
        if (classes.length === 1) {
          const single = captureGapClassChip(classes[0], {actions});
          return {...single, key: 'gaps', prefer: 'above'};
        }
        const losses = classes.filter(gapClass => gapClass.tone === 'loss');
        const limits = classes.filter(gapClass => gapClass.tone !== 'loss');
        const total = losses.reduce((sum, gapClass) => sum + gapClass.count, 0n);
        const atLeast = losses.some(gapClass => gapClass.atLeast);
        const lost = `${atLeast ? '≥' : ''}${RebEvidenceChips.formatCount(total)} ${total === 1n && !atLeast ? 'gap' : 'gaps'}`;
        const text = !losses.length ? 'Capture limits' : limits.length ? `${lost} · capture limits` : lost;
        const overlap = classes.some(gapClass => gapClass.key === 'drops') && classes.some(gapClass => gapClass.key === 'sequence');
        const notes = [overlap ? 'Counts can overlap: a queue drop can also leave a sequence gap.' : '',
          losses.length && limits.length ? 'The total counts lost evidence. Capture limits are listed here and not added to it.' : ''];
        return {key: 'gaps', tone: losses.length ? 'loss' : 'limit', text, prefer: 'above',
          name: `${text} in ${eventCountScopeLabel()}`,
          breakdown: {title: losses.length ? 'Capture gaps' : 'Capture limits', scope: eventCountScopeTitle(),
            rows: [...losses, ...limits].map(gapClass => ({label: gapClass.label, count: gapClass.count, atLeast: gapClass.atLeast, tone: gapClass.tone,
              detail: gapClass.detail, reasons: gapClass.reasons})),
            note: notes.filter(Boolean).join(' '), actions}};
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

      // Named markers are capture limits in their own category and are not in
      // queue_drops (protocol/http-api.md).
      function shownQueueDrops() {
        return typeof state.queueDrops === 'bigint' ? state.queueDrops : countReportedQueueDrops(state.events);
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
      function fingerprintCoverageNotice(gapCount, reportedDrops, scope = 'the stored capture', namedGaps = []) {
        const limits = [];
        if (scope === 'the scanned tail') limits.push('gap counts cover only the newest 64 MiB');
        if (gapCount > 0n) limits.push(`${state.sequenceGapsSaturated ? 'at least ' : ''}${countText(gapCount, 'sequence-gap ID was', 'sequence-gap IDs were')} observed in ${scope}`);
        if (reportedDrops > 0n) limits.push(`${state.queueDropsSaturated ? 'at least ' : ''}${countText(reportedDrops, 'queue drop was', 'queue drops were')} reported in ${scope} (may overlap sequence gaps)`);
        const filters = namedGaps.filter(gap => isSamplePolicyReason(gap.reason));
        const losses = namedGaps.filter(gap => !samplingBudgetGapLabels.has(gap.reason) && !isSamplePolicyReason(gap.reason));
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

      // The completeness verdict of an ended session (GET
      // /api/session/completeness) as the status bar's chip. The backend
      // decides; this words it. Each verdict is a plain phrase beside a tone,
      // and the panel lists what is missing, worst first, so the word is never
      // the only channel: a lost record, a record that is not shown and a
      // switch left off on purpose each carry their own label.
      const COMPLETENESS_VERDICTS = {
        complete: {text: 'Capture complete', tone: 'ok',
          detail: 'Every record this capture produced is in the session folder.'},
        // Whole, not a warning: the session's own settings (browser-internal and
        // extension traffic are off by default) left things out on purpose, and
        // nothing it captured is missing. Same word and tone as `complete`; the
        // panel, one click away, lists what was left out and says so.
        complete_with_named_exclusions: {text: 'Capture complete', tone: 'ok',
          detail: 'Every record this capture produced is here. Nothing is missing: what is listed below was left out on purpose by this session\'s own settings.',
          name: 'what was left out on purpose is listed in its panel'},
        unproven: {text: 'Not proven complete', tone: 'limit',
          detail: 'Nothing is proven lost, but records that would show the capture is whole are missing or disagree. Do not read this session as complete.'},
        incomplete: {text: 'Capture incomplete', tone: 'loss',
          detail: 'Evidence was lost. What is missing is listed.'}
      };
      const COMPLETENESS_CERTAINTY = {
        loss: {rank: 0, prefix: 'Lost', tone: 'loss'},
        unproven: {rank: 1, prefix: 'Not shown', tone: 'limit'},
        exclusion: {rank: 2, prefix: 'Left out', tone: undefined}
      };
      const COMPLETENESS_ROWS = 12;

      // The answer when it is one this chip can word: a known verdict and a
      // list of causes that each name a certainty, a code and a message.
      function isCompletenessAnswer(value) {
        return isPlainObject(value) && Object.hasOwn(COMPLETENESS_VERDICTS, value.verdict) && Array.isArray(value.causes) &&
          value.causes.every(cause => isPlainObject(cause) && Object.hasOwn(COMPLETENESS_CERTAINTY, cause.certainty) &&
            typeof cause.code === 'string' && /^[a-z0-9_]{1,80}$/.test(cause.code) && typeof cause.message === 'string');
      }

      // `read` is {status: 'loading' | 'ready' | 'failed', answer, reason}. A
      // failed read keeps the last answer it had, so the chip never replaces a
      // verdict with an apology.
      function completenessStatusChip(read) {
        const answer = isCompletenessAnswer(read?.answer) ? read.answer : null;
        if (!answer) {
          const failed = read?.status === 'failed';
          return {key: 'completeness-unread', tone: 'neutral', text: failed ? 'Completeness not read' : 'Checking completeness…',
            name: failed ? 'Capture completeness could not be read' : 'Reading capture completeness',
            description: failed ? `The session's completeness verdict could not be read${read.reason ? `: ${read.reason}` : ''}. Evidence is unchanged.`
              : 'Reading whether this session holds everything its capture produced.'};
        }
        const verdict = COMPLETENESS_VERDICTS[answer.verdict];
        const causes = answer.causes
          .map((cause, index) => ({cause, index, kind: COMPLETENESS_CERTAINTY[cause.certainty]}))
          .sort((a, b) => a.kind.rank - b.kind.rank || a.index - b.index);
        const rows = causes.slice(0, COMPLETENESS_ROWS).map(({cause, kind}) => {
          const row = {label: `${kind.prefix}: ${cause.code.replaceAll('_', ' ')}`, detail: cause.message};
          if (kind.tone) row.tone = kind.tone;
          if (typeof cause.count === 'string' && /^(?:0|[1-9][0-9]{0,19})$/.test(cause.count)) row.count = BigInt(cause.count);
          return row;
        });
        const notes = [];
        if (typeof answer.qualifier === 'string' && answer.qualifier) notes.push(`${answer.qualifier[0].toUpperCase()}${answer.qualifier.slice(1)}.`);
        if (causes.length > rows.length) notes.push(`${RebEvidenceChips.formatCount(causes.length - rows.length)} more are not listed here.`);
        return {key: 'completeness', tone: verdict.tone, text: verdict.text, prefer: 'above',
          name: `Capture completeness: ${verdict.text.toLowerCase()}${verdict.name ? `, ${verdict.name}` : ''}${answer.qualifier ? `, ${answer.qualifier}` : ''}`,
          breakdown: {title: 'Capture completeness', scope: 'this session', detail: verdict.detail, rows, note: notes.join(' ')}};
      }
