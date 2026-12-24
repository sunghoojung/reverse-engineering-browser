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
          'capture_stream_end', 'websocket_recorder', 'websocket_opened', 'websocket_messages', 'websocket_closed',
          'debugger_attached', 'debugger_paused', 'debugger_resumed', 'debugger_breakpoint'
        ])
      };
      // Scheme classes of protocol/native-network-v3.md; absent means 0.
      const requestSchemeClassNames = new Map([[1, 'http'], [2, 'https'], [3, 'ws'], [4, 'wss'], [5, 'data'],
        [6, 'blob'], [7, 'file'], [8, 'chrome-extension'], [15, 'other'], [16, 'chrome'], [17, 'chrome-untrusted'],
        [18, 'brave'], [19, 'devtools'], [20, 'chrome-search']]);
      const schemeClassTypes = new Set(['request_initiated', 'request_started', 'request_completed', 'request_failed',
        'memory_cache_reuse']);
      // Loader kinds: browser 1..12 on request_started, renderer 16..22 on
      // request_initiated and memory_cache_reuse. 11 is a CORS preflight, which
      // names the request_started of the request it was sent for.
      const loaderKindValid = event => event.protocol_version === 3 && event.category === 'network' &&
        Number.isInteger(event.loader_kind) && (event.type === 'request_started'
          ? event.loader_kind >= 1 && event.loader_kind <= 12 && (event.loader_kind !== 11 ||
            (event.request_id !== '0' && event.initiator_process_id === 0 && event.initiator_request_id === 0 &&
              BigInt(event.parent_event_id) > 0n && BigInt(event.parent_event_id) < BigInt(event.sequence_number)))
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
      const lifecycleRanks = new Map([
        ['request_initiated', 1], ['request_started', 2], ['request_redirected', 3],
        ['response_started', 4], ['response_completed', 5], ['request_completed', 5],
        ['request_failed', 5], ['memory_cache_reuse', 5]
      ]);
      const networkLifecycleTypes = new Set(lifecycleRanks.keys());
      // Children of a lifecycle record (protocol/native-network-v2.md and v3).
      // They describe a request; they never advance its lifecycle rank.
      const networkRequestDetailTypes = new Set(['request_target', 'request_body', 'response_body', 'request_headers',
        'response_headers', 'cookie_list', 'request_initiator_stack', 'navigation_initiator_link', 'request_watch_match',
        'websocket_opened', 'websocket_messages', 'websocket_closed']);
      // Session-level network records the backend keeps in its network window.
      const networkContextTypes = new Set(['capture_exclusion', 'tab_set', 'request_tab_link',
        'request_extension_link', 'websocket_recorder']);
      const networkRequestArtifactKinds = new Set(['request_body', 'request_target', 'request_headers', 'response_headers',
        'cookie_list']);
      const artifactKinds = new Set([
        'javascript', 'wasm', 'source_map', 'response_body', 'canvas_data_url',
        'bytecode_buffer', 'wasm_guest_adapter', 'request_body', 'request_target', 'request_headers', 'response_headers',
        'cookie_list', 'stack', 'wasm_error', 'websocket_messages'
      ]);
      // Every kind Sources lists, plus Canvas images. Traffic reads a request's other
      // records by ID, so only these need the artifact catalog past its unfiltered prefix.
      const catalogOnlyArtifactKinds = [...artifactKinds].filter(kind => !networkRequestArtifactKinds.has(kind) &&
        !['stack', 'wasm_error', 'websocket_messages'].includes(kind));
      const artifactCaptureOrigins = new Set([
        'unknown', 'network_response', 'dynamic_javascript', 'webassembly_compile',
        'webassembly_module', 'webassembly_instantiate', 'canvas_to_data_url',
        'runtime_typed_array',
        'runtime_allocating_script', 'native_wasm_guest', 'network_request', 'request_stack', 'stack_script',
        'compiled_script', 'webassembly_streaming', 'webassembly_embedder_compile',
        'webassembly_imported', 'webassembly_deserialized', 'webassembly_validate',
        'shields_injected', 'websocket'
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
      // held them per configuration, their _browser_ function and site reasons,
      // and budgets for tracked calls. Filter reasons are policy exclusions, and module backlog
      // reasons have their own class. Every other reason, known or not, is
      // reported as lost.
      const samplingBudgetReasons = new Set([
        'native_wasm_dispatch_budget_incomplete', 'native_wasm_dispatch_browser_budget_incomplete',
        'native_wasm_indirect_budget_incomplete', 'native_wasm_indirect_browser_budget_incomplete',
        'native_wasm_dispatch_function_budget_incomplete', 'native_wasm_dispatch_browser_function_budget_incomplete',
        'native_wasm_indirect_function_budget_incomplete', 'native_wasm_indirect_browser_function_budget_incomplete',
        'native_wasm_dispatch_site_budget_incomplete',
        'native_wasm_indirect_site_budget_incomplete', 'native_wasm_indirect_browser_site_budget_incomplete',
        'native_wasm_execution_budget_incomplete', 'native_wasm_execution_browser_budget_incomplete',
        'native_js_dispatch_budget_incomplete', 'native_js_dispatch_site_budget_incomplete',
        'native_js_invocation_budget_incomplete', 'native_js_invocation_site_budget_incomplete',
        'native_js_invocation_request_budget_incomplete',
        'native_guest_sample_limit', 'native_guest_browser_sample_budget'
      ]);
      // Renderer window limits. After one, an execution of a br_table or a
      // call_indirect keeps an overflow identity, and a run result keeps nothing.
      const wasmWindowBudgetReasons = new Set([
        'native_wasm_dispatch_budget_incomplete', 'native_wasm_indirect_budget_incomplete',
        'native_wasm_dispatch_function_budget_incomplete', 'native_wasm_indirect_function_budget_incomplete',
        'native_wasm_dispatch_site_budget_incomplete', 'native_wasm_indirect_site_budget_incomplete',
        'native_wasm_execution_budget_incomplete'
      ]);
      // The browser's own ceilings. It names each record it refused in that
      // record's sequence slot, so these count lost records, not filled limits.
      const browserLimitRefusalReasons = new Set([
        'native_wasm_dispatch_browser_budget_incomplete', 'native_wasm_indirect_browser_budget_incomplete',
        'native_wasm_dispatch_browser_function_budget_incomplete', 'native_wasm_indirect_browser_function_budget_incomplete',
        'native_wasm_indirect_browser_site_budget_incomplete', 'native_wasm_execution_browser_budget_incomplete',
        'native_guest_browser_sample_budget'
      ]);
      // Allow and deny decisions. They are not capacity losses and they do not
      // spend a sample slot. The rule the backend uses (excluded_by_filter in
      // session_summary/meanings.rs), so every filter reason is no loss.
      const samplePolicyReasons = ['native_wasm_dispatch_filtered', 'native_wasm_indirect_filtered',
        'native_wasm_dispatch_browser_filtered', 'native_wasm_indirect_browser_filtered'];
      const isSamplePolicyReason = reason => reason.endsWith('_filtered');
      // Wasm records whose module copy the renderer's artifact credit had too
      // little room for (#561). From the next paired Brave build each stream
      // names this once per sample window and a guest adapter once per
      // configuration, so the count is windows or configurations, not records.
      // native_wasm_module_backlog, from builds through v0.6.0, named each
      // refused record and stays a reported loss.
      const moduleBacklogReasons = new Set(['native_wasm_dispatch_module_backlog', 'native_wasm_indirect_module_backlog',
        'native_wasm_execution_module_backlog', 'native_guest_module_backlog']);

      // What a native reason is about, by the stream its name starts with.
      const gapSubjects = [['native_wasm_dispatch_', 'Wasm br_table steps'], ['native_wasm_indirect_', 'Wasm call_indirect steps'],
        ['native_wasm_execution_', 'Wasm run results'], ['native_wasm_', 'Wasm records'], ['native_guest_', 'Wasm guest steps'],
        ['native_js_dispatch_', 'JavaScript dispatch steps'], ['native_js_invocation_request_', 'Requests of tracked calls'],
        ['native_js_invocation_', 'Tracked calls'], ['native_script_cookie_reads_', 'Cookie reads'],
        ['native_vm_step_counts_', 'Left out VM steps'], ['native_gap_reasons_', 'Reasons for gaps']];
      const keptAfterLimit = reason => reason.startsWith('native_wasm_execution_') ? 'After it, nothing is kept of them. The next second samples again.'
        : 'After it, only where they ran is kept, up to a limit, then how many. The next second samples again.';
      // One named gap in plain words: `label` says what happened to what,
      // `meaning` what that leaves the reader with. Read from the reason's shape,
      // in the order the backend's session summary reads it (gap_meaning in
      // session_summary/meanings.rs), so a reason no list here holds still reads
      // as a sentence. The reason itself always stays beside its words.
      function namedGapWords(reason) {
        const subject = gapSubjects.find(([start]) => reason.startsWith(start))?.[1];
        // `times` marks a count of how often it happened, not of records.
        const words = (what, meaning, kind = 'loss', times = kind !== 'loss') => ({label: subject ? `${subject} ${what}` : null, meaning, kind, times});
        const slot = /^native_js_invocation_site_(\d+)_(compiled_before_arming|unsupported_function)$/.exec(reason);
        if (slot) {
          return slot[2] === 'compiled_before_arming'
            ? words(`not recorded: site ${slot[1]} compiled too early`, `Call site ${slot[1]} was compiled before it was tracked, so its calls were not recorded.`)
            : words(`not recorded: site ${slot[1]} not trackable`, `Call site ${slot[1]} is a generator, a constructor or an initializer, which is not tracked.`);
        }
        if (reason === 'service_worker_end_lost') return words('', 'A service worker request\'s end record was lost, so its row reads End lost instead of Pending.');
        // A page process ended with these in hand. One gap is one process.
        if (reason === 'native_script_cookie_reads_unwritten') return words('not counted: page ended first', 'A page\'s process ended before it wrote its last counts, or was still inside a cookie read, so its last reads are missing from the counts. Each count is one renderer process.', 'loss', true);
        if (reason === 'native_vm_step_counts_unwritten') return words('not counted: page ended first', 'A page\'s process ended before it wrote its last counts, so the number of steps left out is too low. Each count is one renderer process.', 'loss', true);
        if (reason === 'native_gap_reasons_unwritten') return words('not written: page ended first', 'A page\'s process ended while a full queue kept it from giving a reason, so something of that page can be missing without one. Each count is one renderer process.', 'loss', true);
        if (reason === 'native_js_invocation_ids_exhausted') return words('not recorded: no numbers left', 'This renderer process used every call number V8 has, so its later calls were not recorded.');
        if (reason === 'native_js_dispatch_ids_exhausted') return words('not recorded: no numbers left', 'One V8 isolate, the documents\' or one worker\'s, used every number it has for these, so its later ones were not recorded.');
        if (reason.endsWith('_module_backlog')) {
          const unit = reason === 'native_wasm_module_backlog' ? 'Each count is one record.'
            : reason.startsWith('native_guest_') ? 'Each count is one guest adapter setup, not one step.'
              : reason.startsWith('native_wasm_execution_') ? 'Each count is one second of sampling, not one result, and nothing else is kept of them.'
                : 'Each count is one second of sampling, not one step. Only where they ran is kept, up to a limit, then how many.';
          return words('not sent: modules still copying', `The browser was still copying out earlier Wasm modules, so these were not sent. ${unit}`,
            'loss', reason !== 'native_wasm_module_backlog');
        }
        if (isSamplePolicyReason(reason)) return words('left out by your filter', 'This session\'s own module or function filter left these out. They took no place in the sample.', 'policy');
        if (/limit_or_invalid|module_invalid/.test(reason)) return words('refused: not valid', 'These were malformed or larger than the format allows, so they were refused.');
        if (browserLimitRefusalReasons.has(reason)) return words('refused: over the browser\'s limit', 'These were over the browser\'s own limit, so it refused them and they were not kept.');
        if (wasmWindowBudgetReasons.has(reason)) {
          const [one, limit] = /_site_/.test(reason) ? ['One call site ran', 'limit per call site'] : /_function_/.test(reason) ? ['One function ran', 'limit per function'] : ['The page ran', 'limit per second'];
          return words(`skipped: ${limit}`, `${one} more of these in a second than this session samples. Every one up to the limit is exact. ${keptAfterLimit(reason)}`, 'limit');
        }
        if (/_parent_/.test(reason)) return words('recorded without a link', 'What they ran under could not be established, so they are recorded without that link.');
        if (/budget|limit|capped/.test(reason)) return words('skipped: limit reached', 'This session\'s limit for these was reached. The ones kept are exact, and later ones were skipped.', 'limit');
        if (/document_unavailable/.test(reason)) return words('not kept: page already gone', 'Their page was already gone when they arrived, so they were not kept.');
        if (/transport_unavailable/.test(reason)) return words('not kept: could not be sent', 'They could not be sent to the browser, so they were not kept.');
        if (/input_unavailable/.test(reason)) return words('not kept: values not readable', 'Their values could not be read, so they were not kept.');
        if (/(artifact|module)_(unavailable|lost|or_document_lost)/.test(reason)) return words('not kept: module not stored', 'The Wasm module they belong to was not stored, so they were not kept.');
        if (/unavailable|lost/.test(reason)) return words('not recorded', 'Part of the capture was not available, so these were not recorded.');
        if (/unbound|unresolved/.test(reason)) return words('not kept: module unknown', 'The browser could not tell which Wasm module they belong to, so they were not kept.');
        if (/mismatch/.test(reason)) return words('not kept: not the one tracked', 'They came with another Wasm module or setup than the one this session tracks, so they were not kept.');
        if (/worker_unsupported|worklet_unsupported/.test(reason)) return words(`not sampled: in a ${/worklet/.test(reason) ? 'worklet' : 'worker'}`, `They ran in a ${/worklet/.test(reason) ? 'worklet' : 'worker'}, which is not sampled.`);
        if (/unsupported|left_liftoff/.test(reason)) return words('not sampled: other compiled code', 'They ran in compiled code this capture cannot sample, outside V8\'s Liftoff.');
        return words('not kept', 'The capture refused or dropped these.');
      }
      // One named gap and its count as part of a sentence, such as "Wasm br_table
      // steps skipped 4 times (limit per second)".
      function namedGapSentence({reason, count}) {
        const {label, times} = namedGapWords(reason);
        const [what, why] = (label ?? RebEvidenceChips.reason(reason).label).split(': ');
        const shown = RebEvidenceChips.formatCount(count), one = BigInt(count) === 1n;
        const counted = what.replace(/^(Requests|Tracked)/, word => word.toLowerCase());
        return `${times ? `${what} ${gapTimes(shown, one)}` : `${shown} ${one ? counted.replace(/(call|record|request|result|step)s/, '$1') : counted}`}${why ? ` (${why})` : ''}`;
      }
      // A reason chip's words. One this page has no subject for reads as its own words.
      function namedGapReason(gap) {
        const {label, meaning, kind} = namedGapWords(gap.reason);
        return {token: gap.reason, count: gap.count, ...(label ? {label} : {}), meaning, kind};
      }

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

      // The glossary for reason chips: the named gaps this page knows by name.
      // The gap classes give every other reason its words by its shape.
      globalThis.RebEvidenceChips?.defineReasons(Object.fromEntries([...samplingBudgetReasons, ...samplePolicyReasons,
        ...moduleBacklogReasons, 'native_wasm_module_backlog', 'service_worker_end_lost'].map(reason => {
        const {label, meaning, kind} = namedGapWords(reason);
        return [reason, {label: label ?? 'Service worker end lost', meaning, kind}];
      })));

      // What a category's records are called in a sentence, and what a sampler
      // of it counts.
      const gapCategoryNames = {unknown: 'unidentified', vm: 'VM', wasm: 'Wasm', webgl: 'WebGL', web_audio: 'audio', webrtc: 'WebRTC', runtime: 'page'};
      const gapCategoryName = category => gapCategoryNames[category] ?? category.replaceAll('_', ' ');
      const gapRecords = (category, one = false, word = one ? 'record' : 'records') => `${gapCategoryName(category)} ${word}`;
      const gapSteps = category => vmGapCategories.has(category) ? gapRecords(category, false, 'steps') : gapRecords(category);
      const gapTimes = (count, one) => one ? 'once' : `${count} ${countWord(count, 'time')}`;
      const capitalized = text => `${text.charAt(0).toUpperCase()}${text.slice(1)}`;

      // Every class of missing or limited evidence the summaries count, one
      // entry per class and per named category, for the status bar's gap chip
      // and the Traffic and VM notices. A zero count is no entry, and a
      // saturated count is a lower bound. `text` is what the chip says and
      // `label` what its row says beside the count; a class whose count is
      // how often something happened counts in times.
      const namedGapClassDefinitions = [
        {kind: 'lost', tone: 'loss',
          matches: gap => !samplingBudgetReasons.has(gap.reason) && !isSamplePolicyReason(gap.reason) && !moduleBacklogReasons.has(gap.reason),
          text: (category, count, one) => `${count} ${gapRecords(category, one)} lost`, label: category => `${gapRecords(category)} lost`,
          detail: 'The capture saw these happen but could not keep them.'},
        {kind: 'backlog', tone: 'loss', times: true,
          matches: gap => moduleBacklogReasons.has(gap.reason),
          text: (category, count, one) => `${gapSteps(category)} not sent ${gapTimes(count, one)}`, label: category => `${gapSteps(category)} not sent`,
          detail: 'The browser was still copying out earlier Wasm modules, so these steps were not sent. The count is how often that happened, not how many steps are missing.'},
        {kind: 'browser_limit', tone: 'loss',
          matches: gap => browserLimitRefusalReasons.has(gap.reason),
          text: (category, count, one) => `${count} ${gapRecords(category, one)} over the browser's limit`, label: category => `${gapRecords(category)} over the browser's limit`,
          detail: 'The browser takes a limited number of these and refused the rest, so they were not kept.'},
        {kind: 'budget', tone: 'limit', times: true,
          matches: gap => samplingBudgetReasons.has(gap.reason) && !browserLimitRefusalReasons.has(gap.reason),
          text: (category, count, one) => `${gapSteps(category)} skipped ${gapTimes(count, one)}`, label: category => `${gapSteps(category)} skipped`,
          detail: 'The page ran more steps than this session samples, so some are missing. Those shown are exact. The count is how often a limit was reached, not how many steps are missing.'},
        {kind: 'policy', tone: 'limit', times: true,
          matches: gap => isSamplePolicyReason(gap.reason),
          text: (category, count, one) => `${gapSteps(category)} filtered out ${gapTimes(count, one)}`, label: category => `${gapSteps(category)} filtered out`,
          detail: 'This session\'s own module or function filter left these steps out.'}
      ];
      function captureGapClasses({sequenceGaps = 0n, queueDrops = 0n, malformedLines = 0, namedGaps = [], brokerRefusals = []} = {}) {
        const classes = [];
        const records = (count, one) => `${count} ${one ? 'record' : 'records'}`;
        if (sequenceGaps > 0n) {
          classes.push({key: 'sequence', tone: 'loss', count: sequenceGaps, atLeast: state.sequenceGapsSaturated === true,
            text: (count, one) => `${count} ${one ? 'record number' : 'record numbers'} missing`, label: 'Record numbers missing',
            detail: 'The browser numbers its records, and these numbers were never stored. A late record can still fill one. Browsers through v0.6.0 also skip one number for each request body they read, and nothing is lost there.'});
        }
        if (queueDrops > 0n) {
          classes.push({key: 'drops', tone: 'loss', count: queueDrops, atLeast: state.queueDropsSaturated === true,
            text: (count, one) => `${records(count, one)} dropped`, label: 'Records dropped',
            detail: 'The page made records faster than the browser could take them, so these were dropped. A dropped record can also leave its number missing.'});
        }
        if (malformedLines > 0) {
          classes.push({key: 'unreadable', tone: 'loss', count: BigInt(malformedLines), atLeast: false,
            text: (count, one) => `${count} unreadable ${one ? 'line' : 'lines'}`, label: 'Unreadable lines',
            detail: 'These stored lines are not valid records, so they were skipped. No other count includes them.'});
        }
        for (const definition of namedGapClassDefinitions) {
          const matching = namedGaps.filter(definition.matches);
          for (const category of [...new Set(matching.map(gap => gap.category))]) {
            const gaps = matching.filter(gap => gap.category === category);
            const windows = definition.kind === 'budget' && gaps.some(gap => wasmWindowBudgetReasons.has(gap.reason));
            classes.push({key: `${definition.kind}:${category}`, tone: definition.tone, count: namedGapTotal(gaps), atLeast: false,
              text: (count, one) => definition.text(category, count, one), label: capitalized(definition.label(category)), ...(definition.times ? {times: true} : {}),
              detail: windows ? `${definition.detail} A session started with Every Wasm record keeps them all.` : definition.detail,
              reasons: gaps.map(namedGapReason)});
          }
        }
        // Each record the broker refused at validation is lost but for the
        // broker_refusal standing in for it (protocol/broker-refusal-v1.md).
        for (const category of [...new Set(brokerRefusals.map(refusal => refusal.category))]) {
          const refusals = brokerRefusals.filter(refusal => refusal.category === category);
          classes.push({key: `refused:${category}`, tone: 'loss', count: namedGapTotal(refusals), atLeast: false,
            text: (count, one) => `${count} ${gapRecords(category, one)} refused`, label: capitalized(`${gapRecords(category)} refused`),
            detail: 'These records failed the format check, so what they held was not stored. A marker stands in for each.',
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
        const text = gapClass.text(`${gapClass.atLeast ? '≥' : ''}${RebEvidenceChips.formatCount(gapClass.count)}`, gapClass.count === 1n && !gapClass.atLeast);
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
        const text = !losses.length ? 'Some steps skipped' : limits.length ? `${lost} · some steps skipped` : lost;
        const overlap = classes.some(gapClass => gapClass.key === 'drops') && classes.some(gapClass => gapClass.key === 'sequence');
        const notes = [overlap ? 'Counts can overlap: a dropped record can also leave its number missing.' : '',
          losses.length && limits.length ? 'The total counts what was lost. Skipped steps are listed but not added to it.' : ''];
        return {key: 'gaps', tone: losses.length ? 'loss' : 'limit', text, prefer: 'above',
          name: `${text} in ${eventCountScopeLabel()}`,
          breakdown: {title: losses.length ? 'What is missing' : 'What was skipped', scope: eventCountScopeTitle(),
            rows: [...losses, ...limits].map(gapClass => ({label: gapClass.label, count: gapClass.count, atLeast: gapClass.atLeast, times: gapClass.times, tone: gapClass.tone,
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
        const parts = captureGapClasses({sequenceGaps: gapCount, queueDrops: reportedDrops, namedGaps}).map(gapClass => captureGapClassChip(gapClass).text);
        const checked = scope === 'the scanned tail' ? ' Only the newest 64 MiB was checked for missing records.' : '';
        return `Some fingerprint activity may be missing${parts.length ? `: ${parts.join(', ')} in ${scope}. The status bar says why` : ''}.${checked}`;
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
          detail: 'Some of what the page did is not in this session.'}
      };
      const COMPLETENESS_CERTAINTY = {
        loss: {rank: 0, group: 'Missing', tone: 'loss'},
        unproven: {rank: 1, group: 'Not proven', tone: 'limit'},
        exclusion: {rank: 2, group: 'Left out on purpose', tone: undefined}
      };
      // Each cause code of protocol/capture-completeness-v1.md in plain words. The
      // event broker, which stores the records, is "the capture" here, and the
      // artifact receiver, which stores scripts, modules and bodies, is "file
      // storage". A code this list lacks reads as its own words.
      const COMPLETENESS_CAUSES = {
        store_lines_missing: 'Stored records are gone', store_lines_extra: 'More records stored than written',
        refusal_records_differ: 'Refusal counts disagree', derived_store_missing: 'A request file is gone',
        derived_store_damaged: 'A request file is damaged', derived_store_unchecked: 'A request file was not checked in time',
        recording_files_missing: 'Recording files are gone', recording_files_damaged: 'Recording files are damaged',
        recording_files_unlisted: 'Unknown files in the recording', recording_files_unchecked: 'Recording files not checked in time',
        capture_running: 'The capture is still running', broker_stop_missing: 'No note of how the capture ended',
        broker_stop_unreadable: 'The note of how the capture ended is not readable', broker_not_stopped: 'The capture was cut off',
        broker_stopped_unclean: 'The capture did not end normally', broker_stop_invalid: 'The note of how the capture ended is not valid',
        receiver_stop_invalid: 'The note of how file storage ended is not valid', broker_sync_failed: 'The last write to disk was not confirmed',
        broker_drain_incomplete: 'The capture ended before the browser was done', browser_running_at_stop: 'The browser kept running after the capture',
        streams_open_at_stop: 'Processes still running at the end', broker_records_unaccounted: 'Records arrived and were not stored',
        broker_counters_exceed_records: 'The capture\'s own counts disagree', stop_record_other_session: 'A note from another session',
        stop_records_disagree_on_session: 'Notes from different sessions', broker_partial_record: 'The last record arrived in part',
        connection_delivered_nothing: 'The browser connected and sent nothing', end_records_lost: 'Final counts of a process are gone',
        end_records_unexplained: 'More final counts than processes sent', index_short_of_stop_record: 'Not every stored record was read',
        store_write_failed: 'Writing to disk failed', store_truncated: 'The session file is shorter than it was',
        store_missing: 'The session file is gone', store_extended: 'The session file grew after the capture',
        torn_last_record: 'The last stored record is cut off', store_unreadable: 'The session file could not be read',
        index_behind: 'The session is still being read', duplicate_event_identity: 'Records stored twice',
        broker_line_counts_disagree: 'The capture\'s own counts disagree', malformed_records: 'Unreadable stored lines',
        evidence_cleared: 'Evidence was cleared', records_expired: 'Records past the time limit',
        refusals_unrecorded: 'Records refused without a marker', broker_refusals: 'Records refused',
        queue_drops: 'Records dropped', broker_queue_drops: 'Records dropped', named_gap: 'Records not kept',
        sample_policy_excluded: 'Steps filtered out', network_headers_unattributed: 'Headers that belong to no request',
        worker_answers_not_recorded: 'Answers of service workers not recorded',
        worker_race_undecided: 'Not known whether a service worker or the server answered',
        counters_saturated: 'A counter reached its maximum', browser_end_missing: 'A process sent no final counts',
        no_streams: 'No records to judge', stream_records_missing: 'Records missing',
        stream_starts_late: 'A process starts late', stream_ledger_overclaims: 'A process counted more than it sent',
        burned_numbers_unverified: 'Skipped record numbers', events_unpublished: 'Records lost when a process died',
        events_excluded: 'Records a session setting left out', events_excluded_unbacked: 'Left-out records with no note',
        span_overlap: 'A process\'s own counts overlap', span_counters_regress: 'A process\'s own counts went down',
        stream_not_closed: 'A process did not close its records', end_record_number_off: 'A process\'s final count has the wrong number',
        span_gap: 'Records missing between two counts', records_outside_spans: 'Records no count covers',
        events_refused_at_admission: 'Records the browser turned away', stream_stalled: 'A process stopped answering',
        receiver_stop_missing: 'No note of how file storage ended', receiver_stop_unreadable: 'The note of how file storage ended is not readable',
        receiver_running: 'File storage is still running', receiver_not_stopped: 'File storage was cut off',
        receiver_stopped_unclean: 'File storage did not end normally', receiver_sync_failed: 'The last file write was not confirmed',
        earlier_receiver_killed: 'File storage was cut off before', artifact_streams_lost: 'Files that did not arrive whole',
        earlier_receiver_streams_lost: 'Files that did not arrive whole', artifact_streams_aborted: 'Files that did not arrive whole',
        artifacts_refused: 'Files refused', artifact_manifest_short: 'The list of stored files is too short',
        artifact_blobs_missing: 'Stored files are gone', artifact_blobs_changed: 'Stored files changed size',
        artifact_blobs_corrupt: 'Stored files are damaged', artifact_ids_unaccounted: 'Files that are nowhere to be found',
        artifact_blobs_unreadable: 'Stored files could not be read', artifact_manifest_grown: 'The list of stored files grew after the capture',
        artifact_manifest_damaged: 'The list of stored files is damaged', artifact_manifest_unreadable: 'The list of stored files could not be read',
        artifact_store_unchecked: 'Stored files not checked in time', artifact_capture_failed: 'Scripts, modules or buffers not stored',
        connections_not_recorded: 'Connections that were not recorded', websocket_messages_lost: 'WebSocket messages not stored',
        artifact_answers_missing: 'Files whose arrival is not confirmed',
        script_text_missing: 'Script texts not stored', script_text_unchecked: 'Script texts not looked up',
        request_content_not_retained: 'Request content not kept', configuration_missing: 'The session\'s settings are gone',
        configuration_unreadable: 'The session\'s settings are not readable', configuration_contradicts_store: 'The session\'s settings and files disagree',
        recording_incomplete: 'The recording is not whole', recording_not_judged_yet: 'The recording is not checked yet',
        recording_report_missing: 'The recording was never checked', recording_report_unreadable: 'The recording\'s check is not readable',
        recording_of_another_session: 'The recording is of another session', recording_report_stale: 'The recording\'s check is out of date',
        recording_steps_not_recorded: 'Steps of a light recording', recording_renderers_excluded: 'The browser\'s own pages, in the recording',
        rest_of_crashed_or_closed_page: 'What a page did after it crashed or was closed',
        no_event_store: 'No session file', captures_disabled: 'Captures that were switched off',
        captures_unsupported: 'Captures this browser does not have', capture_support_unconfirmed: 'Captures that may not have run',
        capture_limits: 'Limits set for this session', capture_exclusion: 'The browser\'s own activity',
        requests_without_end: 'Requests still open when the capture ended',
        long_data_urls: 'Long data: URLs, kept by their first 116 bytes',
        script_data_urls: 'Long data: URLs a script asked for, not kept whole',
        buffers_left_out: 'Buffers with no sign of a VM', category_mask: 'Kinds of record that were switched off',
        sensitive_artifacts_withheld: 'Files that hold credentials', artifact_streams_not_needed: 'Empty or repeated files'
      };
      // Where the backend's message names parts of this program, in plain words.
      const COMPLETENESS_DETAILS = {
        artifact_capture_failed: 'Not in this session. Each has a record that says why.',
        artifact_streams_aborted: 'The browser gave up sending these before their end, so they are not stored.',
        network_headers_unattributed: 'They arrived for requests the capture no longer followed, so they are on no row and not stored.',
        request_content_not_retained: 'These requests are listed without it.',
        script_text_missing: 'The record of each is here, its text is not. A page that ends right after it ran new code can take the text along.',
        script_text_unchecked: 'Whether they are stored is not known.'
      };
      const COMPLETENESS_CONTENT = {request_body: 'Request bodies', response_body: 'Response bodies', request_headers: 'Request headers',
        response_headers: 'Response headers', cookie_list: 'Cookie lists', request_target: 'Request URLs'};
      // The session settings a cause names, as the start panel calls them.
      const COMPLETENESS_SETTINGS = {request_content: 'request content', canvas_images: 'canvas images', wasm_dispatch: 'Wasm dispatch sampling',
        wasm_call_indirect: 'Wasm call_indirect sampling', wasm_every_record: 'Every Wasm record', request_stacks: 'request stacks',
        promise_stacks: 'Promise stacks', js_invocation_sites: 'tracked calls', browser_internal: 'browser-internal traffic',
        extension_traffic: 'extension traffic', category_mask: 'kinds of record', duration_seconds: 'time limit',
        wasm_samples_per_function: 'Wasm samples per function', wasm_samples_per_indirect_site: 'Wasm samples per call site',
        wasm_function_allow: 'Wasm functions to record', wasm_function_deny: 'Wasm functions to leave out',
        wasm_module_allowlist_sha256: 'Wasm modules to record', js_invocation_sites_sha256: 'chosen call sites'};

      // The answer when it is one this chip can word: a known verdict and a
      // list of causes that each name a certainty, a code and a message.
      function isCompletenessAnswer(value) {
        return isPlainObject(value) && Object.hasOwn(COMPLETENESS_VERDICTS, value.verdict) && Array.isArray(value.causes) &&
          value.causes.every(cause => isPlainObject(cause) && Object.hasOwn(COMPLETENESS_CERTAINTY, cause.certainty) &&
            typeof cause.code === 'string' && /^[a-z0-9_]{1,80}$/.test(cause.code) && typeof cause.message === 'string');
      }

      // What a cause means for the reader. What was left out on purpose needs
      // only its label and, where the answer names them, which settings did it.
      // The backend's message is written for a caller of the API, so the row
      // leaves out the reason names in it.
      function completenessDetail(cause) {
        if (cause.certainty === 'exclusion') {
          const names = [cause.captures, cause.limits].find(Array.isArray) ?? [];
          return capitalized(names.filter(name => typeof name === 'string').map(name => COMPLETENESS_SETTINGS[name] ?? name.replaceAll('_', ' ')).join(', '));
        }
        return COMPLETENESS_DETAILS[cause.code] ?? cause.message.replace(/ \([a-z0-9]+(?:_[a-z0-9]+)+\)/g, '')
          // A record or field name in the middle of the sentence reads as words.
          .replace(/(^|[ (])([a-z]+(?:_[a-z]+)+)(?=[ ,.;:)]|$)/g, (_, before, name) => `${before}${name.replaceAll('_', ' ')}`);
      }
      // One cause as a panel row: what happened, the count and what it means,
      // with the raw code and the backend's whole message on the label.
      function completenessRow(cause, kind) {
        const content = cause.code === 'request_content_not_retained' ? COMPLETENESS_CONTENT[cause.category] : null;
        const kinds = ['capture_exclusion', 'connections_not_recorded'].includes(cause.code) && typeof cause.kind === 'string' && cause.kind ? cause.kind : null;
        const row = {group: kind.group, label: content ? `${content} not kept` : kinds ? capitalized(kinds) : COMPLETENESS_CAUSES[cause.code] ?? capitalized(cause.code.replaceAll('_', ' ')),
          detail: completenessDetail(cause),
          raw: {text: `${cause.code}: ${cause.message}`, copy: typeof cause.reason === 'string' ? cause.reason : cause.code}};
        if (kind.tone) row.tone = kind.tone;
        if (completenessCount(cause.count)) row.count = BigInt(cause.count);
        return row;
      }
      const completenessCount = value => typeof value === 'string' && /^(?:0|[1-9][0-9]{0,19})$/.test(value);

      // The rows, worst first. The backend has one cause per named gap reason;
      // here they are the gap classes of the chip beside this one, a row each.
      function completenessRows(causes) {
        const named = cause => ['named_gap', 'sample_policy_excluded'].includes(cause.code) && namedGapCategoryPattern.test(cause.category) &&
          namedGapReasonPattern.test(cause.reason) && completenessCount(cause.count);
        const rows = [], classes = new Set();
        for (const [certainty, kind] of Object.entries(COMPLETENESS_CERTAINTY)) {
          const own = causes.filter(cause => cause.certainty === certainty);
          const gapClasses = captureGapClasses({namedGaps: own.filter(named).map(({category, reason, count}) => ({category, reason, count: BigInt(count)}))});
          for (const cause of own) {
            const gapClass = named(cause) ? gapClasses.find(entry => entry.reasons.some(reason => reason.token === cause.reason) && entry.key.endsWith(`:${cause.category}`)) : null;
            if (!gapClass) { rows.push(completenessRow(cause, kind)); continue; }
            if (classes.has(gapClass)) continue;
            classes.add(gapClass);
            rows.push({group: kind.group, label: gapClass.label, count: gapClass.count, times: gapClass.times, detail: gapClass.detail, ...(kind.tone ? {tone: kind.tone} : {}),
              raw: {text: gapClass.reasons.map(reason => `${reason.token} ×${RebEvidenceChips.formatCount(reason.count)}`).join(', '),
                copy: gapClass.reasons.map(reason => reason.token).join('\n')}});
          }
        }
        return rows;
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
        const qualifier = typeof answer.qualifier === 'string' && answer.qualifier ? `${capitalized(answer.qualifier)}.` : '';
        return {key: 'completeness', tone: verdict.tone, text: verdict.text, prefer: 'above',
          name: `Capture completeness: ${verdict.text.toLowerCase()}${verdict.name ? `, ${verdict.name}` : ''}${answer.qualifier ? `, ${answer.qualifier}` : ''}`,
          breakdown: {title: 'Capture completeness', scope: 'this session', detail: verdict.detail, rows: completenessRows(answer.causes), note: qualifier}};
      }
