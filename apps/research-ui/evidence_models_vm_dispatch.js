// Dispatch sites and what native capture observed at them: the dispatch
// inventory and classification, native Wasm, call_indirect, JavaScript and
// guest rows, JavaScript dispatch arming, and observed claims checked against
// static claims. A part of the evidence models; loads after
// evidence_models.js.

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
        // A ladder that may be ordinary code over a buffer is left out.
        if (site.selector?.ladder_left_out !== undefined) return 'other';
        if (interprets && site.repeats === 'loop' && ['cursor_index', 'cursor_pointer', 'frame_slot'].includes(site.selector_source) &&
          !text && !lookup) return 'interpreter-candidate';
        if (selects && site.repeats === 'once' && site.selector_source === 'call_argument') return 'multiplexer';
        return 'other';
      }

      // Why an if ladder over a buffer is not a candidate (detector 1.17.0).
      const vmLadderLeftOut = ['js-dispatch-ladder-walks-in-order', 'js-dispatch-ladder-scans-ahead',
        'js-dispatch-ladder-position-unknown'];
      // Why an interpreter-candidate switch is not armed by itself (detector 1.18.0).
      const vmSwitchWithheld = ['js-dispatch-switch-walks-in-order', 'js-dispatch-switch-scans-ahead',
        'js-dispatch-switch-position-unknown'];

      // Producers since detector 1.10.0 record where the native JavaScript
      // dispatch probe anchors a site: the switch keyword, or the [ of the
      // callee's computed member inside the call. Since 1.16.0 also the [ of
      // the read an aliased call's temporary holds, the variable inside an if
      // ladder's first test, and, as read_anchor_offsets, the [ of every read
      // that feeds a self call. Other sites have none.
      function vmDispatchAnchorValid(site, javascript) {
        const {anchor_offset: anchor, read_anchor_offsets: reads, byte_offset: start, byte_size: size} = site.location;
        const offset = value => isSafeIntegerInRange(value, 0, Number.MAX_SAFE_INTEGER);
        if (reads !== undefined) return javascript && site.instruction === 'self call' && anchor === null &&
          Array.isArray(reads) && reads.length > 0 &&
          reads.every((value, index) => offset(value) && (index === 0 || value > reads[index - 1]));
        if (anchor === null) return true;
        if (!javascript || !offset(anchor)) return false;
        const inside = anchor >= start && anchor < start + size;
        if (site.instruction === 'switch') return anchor === start;
        if (site.instruction === 'indexed call') return inside && anchor > start;
        return site.instruction === 'aliased call' ? !inside : site.instruction === 'if ladder' && inside;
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
        if (!vmWorkspaceExact(location, ['function_index', 'function_body_offset', 'byte_offset', 'byte_size', 'line', 'column', 'anchor_offset',
          ...(location?.read_anchor_offsets === undefined ? [] : ['read_anchor_offsets'])]) ||
          !vmDispatchAnchorValid(site, javascript) ||
          !isSafeIntegerInRange(location.byte_offset, 0, Number.MAX_SAFE_INTEGER) ||
          !isSafeIntegerInRange(location.byte_size, 1, Number.MAX_SAFE_INTEGER) ||
          !(location.function_body_offset === null || isSafeIntegerInRange(location.function_body_offset, 0, Number.MAX_SAFE_INTEGER)) ||
          (javascript ? location.function_index !== null || !isSafeIntegerInRange(location.line, 1, Number.MAX_SAFE_INTEGER) ||
            !isSafeIntegerInRange(location.column, 1, Number.MAX_SAFE_INTEGER)
            : !(location.function_index === null || isSafeIntegerInRange(location.function_index, 0, 4294967295)) ||
              location.line !== null || location.column !== null)) return false;
        if (!vmWorkspaceExact(site.selector, ['expression', 'byte_offset', 'through_lookup', 'through_helper',
          ...(site.selector?.ladder_left_out === undefined ? [] : ['ladder_left_out']),
          ...(site.selector?.arming_withheld === undefined ? [] : ['arming_withheld'])]) ||
          !(site.selector.arming_withheld === undefined ||
            (site.instruction === 'switch' && vmSwitchWithheld.includes(site.selector.arming_withheld))) ||
          !(site.selector.ladder_left_out === undefined ||
            (site.instruction === 'if ladder' && vmLadderLeftOut.includes(site.selector.ladder_left_out))) ||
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
      // The probe's shape for each static instruction it can observe.
      const vmNativeJsShapes = {switch: 'switch', 'indexed call': 'indexed-call', 'aliased call': 'indexed-read',
        'self call': 'indexed-read', 'if ladder': 'compare-chain'};
      const vmNativeJsShapeNames = [...new Set(Object.values(vmNativeJsShapes))];
      const vmNativeJsSelectorKinds = ['integer', 'number', 'string', 'symbol', 'undefined', 'null', 'boolean', 'bigint', 'object'];
      // Producer 2.17.0 and later: native JavaScript dispatch rows of this
      // artifact's script text. Offsets are artifact bytes.
      const vmNativeJsRealms = ['document', 'dedicated-worker', 'shared-worker', 'service-worker', 'worklet', 'audio-worklet'];
      // Producer 2.23.0 names where a row ran; an older row has none of the
      // three fields and was a document's.
      function vmNativeJsRealmValid(row) {
        if (['realm', 'context_id', 'owner_context_id'].every(key => row[key] === undefined)) return true;
        return vmNativeJsRealms.includes(row.realm) && isCanonicalInteger(row.context_id, 1n, uint64Max) &&
          (row.owner_context_id === null ? row.realm !== 'dedicated-worker'
            : ['dedicated-worker', 'worklet', 'audio-worklet'].includes(row.realm) && isCanonicalInteger(row.owner_context_id, 1n, uint64Max));
      }
      // Every context the accepted records ran in. The rows cannot say this
      // alone: they are at most 4096, shared evenly between the contexts.
      function vmNativeJsContextsValid(contexts, rows, count) {
        if (!Array.isArray(contexts) || !contexts.every(entry => vmWorkspaceExact(entry,
          ['realm', 'context_id', 'owner_context_id', 'accepted_count', 'retained_count']) && vmNativeJsRealmValid(entry) &&
          isSafeIntegerInRange(entry.accepted_count, 1, count) && isSafeIntegerInRange(entry.retained_count, 0, entry.accepted_count))) return false;
        const key = entry => `${entry.realm}:${entry.context_id}`;
        const retained = new Map(contexts.map(entry => [key(entry), entry.retained_count]));
        for (const row of rows) retained.set(key(row), (retained.get(key(row)) ?? 0) - 1);
        return retained.size === contexts.length && [...retained.values()].every(left => left === 0) &&
          contexts.reduce((sum, entry) => sum + entry.accepted_count, 0) === count;
      }
      function isNativeJsObservation(row) {
        if (!vmWorkspaceExact(row, ['event', 'monotonic_time_ns', 'thread_id', ...(row?.realm === undefined ? [] : ['realm', 'context_id', 'owner_context_id']),
          'shape', 'site_slot', 'script_id', 'anchor_offset',
          'selector_kind', 'selector', 'selector_bits', 'handler', 'activation_id', 'parent_activation_id', 'new_activation',
          'parent_unknown', 'parent_search_truncated', 'site_sample_index', 'sample_index']) || !vmNativeJsRealmValid(row) ||
          !vmSampleEvent(row.event) || !isCanonicalInteger(row.monotonic_time_ns, 1n, uint64Max) ||
          !isSafeIntegerInRange(row.thread_id, 1, 0xffffffff) || !vmNativeJsShapeNames.includes(row.shape) ||
          !isSafeIntegerInRange(row.site_slot, 0, 255) || !isSafeIntegerInRange(row.script_id, 1, 0xffffffff) ||
          !isSafeIntegerInRange(row.anchor_offset, 0, Number.MAX_SAFE_INTEGER) ||
          !vmNativeJsSelectorKinds.includes(row.selector_kind) || !isSafeIntegerInRange(row.selector_bits, 0, 0xffffffff) ||
          !isSafeIntegerInRange(row.activation_id, 1, 0xffffffff) ||
          !['new_activation', 'parent_unknown', 'parent_search_truncated'].every(key => typeof row[key] === 'boolean') ||
          // Since version 2 a record has a u32 site ordinal and no sample index;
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
        return ['indexed-call', 'indexed-read'].includes(row.shape) && vmWorkspaceExact(handler, ['script_id', 'start', 'end', 'byte_offset', 'byte_size']) &&
          isSafeIntegerInRange(handler.script_id, 1, 0xffffffff) && isSafeIntegerInRange(handler.start, 0, 0xffffffff) &&
          isSafeIntegerInRange(handler.end, handler.start + 1, 0xffffffff) &&
          ((handler.byte_offset === null && handler.byte_size === null && handler.script_id !== row.script_id) ||
            (handler.script_id === row.script_id && isSafeIntegerInRange(handler.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
              isSafeIntegerInRange(handler.byte_size, 1, Number.MAX_SAFE_INTEGER)));
      }
      // The listed classification site the probe anchors at this byte, or
      // undefined. An anchor names one site; a self call has several.
      function vmAnchoredSite(workspace, anchor) {
        const sites = workspace.dispatch_classification?.sites;
        return sites && vmIndexed(workspace, 'anchored-sites', () => {
          const byAnchor = new Map();
          for (const site of sites) {
            for (const at of [site.location.anchor_offset, ...(site.location.read_anchor_offsets ?? [])]) {
              if (at !== null && !byAnchor.has(at)) byAnchor.set(at, site);
            }
          }
          return byAnchor;
        }).get(anchor);
      }
      // The site a native JavaScript row names, by probe anchor and shape.
      function vmNativeJsSite(workspace, anchor, shape) {
        const site = vmAnchoredSite(workspace, anchor);
        return site && vmNativeJsShapes[site.instruction] === shape ? site : undefined;
      }
      const vmNativeJsHandlerKinds = {switch: 'switch-case', 'compare-chain': 'compare-case', 'indexed-call': 'handler-span',
        'indexed-read': 'handler-span'};
      // The site a native JavaScript claim names, when its shape gives that
      // kind of handler.
      function vmNativeJsClaimSite(workspace, claim) {
        const site = vmAnchoredSite(workspace, claim.site.anchor_offset);
        return site && vmNativeJsHandlerKinds[vmNativeJsShapes[site.instruction]] === claim.handler.kind ? site : undefined;
      }
      function vmNativeJsHandler(row) {
        const kind = vmNativeJsHandlerKinds[row.shape];
        if (kind !== 'handler-span') return {kind, case_value: row.selector};
        return {kind: 'handler-span', byte_offset: row.handler?.byte_offset ?? null, byte_size: row.handler?.byte_size ?? null};
      }
      function vmNativeJsHandlerKey(handler) {
        return handler.kind !== 'handler-span' ? `case:${handler.case_value}` : `span:${handler.byte_offset}:${handler.byte_size}`;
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
          // A site file has at most 256 entries, its record's one-byte slot. Every refused site is
          // listed since producer 2.20.0; earlier ones listed 64 and counted the rest.
          !Array.isArray(arming.sites) || arming.sites.length > 256 || !Array.isArray(arming.refused) ||
          !isSafeIntegerInRange(arming.omitted_refused_count, 0, Number.MAX_SAFE_INTEGER) ||
          (arming.omitted_refused_count > 0 && arming.refused.length !== 64)) return false;
        const seen = new Set();
        const entry = site => vmWorkspaceExact(site, ['anchor_offset', 'artifact_id', 'artifact_sha256', 'byte_offset', 'shape', 'source_length', 'source_sha256']) &&
          site.artifact_id === workspace.interpreter_artifact_id && site.artifact_sha256 === workspace.source_artifact_sha256 &&
          site.source_sha256 === arming.source_sha256 && site.source_length === arming.source_length &&
          vmNativeJsShapeNames.includes(site.shape) && isSafeIntegerInRange(site.anchor_offset, 0, site.source_length - 1) &&
          isSafeIntegerInRange(site.byte_offset, 0, Number.MAX_SAFE_INTEGER);
        for (const site of arming.sites) {
          if (!entry(site) || seen.has(site.anchor_offset)) return false;
          seen.add(site.anchor_offset);
          const listed = workspace.dispatch_classification?.sites.find(entry => entry.location.byte_offset === site.byte_offset &&
            vmNativeJsShapes[entry.instruction] === site.shape &&
            (entry.location.anchor_offset !== null || entry.location.read_anchor_offsets !== undefined));
          if (listed && listed.role !== 'interpreter-candidate') return false;
        }
        if (!arming.refused.every(row => vmWorkspaceExact(row, ['byte_offset', 'instruction', 'reason',
          ...(vmSwitchWithheld.includes(row?.reason) ? ['site'] : [])]) &&
          (!vmSwitchWithheld.includes(row.reason) || (row.instruction === 'switch' && entry(row.site) &&
            row.site.shape === 'switch' && row.site.byte_offset === row.byte_offset)) &&
          isSafeIntegerInRange(row.byte_offset, 0, Number.MAX_SAFE_INTEGER) &&
          ['switch', 'indexed call', 'aliased call', 'if ladder', 'self call'].includes(row.instruction) &&
          ['js-dispatch-shape-unobservable', 'js-dispatch-anchor-unresolved', 'js-dispatch-read-shared', 'js-dispatch-site-limit', 'js-dispatch-source-not-utf8', ...vmLadderLeftOut, ...vmSwitchWithheld].includes(row.reason) &&
          // A full list: 256 sites, or 8 from a producer before 2.18.0. A self
          // call is refused when the entries left are fewer than its reads.
          (row.reason !== 'js-dispatch-site-limit' || row.instruction === 'self call' || [8, 256].includes(arming.sites.length)))) return false;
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
      // entry for the opcode, which agrees only when it spans the invoked or read
      // function. Recovery names no handler for an if ladder.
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
        } else if (claim.handler.kind === 'handler-span') {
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
          const site = vmNativeJsClaimSite(workspace, claim);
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
            const site = isPlainObject(claim.site) && isPlainObject(claim.handler) ? vmNativeJsClaimSite(workspace, claim) : undefined;
            if (workspace.runtime !== 'javascript' || claim.site_attribution !== 'exact' || !site || site.role !== 'interpreter-candidate' ||
              !vmWorkspaceExact(claim.site, ['function_index', 'byte_offset', 'line', 'column', 'anchor_offset']) ||
              claim.site.function_index !== null || claim.site.byte_offset !== site.location.byte_offset ||
              claim.site.line !== site.location.line || claim.site.column !== site.location.column ||
              !isSafeIntegerInRange(claim.selector, 0, 0xffffffff) || claim.opcode !== claim.selector ||
              !(claim.handler.kind !== 'handler-span'
                ? vmWorkspaceExact(claim.handler, ['kind', 'case_value']) && claim.handler.case_value === claim.selector
                : vmWorkspaceExact(claim.handler, ['kind', 'byte_offset', 'byte_size']) &&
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
