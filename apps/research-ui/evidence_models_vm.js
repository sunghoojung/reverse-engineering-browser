// VM findings and analysis: vm_finding records, the request a VM view
// follows, the VM analysis document and its failure notice, owned opcode
// experiment records, host links and the session source join. A part of the
// evidence models; loads after evidence_models.js.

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
          'dispatch-samples-unavailable': 'No runtime samples were retained for this artifact, so guest_position stays null. Static handlers can still be listed.',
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
          headline = 'Static only. Reason dispatch-samples-unavailable. guest_position is null on every listed row and unknown for every counted host event. Same session, navigation, and frame is correlation, not a proven Wasm loader and not request-value provenance. Static handlers stay listed, so this is not an empty workspace. Session sources lists stored artifacts only.';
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

      // The runtime samples a workspace retained, by the stream that took them.
      // Producers before 2.7.0 also add the native counts to sample_count;
      // caller-supplied rows are reports, not samples.
      function vmRuntimeSamples(workspace) {
        const streams = [['native_guest_sample_count', 'guest sample'], ['native_wasm_observation_count', 'br_table sample'],
          ['native_wasm_indirect_observation_count', 'call_indirect sample'], ['native_js_observation_count', 'JavaScript dispatch sample']];
        const counts = streams.map(([key, name]) => [workspace?.[key] ?? 0, name]);
        const native = counts.reduce((sum, [count]) => sum + count, 0);
        const reported = workspace?.coverage?.omissions?.some(row => row?.reason === 'caller-samples-unverified');
        if (native === 0 && !reported) counts.push([workspace?.sample_count ?? 0, 'dispatch sample']);
        const taken = counts.filter(([count]) => count > 0);
        return {guest: counts[0][0] > 0, total: taken.reduce((sum, [count]) => sum + count, 0),
          text: taken.map(([count, name]) => `${count.toLocaleString('en-US')} ${name}${count === 1 ? '' : 's'}`).join(', ')};
      }

      // Other instances of the same bytes that did retain samples, best first.
      function vmSampledSiblings(document, workspace) {
        return (document?.workspaces ?? []).filter(other => other.source_artifact_sha256 === workspace?.source_artifact_sha256 &&
          other.interpreter_artifact_id !== workspace.interpreter_artifact_id)
          .map(other => ({artifactId: other.interpreter_artifact_id, samples: vmRuntimeSamples(other)}))
          .filter(other => other.samples.total > 0)
          .sort((left, right) => Number(right.samples.guest) - Number(left.samples.guest) || right.samples.total - left.samples.total);
      }

      // The artifacts a runtime probe watched dispatch.
      function vmSampledArtifacts(document) {
        return new Set((document?.workspaces ?? []).filter(workspace => vmRuntimeSamples(workspace).total > 0)
          .map(workspace => workspace.interpreter_artifact_id));
      }

      // Findings with guest samples first, then those with any runtime sample,
      // then the rest; each group keeps its score order. The first is the
      // default selection, so an instance that never ran is not shown first
      // while the same bytes have samples under another artifact.
      function vmFindingsBySamples(findings, document) {
        const sampled = vmSampledArtifacts(document);
        if (sampled.size === 0) return findings;
        const rank = finding => {
          if (!sampled.has(finding.sourceArtifactId)) return 2;
          const samples = vmRuntimeSamples(vmOpcodeWorkspaceForFinding(document, finding));
          return samples.guest ? 0 : samples.total > 0 ? 1 : 2;
        };
        return findings.map(finding => [rank(finding), finding]).sort((left, right) => left[0] - right[0]).map(([, finding]) => finding);
      }

      // Findings in the same bytes: a script loaded a hundred times is one
      // finding with a hundred copies. A finding without a digest stands alone.
      function vmFindingCopies(findings, finding) {
        const sha256 = finding?.analysis?.artifact_sha256;
        return sha256 ? findings.filter(other => other.analysis?.artifact_sha256 === sha256) : finding ? [finding] : [];
      }

      // One group per distinct file, best copy first, in the order given. A
      // strong one the analyzer calls a likely VM, a probe watched dispatch, or
      // the browser reported itself. The others only share some features with a
      // VM, which most larger scripts do.
      function vmFindingGroups(findings, document) {
        const sampled = vmSampledArtifacts(document), groups = new Map();
        for (const finding of findings) {
          const key = finding.analysis?.artifact_sha256 ?? finding.findingId;
          if (!groups.has(key)) groups.set(key, {strong: false, findings: []});
          const group = groups.get(key);
          group.findings.push(finding);
          group.strong ||= !finding.analysis || finding.confidence === 'likely-vm' || sampled.has(finding.sourceArtifactId);
        }
        const all = [...groups.values()];
        return {strong: all.filter(group => group.strong), weak: all.filter(group => !group.strong)};
      }

      // What keeps an analyzed finding under "likely VM", by the analyzer's own bar.
      function vmWeakReason(result) {
        const score = result.vm_score ?? 0, needed = result.vm_threshold ?? 60;
        const families = result.evidence_families?.length ?? 0, required = result.required_family_count ?? 3;
        if (score < needed) return `score ${score}, and a likely VM needs ${needed}`;
        if (families < required) return `it shows ${countText(families, 'kind')} of evidence, and a likely VM needs ${required}`;
        return result.evidence_families?.includes('dispatch') ? 'no opcode handlers were found' : 'no dispatch loop was found';
      }

      function vmStaticSampleNoticeText(workspace) {
        if (!workspace || !Array.isArray(workspace.coverage?.omissions)) return null;
        if (workspace.coverage.omissions.some(row => row?.reason === 'caller-samples-unverified')) {
          return 'Caller-supplied dispatch reports are unverified, not native runtime observations. They do not confirm handlers, guest PC units or host-call causality. Native sampler omissions remain where no native samples were retained.';
        }
        if ((workspace.native_guest_sample_count ?? 0) > 0) return 'Native guest state observed. Actual local values and bytecode snapshots are interpreted by the retained adapter. Only verified guest semantics and exact synchronous host parents resolve guest positions; asynchronous causality and request-value provenance remain unproven.';
        if ((workspace.native_wasm_observation_count ?? 0) > 0) return 'Native Wasm dispatch observed. Exact physical br_table site and selector are retained; guest PC, guest opcode ISA and host-call causality remain unknown.';
        if (workspace.sample_count !== 0) return null;
        const omission = workspace.coverage.omissions.find(row => row?.reason === 'sampler-unavailable');
        if (!omission) return null;
        // The backend says why, and what records samples with the browser at hand.
        return `Static only. ${omission.detail || 'No dispatch samples were kept, so the handlers come from the code alone.'} No host call has a guest position.`;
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
