// The VM screen's top level: the Wasm sampling strip and its reset, finding row
// provenance and renderVmLab. Declarations only: loading it uses nothing that
// app.js or a later script defines.

      // capture_options.wasm_sampling from the versioned session context
      // (protocol/http-api.md): the window and allowances this session's
      // renderers sample Wasm br_table and call_indirect with. Read after each
      // valid poll until it answers. Null, for a session that records no Wasm
      // stream or a backend from before the addition, hides the strip. A
      // backend from before every_record omits it, which means false; with it,
      // there is no window budget and no allowance.
      function vmWasmSamplingFromContext(sampling) {
        if (sampling === null || sampling === undefined) return null;
        const count = (value, min, max) => Number.isSafeInteger(value) && value >= min && value <= max;
        const streams = Array.isArray(sampling?.streams) ? sampling.streams : [];
        const everyRecord = sampling?.every_record ?? false;
        const allowance = value => value === null || (!everyRecord && count(value, 1, sampling.records_per_window));
        const valid = sampling?.version === 1 && streams.length >= 1 && streams.length <= 2 &&
          new Set(streams).size === streams.length && streams.every(stream => stream === 'br_table' || stream === 'call_indirect') &&
          count(sampling.window_ms, 1, 3600000) && typeof everyRecord === 'boolean' &&
          (everyRecord ? sampling.records_per_window === null : count(sampling.records_per_window, 1, 0xffffffff)) &&
          allowance(sampling.samples_per_function) && allowance(sampling.samples_per_indirect_site) &&
          count(sampling.function_allow_count, 0, 32) && count(sampling.function_deny_count, 0, 32) &&
          typeof sampling.module_allowlist === 'boolean' && (sampling.reset === 'available' || sampling.reset === 'unavailable');
        if (!valid) return Object.freeze({malformed: true});
        return Object.freeze({streams: Object.freeze([...streams]), window_ms: sampling.window_ms, every_record: everyRecord,
          records_per_window: sampling.records_per_window, samples_per_function: sampling.samples_per_function,
          samples_per_indirect_site: sampling.samples_per_indirect_site, function_allow_count: sampling.function_allow_count,
          function_deny_count: sampling.function_deny_count, module_allowlist: sampling.module_allowlist, reset: sampling.reset});
      }

      function refreshSessionWasmSampling() {
        if (typeof fetch !== 'function' || state.vmWasmSamplingRead) return;
        state.vmWasmSamplingRead = 'pending';
        fetch('/api/session/context', {cache: 'no-store'})
          .then(response => response.ok ? response.json() : Promise.reject(new Error(`Session context returned ${response.status}`)))
          .then(context => {
            state.vmWasmSampling = vmWasmSamplingFromContext(context?.capture_options?.wasm_sampling);
            state.vmWasmSamplingRead = 'answered';
            renderVmWasmSampling();
          })
          .catch(() => { state.vmWasmSamplingRead = null; });
      }

      // The browser applies 64 per function when the launcher names no
      // allowance (protocol/native-wasm-dispatch-v1.md), and no per-site limit.
      function vmWasmSamplingPolicyParts(sampling) {
        const count = value => value.toLocaleString('en-US');
        const plural = (value, noun) => `${count(value)} ${noun}${value === 1 ? '' : 's'}`;
        // An allowance of a whole window removes that limit.
        const allowance = (value, unit, unlimited, unnamed) => value === null ? unnamed
          : value >= sampling.records_per_window ? unlimited : `${count(value)} per ${unit}`;
        const period = sampling.window_ms === 1000 ? 'each second' : `each ${count(sampling.window_ms)} ms`;
        const parts = [`Wasm sampling: ${sampling.streams.join(' and ')}`];
        if (sampling.every_record) {
          parts.push('every record, with no per-second or per-function limit');
        } else {
          parts.push(`up to ${countText(sampling.records_per_window, 'full record')} per stream ${period}`,
            allowance(sampling.samples_per_function, 'function', 'no per-function limit', '64 per function (browser default)'));
        }
        if (sampling.streams.includes('call_indirect') && !sampling.every_record) {
          parts.push(allowance(sampling.samples_per_indirect_site, 'call site', 'no per-call-site limit', 'no per-call-site limit'));
        }
        if (sampling.function_allow_count) parts.push(plural(sampling.function_allow_count, 'allowed function'));
        if (sampling.function_deny_count) parts.push(plural(sampling.function_deny_count, 'denied function'));
        if (sampling.module_allowlist) parts.push('module allowlist');
        return parts;
      }

      function renderVmWasmSampling() {
        const strip = elements.vmWasmSampling;
        if (!strip) return;
        const sampling = state.vmWasmSampling;
        strip.hidden = !sampling;
        if (!sampling) return;
        const reset = state.vmWasmSamplingReset;
        // Every record has no window, so a reset would change nothing.
        const available = !sampling.malformed && sampling.reset === 'available' && !sampling.every_record;
        if (sampling.malformed) {
          elements.vmWasmSamplingPolicy.textContent = 'Wasm sampling labels from this backend were malformed and are not shown. Retained samples remain visible.';
        } else {
          // Each part wraps as a unit, so a narrow strip breaks between parts.
          elements.vmWasmSamplingPolicy.replaceChildren(...vmWasmSamplingPolicyParts(sampling).flatMap((text, index) => {
            const part = document.createElement('span');
            part.className = 'vm-wasm-sampling-part';
            part.textContent = text;
            if (index === 0) return [part];
            const separator = document.createElement('span');
            separator.textContent = ' · ';
            return [separator, part];
          }));
        }
        let kind = reset?.status ?? 'idle', message = '';
        if (sampling.malformed) kind = 'idle';
        else if (sampling.every_record) { kind = 'unavailable'; message = 'This session keeps every record, so there is no sample window to reset.'; }
        else if (!available) { kind = 'unavailable'; message = 'This session has no sample-budget reset file.'; }
        else if (kind === 'pending') message = 'Requesting a new sample window…';
        else if (kind === 'done') message = `New sample window requested (reset ${reset.generation.toLocaleString('en-US')}). Renderers open it within about 250 ms; sample indexes keep counting.`;
        else if (kind === 'failed') message = reset.message;
        elements.vmWasmSamplingStatus.dataset.kind = kind;
        elements.vmWasmSamplingStatus.textContent = message;
        elements.vmWasmSamplingReset.disabled = !available;
        // Pending keeps the button focusable; a disabled button would drop
        // keyboard focus mid-request.
        if (kind === 'pending') elements.vmWasmSamplingReset.setAttribute('aria-disabled', 'true');
        else elements.vmWasmSamplingReset.removeAttribute('aria-disabled');
      }

      // reset_wasm_sample_budgets closes the current one-second window of both
      // streams in every renderer of the capture browser (protocol/http-api.md).
      async function resetVmWasmSampleBudgets() {
        if (state.vmWasmSamplingReset?.status === 'pending' || state.vmWasmSampling?.reset !== 'available' ||
            state.vmWasmSampling?.every_record) return;
        state.vmWasmSamplingReset = {status: 'pending'};
        renderVmWasmSampling();
        const controller = new AbortController();
        const deadline = setTimeout(() => controller.abort(), 15000);
        try {
          const response = await fetch('/api/session/actions', {method: 'POST', cache: 'no-store',
            headers: {'Content-Type': 'application/json'}, body: JSON.stringify({action: 'reset_wasm_sample_budgets'}),
            signal: controller.signal});
          const body = await response.json().catch(() => null);
          const generation = body?.generation;
          state.vmWasmSamplingReset = response.ok && body?.ok === true && body.action === 'reset_wasm_sample_budgets' &&
            Number.isSafeInteger(generation) && generation >= 1
            ? {status: 'done', generation}
            : {status: 'failed', message: typeof body?.error === 'string' && body.error
              ? body.error : `The reset returned ${response.status} without a valid answer.`};
        } catch {
          state.vmWasmSamplingReset = {status: 'failed', message: 'The backend did not answer in time. The reset may not have been applied.'};
        } finally {
          clearTimeout(deadline);
        }
        renderVmWasmSampling();
      }

      // The first read of the session's analysis is still running, so an empty
      // list says nothing about the session yet.
      function vmAnalysisPending() {
        return state.vmAnalysisStatus === 'loading' && !state.vmAnalysisDocument && state.connection !== 'preview' &&
          (state.vmAnalysisGeneration > 0 || !state.eventFailureKind);
      }

      // The detail pane without a finding. Only a finished analysis says none exist.
      function vmNoFindingText() {
        if (vmAnalysisPending()) return 'Looking for VM findings in the stored session.';
        if (state.vmAnalysisStatus === 'unavailable' || state.vmAnalysisStatus === 'malformed') {
          return 'The analysis could not be read, so this session may hold VM findings that are not listed.';
        }
        return 'No valid VM findings have been captured. One appears when a captured script or module looks like a virtual machine.';
      }

      // An analyzed finding is named by its file. An artifact ID the catalog holds
      // twice names no source.
      function vmFindingNames(findings) {
        const analyzed = findings.filter(finding => finding.analysis);
        const artifacts = new Map(analyzed.map(finding => [finding.sourceArtifactId, undefined]));
        for (const artifact of analyzed.length ? state.artifacts ?? [] : []) {
          if (artifacts.has(artifact.artifact_id)) artifacts.set(artifact.artifact_id, artifacts.get(artifact.artifact_id) === undefined ? artifact : null);
        }
        return finding => {
          const artifact = finding.analysis ? artifacts.get(finding.sourceArtifactId) : null;
          return {url: artifact?.url, name: artifact ? sourceDisplayName(artifact)
            : finding.analysis ? `artifact ${finding.sourceArtifactId}` : finding.label};
        };
      }

      // How sure an analyzed finding is, in the words every VM view uses.
      function vmStrengthText(finding, samples) {
        return finding.confidence === 'likely-vm' ? 'Likely VM' : samples ? 'Seen running' : 'Weak';
      }

      // What a row says about its file: how sure the finding is, which copy it
      // opens, how many there are and the runtime samples that copy retained.
      function vmFindingRowText(finding, copies, {name, url}) {
        const samples = vmRuntimeSamples(vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, finding)).text;
        const id = `artifact ${finding.sourceArtifactId}`;
        const parts = [id, copies > 1 ? countText(copies, 'copy', 'copies') : ''];
        return {name, kind: `${vmStrengthText(finding, samples)} · score ${finding.analysis.vm_score ?? 'unknown'}${finding.hostRuntime === 'mixed' ? ' · script and module' : ''}`,
          meta: [...parts, samples].filter(Boolean).join(' · '),
          title: [name, ...parts, samples || 'no runtime samples', url].filter(Boolean).join(' · ')};
      }

      // Selects one finding, wherever the list keeps it, and moves focus to its row.
      function selectVmFinding(findingId) {
        state.selectedVmFindingId = findingId;
        state.vmDefaultFindingId = null;
        renderVmLab();
        const row = vmFindingRow(findingId);
        row?.focus();
        revealVmFindingRow(row);
      }

      function vmFindingRow(findingId) {
        return [...elements.vmList.querySelectorAll('.vm-row')].find(row => row.dataset.findingId === findingId);
      }

      // The score every weak finding stays under, or null when one reaches it and
      // lacks the kinds of evidence instead.
      function vmWeakScoreLimit(weak) {
        const needed = weak[0].findings[0].analysis.vm_threshold ?? 60;
        return weak.every(group => (group.findings[0].analysis.vm_score ?? 0) < needed) ? needed : null;
      }

      function setVmWeakShown(shown) {
        state.vmWeakShown = shown;
        // Folding also lets go of a weak finding, or it would keep the fold open.
        if (!shown && vmFindingGroups(state.vmFindings, state.vmOpcodeWorkspace).weak
          .some(group => group.findings.some(finding => finding.findingId === state.selectedVmFindingId))) state.selectedVmFindingId = null;
        renderVmLab();
      }

      function vmWeakToggle(weak, shown) {
        const limit = vmWeakScoreLimit(weak);
        const toggle = document.createElement('button'); toggle.className = 'vm-weak-toggle'; toggle.type = 'button';
        toggle.setAttribute('aria-expanded', String(shown));
        const copies = weak.reduce((sum, group) => sum + group.findings.length, 0);
        toggle.title = `${countText(weak.length, 'file')} with weak signs of a VM${copies > weak.length ? `, loaded ${countText(copies, 'time')}` : ''}`;
        toggle.append(textElement('span', 'vm-row-title', countText(weak.length, 'weak finding')),
          textElement('span', 'vm-row-meta', `${limit ? `Score under ${limit}` : 'Too little evidence for a likely VM'}, no runtime samples`));
        // The new list focuses its toggle again (renderVmLab). WebKit does not
        // focus a clicked button, so the click says where the keyboard goes on.
        toggle.addEventListener('click', () => { toggle.focus(); setVmWeakShown(!shown); });
        return toggle;
      }

      // The strong rows scroll above the weak findings' line and end on a whole
      // row. With a row cut anywhere, a strip of it a pixel or two high can stay
      // over the line, where WebKit gives its click to the line. In a pane too low
      // for one row and the line, both scroll in the pane, as in compact windows.
      let vmFindingsFit = null;
      function fitVmFindings() {
        const list = elements.vmList, rows = list.querySelectorAll('.vm-list-rows')[0], line = list.querySelectorAll('.vm-weak-toggle')[0];
        if (!vmFindingsFit && typeof ResizeObserver === 'function') {
          vmFindingsFit = new ResizeObserver(fitVmFindings);
          vmFindingsFit.observe(list);
        }
        if (!rows || list.dataset.weak !== 'folded') return;
        const scrolled = rows.scrollTop;
        rows.style.maxHeight = '';
        if (getComputedStyle(rows).overflowY !== 'auto') return;
        const top = rows.getBoundingClientRect().top, room = list.clientHeight - line.offsetHeight;
        const ends = [...rows.children].map(row => row.getBoundingClientRect().bottom - top);
        if (ends.at(-1) > room) rows.style.maxHeight = `${ends.findLast(end => end <= room) ?? ends[0]}px`;
        rows.scrollTop = scrolled;
      }

      // Scrolls the finding lists, and nothing around them, until a row is whole.
      function revealVmFindingRow(row) {
        for (const list of row ? [row.parentElement, elements.vmList] : []) {
          const edge = list.getBoundingClientRect(), box = row.getBoundingClientRect();
          if (box.top < edge.top) list.scrollTop += box.top - edge.top;
          else if (box.bottom > edge.bottom) list.scrollTop += box.bottom - edge.bottom;
        }
      }

      // After the weak findings were opened or folded. Open, their line heads
      // them, or the selected row above it does where a weak row still fits below.
      // Folded, the selected row is back in view. The line keeps the keyboard,
      // except in a compact pane that has scrolled past it: the row takes it there.
      function showVmFold(opened, line) {
        const list = elements.vmList, row = vmFindingRow(state.selectedVmFindingId);
        const top = node => node.getBoundingClientRect().top - list.getBoundingClientRect().top;
        if (!opened) revealVmFindingRow(row);
        else {
          const weak = line.nextElementSibling?.children[0], above = row && top(row) < top(line);
          list.scrollTop += top(above && weak && top(weak) + weak.offsetHeight - top(row) <= list.clientHeight ? row : line);
        }
        const hidden = top(line) + line.offsetHeight > list.clientHeight + 1 || top(line) < -1;
        (hidden && row ? row : line).focus({ preventScroll: true });
      }

      // The detail pane when only weak findings exist and none is chosen.
      function vmOnlyWeakNotice(weak) {
        const notice = document.createElement('div'); notice.className = 'vm-empty vm-only-weak';
        const copies = weak.reduce((sum, group) => sum + group.findings.length, 0);
        const loaded = copies > weak.length ? ` (loaded ${countText(copies, 'time')})` : '';
        const limit = vmWeakScoreLimit(weak);
        const show = textElement('button', 'secondary-button', `Show ${countText(weak.length, 'weak finding')}`); show.type = 'button';
        show.addEventListener('click', () => {
          setVmWeakShown(true);
          elements.vmList.querySelectorAll('.vm-row')[0]?.focus();
        });
        notice.append(textElement('h2', '', 'No likely VM in this session'),
          textElement('p', '', `${countText(weak.length, 'file')}${loaded} ${weak.length === 1 ? 'shares' : 'share'} some features with a VM, as ordinary code can. ${
            limit ? `A likely VM scores ${limit} or more; ${weak.length === 1 ? 'this one does' : 'these do'} not` : 'The evidence is too little for a likely VM'}, and no runtime samples show one running.`), show);
        return notice;
      }

      // A finding row's provenance line: the analyzed artifact, or its evidence
      // time, source process and thread.
      function vmRowMeta(finding, text) {
        if (text) return textElement('span', 'vm-row-meta', text.meta);
        const time = RebEvidenceChips.formatEvidenceTime(finding.monotonicTimeNs);
        const meta = textElement('span', 'vm-row-meta', `${time.text} · source p${finding.processId}:t${finding.threadId} · category vm`);
        meta.title = time.title;
        return meta;
      }

      let renderedVmFindings = null;
      let renderedVmWorkspace = null;
      function vmSessionSourceRefreshKey() { const finding=(state.vmFindings??[]).find(item=>item.findingId===state.selectedVmFindingId); const artifact=vmSourceArtifactForFinding(state.artifacts??[],finding,state.vmAnalysisSelection); const sessionId=artifact?.session_id??''; return [sessionId,(state.artifacts??[]).filter(item=>String(item.session_id)===String(sessionId)).map(item=>item.artifact_id).join(',')]; }
      function renderVmLab() {
        const focusedFindingId = document.activeElement?.classList.contains('vm-row')
          ? document.activeElement.dataset.findingId
          : null;
        const focusedToggle = document.activeElement?.classList.contains('vm-weak-toggle') === true;
        const focusedHandlerKey = document.activeElement?.classList.contains('vm-handler-row')
          ? document.activeElement.dataset.handlerKey
          : null;
        const pending = vmAnalysisPending();
        state.vmFindings = vmFindingsBySamples(state.vmFindings, state.vmOpcodeWorkspace);
        const {strong, weak} = vmFindingGroups(state.vmFindings, state.vmOpcodeWorkspace);
        const holdsSelected = group => group.findings.some(finding => finding.findingId === state.selectedVmFindingId);
        // Weak findings are folded, never dropped. A link to one, or findings
        // asked for by one exact response body, open them.
        const weakShown = weak.some(holdsSelected) || (state.vmWeakShown ?? Boolean(state.vmAnalysisSelection));
        const listed = weakShown ? [...strong, ...weak] : strong;
        elements.vmCount.textContent = pending && state.vmFindings.length === 0 ? '…'
          : weak.length ? `${strong.length} strong · ${weak.length} weak` : String(strong.length);
        const firstFindingId = listed[0]?.findings[0].findingId ?? null;
        // Findings list before the workspace that holds their samples. A default
        // picked in between moves to the first entry once, when it arrives.
        const samplesKnown = state.vmOpcodeWorkspaceStatus !== 'loading' || Boolean(state.vmOpcodeWorkspace);
        if (!state.vmFindings.some(finding => finding.findingId === state.selectedVmFindingId)) {
          state.selectedVmFindingId = firstFindingId;
          state.vmDefaultFindingId = samplesKnown ? null : firstFindingId;
        } else if (samplesKnown && state.vmDefaultFindingId) {
          if (state.selectedVmFindingId === state.vmDefaultFindingId) state.selectedVmFindingId = firstFindingId;
          state.vmDefaultFindingId = null;
        }
        renderVmSessionStatus();
        renderVmAnalysisScope();
        renderVmWasmSampling();
        const gapCount = shownSequenceGaps();
        const vmRefusals = namedGapsIn(shownBrokerRefusals(), vmGapCategories);
        const vmNamed = captureGapClasses({namedGaps: namedGapsIn(shownNamedGaps(), vmGapCategories), brokerRefusals: vmRefusals});
        const vmClasses = captureGapClasses({sequenceGaps: gapCount, namedGaps: namedGapsIn(shownNamedGaps(), vmGapCategories),
          brokerRefusals: vmRefusals});
        const failures = state.vmAnalysisStatus === 'ready' ? vmAnalysisFailureNotice(state.vmAnalysisDocument) : '';
        const progress = vmAnalysisProgressText(state.vmAnalysisProgress);
        const withFailures = message => failures ? `${message} ${failures}` : message;
        if (state.broker === 'connecting') {
          setVmNotice('loading', 'Waiting for VM findings from the local evidence broker.');
        } else if (state.vmAnalysisStatus === 'loading' && state.vmAnalysisSelection) {
          setVmNotice('loading', `Loading candidates for this exact captured response body. Session-wide findings are excluded.${progress && ` The session is still being analyzed: ${progress}.`}`);
        } else if (state.vmAnalysisStatus === 'malformed') {
          setVmNotice('malformed', `Malformed or mismatched VM analysis was rejected. ${state.vmAnalysisSelection ? 'Only the last valid evidence for this exact request may remain visible.' : 'Valid timeline summaries remain visible.'}`);
        } else if (state.vmAnalysisStatus === 'unavailable') {
          setVmNotice('disconnected', `The cold analyzer is unavailable. ${state.vmAnalysisError ? `${state.vmAnalysisError} ` : ''}${state.vmFindings.length ? 'Last valid VM evidence remains visible.' : 'No VM evidence is available.'}`);
        } else if (pending) {
          setVmNotice('loading', `Analyzing the stored session${progress && `: ${progress}`}. ${state.vmFindings.length ? 'More findings may appear.' : 'A long session can take a minute.'}`);
        } else if (state.broker === 'unavailable') {
          setVmNotice('disconnected', withFailures(state.vmFindings.length ? 'Broker disconnected. Last valid VM findings remain visible.' : 'Broker disconnected. No VM findings are available.'));
        } else if (state.malformedVmFindings > 0) {
          setVmNotice('malformed', withFailures(`${state.malformedVmFindings} malformed VM ${state.malformedVmFindings === 1 ? 'finding was' : 'findings were'} rejected.`));
        } else if (state.vmFindings.length === 0) {
          const omitted = state.vmAnalysisDocument?.results_view?.omitted_results ?? 0;
          const plain = omitted > 0 ? ` ${omitted.toLocaleString('en-US')} analyzed ${omitted === 1 ? 'artifact shows' : 'artifacts show'} no VM structure.` : '';
          const failed = failures ? ` ${failures}` : '';
          const later = state.vmAnalysisDocument?.store_changed ? ' The newest records are still being analyzed.' : '';
          const empty = state.vmAnalysisSelection ? `No VM candidates are linked to this exact captured response body.${later}${plain}${failed} Unlinked, legacy and session-wide findings are not shown.` : `No VM findings yet.${later}${plain}${failed} The lab waits for observed or explicitly inferred evidence.`;
          if (vmNamed.length) setVmChipNotice('gap', empty, vmNamed);
          else setVmNotice(failures ? 'gap' : 'empty', empty);
        } else if (vmClasses.length && !captureNoticeDismissed('vm', vmClasses.map(gapClass => gapClass.key))) {
          setVmChipNotice('gap', failures, vmClasses, true);
        } else if (failures) {
          setVmNotice('gap', failures);
        } else if (state.vmAnalysisSelection) {
          const selection = state.vmAnalysisSelection;
          setVmNotice('ready', `Exact captured response body · request ${selection.request_id} · session ${selection.root_event.session_id} · process ${selection.root_event.process_id} · root ${selection.root_event.sequence_number}. This link does not establish execution or guest semantics.`);
        } else {
          elements.vmNotice.hidden = true;
        }
        // Poll errors and identical snapshots change the notice, not the owned
        // finding DOM. Keep focus and scroll even when a poll settles in another
        // VM mode. Source availability is part of the selected detail's input.
        const selectedFinding = state.vmFindings.find(finding => finding.findingId === state.selectedVmFindingId);
        const nameOf = vmFindingNames(state.vmFindings);
        // A row opens the copy already chosen, else the best one.
        const rowOf = group => {
          const finding = holdsSelected(group) ? selectedFinding : group.findings[0];
          return {finding, text: finding.analysis ? vmFindingRowText(finding, group.findings.length, nameOf(finding)) : null};
        };
        const strongRows = strong.map(rowOf), weakRows = weakShown ? weak.map(rowOf) : [];
        const renderKey = JSON.stringify([state.vmFindings, state.selectedVmFindingId, [...strongRows, ...weakRows].map(row => row.text), strong.length, weak.length, weakShown,
          state.vmFindings.length ? null : vmNoFindingText(), Boolean(vmSourceArtifactForFinding(state.artifacts, selectedFinding, state.vmAnalysisSelection))]);
        const workspaceKey = JSON.stringify([
          state.vmOpcodeWorkspaceStatus, state.vmOpcodeWorkspace?.document_digest ?? null,
          state.vmHostLinksStatus, state.vmHostLinks?.document_digest ?? null,
          vmSessionSourceRefreshKey()
        ]);
        // Findings list before the workspace and its host links arrive; until
        // both settle the detail is busy, and arriving rebuilds it.
        elements.vmList.setAttribute('aria-busy', String(pending));
        elements.vmDetail.setAttribute('aria-busy', String(pending || state.vmOpcodeWorkspaceStatus === 'loading' && !state.vmOpcodeWorkspace ||
          vmHostLinksPending()));
        if (renderKey === renderedVmFindings && workspaceKey === renderedVmWorkspace) return;
        if (renderKey !== renderedVmFindings) {
        const makeRow = ({finding, text}, tabStop) => {
          const row = document.createElement('button'); row.className = 'vm-row'; row.type = 'button';
          row.dataset.findingId = finding.findingId;
          row.setAttribute('role', 'option');
          row.setAttribute('aria-selected', String(finding === selectedFinding));
          row.tabIndex = tabStop ? 0 : -1;
          if (text) row.title = text.title;
          row.append(
            textElement('span', 'vm-row-title', text ? text.name : finding.label),
            textElement('span', 'vm-kind', text ? text.kind : finding.kind),
            vmRowMeta(finding, text),
            textElement('span', 'vm-row-correlation', `operation ${finding.kind} · finding ${finding.findingId} · investigation ${finding.investigationId} · ${finding.hostRuntime} · ${finding.confidence}`)
          );
          row.addEventListener('click', () => selectVmFinding(finding.findingId));
          row.addEventListener('keydown', event => {
            if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            const rows = [...elements.vmList.querySelectorAll('.vm-row')];
            const current = rows.indexOf(row);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
              : (current + (event.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
            rows[next].click();
          });
          return row;
        };
        // Each list is one Tab stop: its selected row, else its first.
        const listbox = (label, rows) => {
          const stop = Math.max(0, rows.findIndex(row => row.finding === selectedFinding));
          const list = document.createElement('div'); list.className = 'vm-list-rows';
          list.setAttribute('role', 'listbox'); list.setAttribute('aria-label', label);
          list.append(...rows.map((row, index) => makeRow(row, index === stop)));
          return list;
        };
        const scrolled = elements.vmList.querySelectorAll('.vm-list-rows')[0]?.scrollTop ?? 0, folded = elements.vmList.dataset.weak !== 'shown';
        elements.vmList.dataset.weak = !weak.length ? 'none' : weakShown ? 'shown' : 'folded';
        elements.vmList.replaceChildren(
          ...(strongRows.length ? [listbox('VM findings', strongRows)] : []),
          ...(weak.length ? [vmWeakToggle(weak, weakShown)] : []),
          ...(weakRows.length ? [listbox('Weak VM findings', weakRows)] : [])
        );
        fitVmFindings();
        const strongList = elements.vmList.querySelectorAll('.vm-list-rows')[0], toggle = elements.vmList.querySelectorAll('.vm-weak-toggle')[0];
        if (strongList) strongList.scrollTop = scrolled;
        if (focusedToggle && toggle && folded === weakShown) showVmFold(weakShown, toggle);
        else if (focusedToggle) toggle?.focus({ preventScroll: true });
        if (focusedFindingId) vmFindingRow(focusedFindingId)?.focus({ preventScroll: true });
        renderVmDetail();
        } else {
          renderVmOpcodeWorkspaceInPlace(state.vmFindings.find(finding => finding.findingId === state.selectedVmFindingId));
        }
        if (focusedHandlerKey) {
          [...elements.vmDetail.querySelectorAll('.vm-handler-row')]
            .find(row => row.dataset.handlerKey === focusedHandlerKey)?.focus({ preventScroll: true });
        }
        renderedVmFindings = renderKey;
        renderedVmWorkspace = workspaceKey;
      }
