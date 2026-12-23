// The opcode workspace document: nested guests, the workspace and document
// checks, the workspace a finding opens, and the handler rows VM Lab shows
// with their native sample positions. A part of the evidence models; loads
// after evidence_models.js.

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
        // The context keeps apart two workers that had one thread ID in turn.
        const scope = row => `${row.event.session_id}:${row.event.process_id}:${row.thread_id}:${row.context_id ?? ''}`;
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
            value.column === site.location.column && value.anchor_offset === row.anchor_offset;
        };
        // A read picks a handler before its call, so a parent with one before
        // the child began cannot name the handler that drove it.
        const firstReads = new Map();
        for (const row of rows) {
          if (row.shape !== 'indexed-read') continue;
          const key = `${scope(row)}:${row.activation_id}`, sequence = BigInt(row.event.sequence_number);
          if (!firstReads.has(key) || sequence < firstReads.get(key)) firstReads.set(key, sequence);
        }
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
            firstReads.get(`${scope(first)}:${outer.activation_id}`) < firstSequence ||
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
          'observed_claims', 'nested_guests', 'native_js_observations', 'native_js_observation_count', 'native_js_contexts', 'js_dispatch_arming'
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
          (workspace.native_js_contexts !== undefined && (workspace.native_js_observations === undefined ||
            !vmNativeJsContextsValid(workspace.native_js_contexts, jsRows, jsCount))) ||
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
          // Producer 2.25.0 says why a document has no workspace.
          !vmWorkspaceExact(document.summary, ['workspace_count', 'handler_count', 'snapshot_count', 'sample_count', 'unknown_count',
            ...(document.summary?.empty_reason === undefined ? [] : ['empty_reason'])]) ||
          ![undefined, null, 'nothing-recorded', 'not-analyzed', 'no-interpreter-found'].includes(document.summary.empty_reason) ||
          (document.workspaces.length > 0 && document.summary.empty_reason != null)) return false;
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
        return `PC ${countText(row.instruction_pointer, 'byte')} · opcode ${row.opcode} · instance ${row.instance_id} · ${row.interpretation}`;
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
        return samples.slice(0, 4).map(sample => sample.instruction_pointer_units === 'byte-offset' && sample.instance_id !== undefined ? `PC ${countText(sample.instruction_pointer, 'byte')} · instance ${sample.instance_id}` : sample.module_byte_offset !== undefined ? vmNativeWasmPositionText(sample) :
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
          source: `${handler.source.byte_offset} + ${countText(handler.source.byte_size, 'byte')}`,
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
        const countLabel = brTable && defaultCount ? `${countText(selectorCount, 'selector')} + default` : countText(handlers.length, 'selector');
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
          source: `${offset} + ${countText(size, 'byte')}`,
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
