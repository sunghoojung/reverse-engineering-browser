// The opcode workspace's building blocks: effects, byte coverage,
// instruction traversal, handlers, snapshots, dispatch samples, evidence
// classes, machine state and handler tables, with the per-workspace lookups
// validation shares. A part of the evidence models; loads after
// evidence_models.js.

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
