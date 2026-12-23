// Origin trace and the app side of the Flow workspace: the recorded trace of
// the selected request with its steps and link classes, the request and
// renderer lookups Flow asks for, and the backtrace list. Declarations only:
// loading it uses nothing that app.js or a later script defines.

      function originTraceSelection() {
        const candidates = state.requests.filter(candidate => candidate.id === state.selectedRequestId);
        const request = candidates.length === 1 ? candidates[0] : null;
        const root = requestTraceRoot(request);
        if (!request || !root) return null;
        const requestID = investigationId(root.request_id), sessionID = investigationId(root.session_id);
        const rootSequenceNumber = investigationId(root.sequence_number), rootProcessID = root.process_id;
        if (!requestID || !sessionID || sessionID === '0' || !rootSequenceNumber || rootSequenceNumber === '0' ||
            !Number.isSafeInteger(rootProcessID) || rootProcessID < 0 || rootProcessID > 4294967295) return null;
        return {
          request, root, requestID, sessionID, rootProcessID, rootSequenceNumber,
          key: `${request.id}:${sessionID}:${rootProcessID}:${rootSequenceNumber}`
        };
      }

      // Recorded links, shared identifiers and timestamp adjacency are three
      // different classes of evidence. Every row label comes from here so no
      // call site can present the weaker ones as a recorded relationship.
      const traceLinkClasses = {
        observed: {label: 'Recorded link', style: 'exact', detail: 'Recorded event link',
          relation: 'recorded link'},
        correlated: {label: 'Shared identifiers', style: 'correlation', detail: 'Matched by shared identifiers',
          relation: 'shared identifiers only'},
        time_adjacent: {label: 'Time-adjacent only', style: 'adjacency',
          detail: 'Same request identity in another process within a bounded timestamp window. Not a predecessor and not value flow.',
          relation: 'timestamp proximity only'}
      };
      function traceLinkClass(step) {
        return traceLinkClasses[step.confidence] ?? traceLinkClasses.correlated;
      }

      async function refreshOriginTrace() {
        state.originTraceController?.abort();
        const generation = ++state.originTraceGeneration;
        const selection = originTraceSelection();
        if (!selection || location.protocol === 'file:') {
          state.originTraceStatus = 'empty';
          state.originTraceError = 'An unambiguous retained request with exact session and event identifiers is required for origin tracing.';
          renderBacktrace();
          return;
        }
        const controller = new AbortController();
        state.originTraceController = controller;
        const timer = setTimeout(() => controller.abort(), 10000);
        const ownsSelection = () => {
          if (generation !== state.originTraceGeneration) return false;
          if (originTraceSelection()?.key === selection.key) return true;
          state.originTraceGeneration += 1;
          state.originTrace = null; state.originTraceKey = null; state.originTraceEtag = null;
          state.selectedTraceRow = null; state.originTraceStatus = 'error';
          state.originTraceError = 'The selected request event changed while reading its trace. Load the current trace explicitly.';
          renderBacktrace(); return false;
        };
        state.originTraceStatus = 'loading';
        state.originTraceError = null;
        renderBacktrace();
        try {
          const headers = state.originTraceKey === selection.key && state.originTraceEtag
            ? { 'If-None-Match': state.originTraceEtag }
            : {};
          const parameters = new URLSearchParams({
            request_id: selection.requestID,
            session_id: selection.sessionID,
            root_process_id: String(selection.rootProcessID),
            root_sequence_number: selection.rootSequenceNumber
          });
          const response = await fetch(`/api/origin-trace?${parameters}`, { cache: 'no-store', headers, signal: controller.signal });
          if (!ownsSelection()) return;
          if (response.status === 304 && state.originTrace && state.originTraceKey === selection.key) {
            state.originTraceStatus = 'ready';
            renderBacktrace();
            return;
          }
          if (!response.ok) throw new Error(`Origin trace store returned ${response.status}`);
          const bytes = await sourceFactsReadBytes(response, 1024 * 1024, controller.signal);
          const body = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes));
          if (!ownsSelection()) return;
          if (!isOriginTraceResponse(body)) throw new TypeError('Malformed origin trace response');
          if (body.request_id !== selection.requestID || body.steps.length && !investigationSame(investigationEventIdentity(body.steps[0].event), investigationEventIdentity(selection.root))) {
            throw new TypeError('Trace root belongs to a different captured session or event. Exact linkage is unavailable.');
          }
          state.originTrace = body;
          state.originTraceStatus = 'ready';
          state.originTraceKey = selection.key;
          state.originTraceEtag = response.headers.get('ETag');
        } catch (error) {
          if (!ownsSelection()) return;
          state.originTraceStatus = 'error';
          state.originTraceError = controller.signal.aborted ? 'The trace read timed out or was cancelled. Load the current trace explicitly.' : error.message.replace(/source-facts/gi, 'trace');
        } finally {
          clearTimeout(timer);
          controller.abort();
          if (state.originTraceController === controller) state.originTraceController = null;
        }
        renderBacktrace();
        renderEvidence();
      }

      function traceStepDetails(model) {
        const panel = elements.traceStepDetails;
        panel.replaceChildren(textElement('h3', '', model.title), textElement('p', 'trace-detail-relation', model.kind));
        if (!model.step) {
          panel.append(textElement('p', 'trace-detail-message', model.meta));
          return;
        }
        const step = model.step;
        const facts = document.createElement('dl'); facts.className = 'trace-facts';
        const identifierLabels = new Set(['Session', 'Process', 'Event', 'Frame', 'Request', 'Artifact', 'Monotonic (ns)']);
        const identifiers = document.createElement('dl'); identifiers.className = 'trace-facts';
        const traceFactValue = (label, value) => {
          if (value instanceof Node) { const dd = document.createElement('dd'); dd.append(value); return dd; }
          if (!identifierLabels.has(label)) return textElement('dd', '', String(value));
          const dd = document.createElement('dd'); dd.className = 'trace-fact-id';
          const raw = String(value);
          const valueElement = textElement('span', 'trace-fact-id-value', raw); valueElement.title = raw;
          const copy = document.createElement('button'); copy.type = 'button'; copy.className = 'trace-copy-id';
          copy.textContent = 'Copy'; copy.title = `Copy ${label} ID`;
          copy.setAttribute('aria-label', `Copy ${label} identifier`);
          copy.addEventListener('click', async () => {
            try {
              await navigator.clipboard.writeText(raw);
              copy.textContent = 'Copied'; copy.dataset.kind = 'success';
            } catch {
              copy.textContent = 'Copy failed'; copy.dataset.kind = 'error';
            }
          });
          dd.append(valueElement, copy);
          return dd;
        };
        [
          ['Relationship', step.relation.replaceAll('_', ' ')],
          ['Link type', traceLinkClass(step).detail],
          ['Time', RebEvidenceChips.timeButton(step.monotonic_time_ns)],
          ['Monotonic (ns)', step.monotonic_time_ns],
          ['Session', step.event.session_id], ['Process', step.event.process_id],
          ['Event', step.event.sequence_number], ['Frame', step.frame_id],
          ['Request', step.request_id], ['Artifact', step.artifact_id]
        ].forEach(([label, value]) => {
          const target = identifierLabels.has(label) ? identifiers : facts;
          target.append(textElement('dt', '', label), traceFactValue(label, value));
        });
        const metadata = document.createElement('details'); metadata.className = 'workspace-disclosure';
        metadata.append(textElement('summary', '', 'Evidence identifiers'), identifiers);
        panel.append(facts, metadata);
        if (step.value) panel.append(textElement('h4', '', 'Captured value'), textElement('pre', 'trace-value', step.value));
        const sourceLink = investigationTraceArtifact(step);
        const open = textElement('button', 'secondary-button', 'Open retained source'); open.type = 'button';
        open.dataset.investigationSource = 'true'; open.disabled = sourceLink.status !== 'ready';
        open.addEventListener('click', () => openInvestigation({kind: 'artifact', identity: sourceLink.identity,
          relation: `Trace step S${step.event.session_id}:P${step.event.process_id}:E${step.event.sequence_number} records this artifact. Trace relationship: ${traceLinkClass(step).relation}. No value flow is implied.`}));
        panel.append(open);
        if (sourceLink.status !== 'ready') panel.append(textElement('p', 'trace-detail-message', sourceLink.message));
      }

      /** Selects a Lineage row and shows its details. A click on it is also
       * the researcher's pick, which the click handler reports to Flow. */
      function selectTraceRow(model) {
        const rows = [...elements.backtraceSteps.querySelectorAll('.trace-row')];
        if (!rows.some(row => row.dataset.traceKey === model.key)) return false;
        state.selectedTraceRow = model.key;
        for (const row of rows) {
          const active = row.dataset.traceKey === model.key;
          row.setAttribute('aria-pressed', String(active));
          row.tabIndex = active ? 0 : -1;
        }
        traceStepDetails(model);
        return true;
      }

      function traceStepElement(model) {
        const item = document.createElement('li'); item.className = `trace-step${model.gap ? ' gap' : ''}`;
        const row = document.createElement('button'); row.type = 'button'; row.className = 'trace-row';
        row.dataset.traceKey = model.key;
        row.setAttribute('aria-pressed', String(state.selectedTraceRow === model.key));
        row.tabIndex = state.selectedTraceRow === model.key ? 0 : -1;
        const copy = document.createElement('span'); copy.className = 'trace-row-copy';
        copy.append(textElement('span', 'step-title', model.title), textElement('span', 'step-kind', model.kind));
        // Line style says how sure the link is; colour says what it is (flow_workspace.css).
        const line = document.createElement('span'); line.className = 'trace-line'; line.setAttribute('aria-hidden', 'true');
        Object.assign(line.dataset, flowLinkKind(model));
        row.append(line, textElement('span', 'step-index', model.index), copy,
          textElement('span', `trace-link-type ${model.style}`, model.confidence));
        row.addEventListener('click', () => {
          selectTraceRow(model);
          flowWorkspace.lineageSelected(model);
        });
        row.addEventListener('keydown', event => {
          if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
          event.preventDefault();
          const rows = [...elements.backtraceSteps.querySelectorAll('.trace-row')];
          const current = rows.indexOf(row);
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
            : (current + (event.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
          // Arrow keys are keyboard navigation even when the list was entered
          // by pointer, so the moved focus keeps its ring. Focus also scrolls
          // its row into view: a long trace must not move focus off screen.
          rows[next].click();
          rows[next].focus({focusVisible: true});
        });
        item.append(row); return item;
      }

      // A declaration, since the workspace asks for the request while it is built.
      function flowSelectedRequest() {
        return state.requests.find(candidate => candidate.id === state.selectedRequestId) ?? null;
      }
      /** The session Flow shows: the selected request's, else the first captured one's. */
      function flowSession() {
        let root = requestTraceRoot(flowSelectedRequest());
        for (const candidate of state.requests) {
          if (root) break;
          root = requestTraceRoot(candidate);
        }
        const session = investigationId(root?.session_id);
        return session && session !== '0' ? session : null;
      }
      /** Captured requests a script started, which carry the stacks the Flow
       * graph draws: an empty graph asks again only when this grows. */
      function flowGraphStackCount() {
        return state.requests.reduce((count, request) => count + (request.initiator === 'script' ? 1 : 0), 0);
      }
      /** Shows the Flow workspace's panes for the selected request, or hides them. */
      function renderFlowWorkspace() {
        const showing = !document.querySelector('#screen-backtrace').hidden;
        flowWorkspace.sync({visible: showing, session: flowSession(), request: showing ? flowWorkspaceRequest() : null, revision: state.requestRevision, stacks: flowGraphStackCount()});
      }
      /** Traffic's Trace origin and Evidence's Show in Flow: Flow with the
       * request selected and its Lineage showing. */
      function openRequestLineage(request, relation) {
        if (!openInvestigation({kind: 'trace', identity: investigationRequestIdentity(request), relation})) return false;
        flowWorkspace.reveal('lineage', {record: false});
        return true;
      }
      /** How Flow names a captured request: its method and target without the
       * scheme, cut to 48 characters. */
      function flowRequestLabel(request) {
        const target = String(request.path ?? '').replace(/^[a-z][a-z0-9+.-]*:\/\//i, '');
        return `${request.method ?? ''} ${target.length > 48 ? `${target.slice(0, 47)}…` : target}`.trim();
      }
      /** The selected request as the workspace names it: its trail crumb and request card. */
      function flowWorkspaceRequest() {
        const request = flowSelectedRequest();
        if (!request) return null;
        const renderer = rendererRequestOf(request);
        return {id: request.id, status: request.status ?? null, renderer, process: rendererProcessOf(request), browserRequest: renderer ? null : requestTraceRoot(request)?.request_id ?? null, label: `${flowRequestLabel(request)}${renderer ? ` #${renderer.request}` : ''}`};
      }
      function flowWorkspaceSelectRequest(id) {
        if (state.selectedRequestId === id || !state.requests.some(candidate => candidate.id === id)) return;
        selectRequest(id);
        refreshOriginTrace();
      }
      // The captured row each renderer request names, built once per request list.
      const flowRendererIndexes = new WeakMap();
      function flowWorkspaceRendererRequest(process, request) {
        let index = flowRendererIndexes.get(state.requests);
        if (!index) {
          index = new Map();
          for (const candidate of state.requests) {
            const renderer = rendererRequestOf(candidate);
            if (renderer) index.set(`${renderer.process}:${renderer.request}`, {id: candidate.id, label: flowRequestLabel(candidate)});
          }
          flowRendererIndexes.set(state.requests, index);
        }
        return index.get(`${process}:${request}`) ?? null;
      }
      /** Opens a Wasm module in Sources from the CFG pane, at the function's first byte. */
      function flowWorkspaceOpenSource({artifact_id: artifactId, offset = null}) {
        const matches = state.artifacts.filter(candidate => String(candidate.artifact_id) === String(artifactId));
        if (matches.length !== 1) { investigationNotice('This module is not retained once in the artifact catalog, so Sources cannot open it.', 'unavailable'); return false; }
        if (!openInvestigation({kind: 'artifact', identity: investigationArtifactIdentity(matches[0]), relation: 'Opened from the Flow CFG. The block graph is declared static flow, not observed execution.'})) return false;
        // The byte is revealed once Sources holds the module, now or when its read lands.
        if (Number.isSafeInteger(offset) && offset >= 0) { state.sourceReveal = {identity: sourceIdentity(matches[0]), byte: offset}; renderSources(); }
        return true;
      }

      function renderBacktrace() {
        // Checks run this function alone, without the Flow workspace helpers.
        if (typeof renderFlowWorkspace === 'function') renderFlowWorkspace();
        const selection = originTraceSelection();
        const request = state.requests.find(candidate => candidate.id === state.selectedRequestId);
        const captured = state.requests.filter(candidate => requestTraceRoot(candidate));
        const choices = request && !requestTraceRoot(request) ? [request, ...captured] : captured;
        const choiceKey = JSON.stringify([Boolean(state.selectedRequestId), choices.map(candidate => [candidate.id, candidate.method, candidate.path])]);
        if (elements.traceRequest.dataset.choices !== choiceKey) {
          const labelOf = candidate => `${candidate.method} ${candidate.path}${requestTraceRoot(candidate) ? '' : candidate.origin === 'sample' ? ' (sample, no predecessor evidence)' : candidate.origin === 'demo' ? ' (demo, no predecessor evidence)' : ' (no request identifier)'}`;
          // Requests to one target read alike. Their renderer request ID tells
          // them apart, or their browser request ID when no renderer made
          // them; two that still read alike add the record they start at.
          const tellers = [candidate => {
            const renderer = rendererRequestOf(candidate)?.request, root = requestTraceRoot(candidate);
            return renderer ? `#${renderer}` : root ? `browser request ${root.request_id}` : null;
          }, candidate => {
            const root = requestTraceRoot(candidate);
            return root ? `record ${root.process_id}:${root.sequence_number}` : candidate.id;
          }];
          let texts = choices.map(labelOf);
          for (const tell of tellers) {
            const repeats = new Map();
            for (const text of texts) repeats.set(text, (repeats.get(text) ?? 0) + 1);
            texts = texts.map((text, index) => {
              const told = repeats.get(text) > 1 ? tell(choices[index]) : null;
              return told ? `${text} · ${told}` : text;
            });
          }
          const options = choices.map((candidate, index) => {
            const option = document.createElement('option'); option.value = candidate.id;
            option.textContent = texts[index];
            option.selected = candidate.id === state.selectedRequestId;
            return option;
          });
          if (!state.selectedRequestId) {
            const placeholder = document.createElement('option'); placeholder.value = ''; placeholder.textContent = choices.length ? 'Choose a request to trace' : 'No captured request'; placeholder.selected = true;
            options.unshift(placeholder);
          }
          elements.traceRequest.replaceChildren(...options);
          elements.traceRequest.dataset.choices = choiceKey;
        }
        elements.traceRequest.value = state.selectedRequestId || '';
        elements.traceRequest.disabled = !choices.length;
        elements.traceLoad.disabled = !selection || state.originTraceStatus === 'loading';
        elements.traceLoad.textContent = state.originTrace ? 'Refresh trace' : 'Load trace';
        elements.backtraceSubtitle.textContent = request ? `${request.method} ${request.path}` : 'No request selected';
        elements.backtraceSubtitle.title = request ? elements.backtraceSubtitle.textContent : '';
        const trace = selection && state.originTraceKey === selection.key ? state.originTrace : null;
        const hasSteps = Boolean(trace?.steps.length);
        elements.traceContent.hidden = !hasSteps;
        elements.traceEmpty.hidden = hasSteps;
        elements.traceEvidence.hidden = !hasSteps;
        elements.traceFirstRequest.hidden = Boolean(selection) || !captured.length;
        const loading = state.originTraceStatus === 'loading';
        const failed = state.originTraceStatus === 'error';
        elements.traceNotice.hidden = !hasSteps || !(loading || failed);
        elements.traceNotice.textContent = loading ? 'Refreshing trace…' : `Refresh failed. Showing the previous trace. ${state.originTraceError || ''}`;
        elements.traceEmptyTitle.textContent = loading ? 'Loading trace…' : failed ? 'Could not load this trace'
          : !selection ? (request?.origin === 'sample' ? 'This sample request has no trace' : request?.origin === 'demo' ? 'This demo event has no trace' : request ? 'This event has no request identifier' : captured.length ? 'Choose a captured request' : 'No captured requests yet')
          : trace?.status === 'ambiguous' ? 'Choose a concrete request event' : trace ? 'No predecessor evidence was retained' : 'Ready to load';
        elements.traceEmptyMessage.textContent = loading ? 'Reading the recorded events for this request.'
          : failed ? (state.originTraceError || 'Try loading the trace again.')
          : !selection ? (captured.length ? 'Choose a captured request above, or open the first one below.' : 'Capture a request in a live session, then return here to inspect its events.')
          : trace?.status === 'ambiguous' ? (trace.gaps[0]?.detail || 'Select the request row with the matching process and event identifiers.')
          : trace ? (trace.gaps[0]?.detail || 'The request was captured, but no earlier predecessor event was retained.') : 'Choose Load trace to inspect this request.';
        const models = [];
        const labels = {trace_target: 'Selected request', parent_event: 'Previous event', request_initiator: 'Request initiator', request_lifecycle: 'Request lifecycle', artifact_request: 'Related artifact', temporal_adjacency: 'Time-adjacent record · no recorded link',
          issued_during_invocation: 'Started inside JS invocation · identity, not value flow', invocation_settlement: 'Invocation start',
          invocation_value_flow: 'Returned value found in request body · exact bytes'};
        const gapLabels = {
          ambiguous_request: 'Ambiguous request identifier',
          missing_event: 'Missing event · predecessor not retained',
          no_predecessor: 'Missing predecessor · no recorded link',
          cycle: 'Trace stopped · correlation cycle',
          step_limit: 'Trace stopped · step limit reached',
          capture_gap: 'Records were lost · not known to belong to this trace',
          value_flow_ambiguous: 'Value flow not chosen · several returned values match',
          value_flow_unsearched: 'Value flow not searched · bounded search exceeded'
        };
        (trace?.steps ?? []).forEach((step, index) => {
          models.push({key: `${step.event.process_id}:${step.event.sequence_number}`, index: String(index + 1),
            title: `${step.category} · ${step.operation}`, kind: labels[step.relation] || step.relation,
            confidence: traceLinkClass(step).label, style: traceLinkClass(step).style, step});
          trace.gaps.filter(gap => gap.after_step === index).forEach((gap, gapIndex) => models.push({
            key: `gap:${index}:${gapIndex}`, index: '!', title: gapLabels[gap.reason] || gap.reason.replaceAll('_', ' '),
            kind: gap.reason === 'missing_event' ? 'Missing event · retained evidence gap' : 'Trace gap',
            confidence: 'Gap', style: 'unknown', meta: gap.detail, gap: true
          }));
        });
        if (!models.some(model => model.key === state.selectedTraceRow)) state.selectedTraceRow = models[0]?.key ?? null;
        const focusedKey = document.activeElement?.dataset?.traceKey;
        elements.backtraceSteps.replaceChildren(...models.map(traceStepElement));
        if (focusedKey) {
          [...elements.backtraceSteps.querySelectorAll('.trace-row')]
            .find(row => row.dataset.traceKey === focusedKey)?.focus({preventScroll: true});
        }
        const active = models.find(model => model.key === state.selectedTraceRow);
        if (active) traceStepDetails(active); else elements.traceStepDetails.replaceChildren();
        // Checks run this function without the workspace too.
        if (typeof flowWorkspace !== 'undefined') flowWorkspace.setLineage(models);
        if (hasSteps) {
          const {linked_steps: linked, gap_count: gaps} = trace.coverage;
          const links = `${linked} recorded predecessor link${linked === 1 ? '' : 's'}`;
          const gapsText = `${gaps} reported gap${gaps === 1 ? '' : 's'}`;
          // Adjacency is reported beside coverage, never inside it.
          const adjacent = trace.coverage.time_adjacent_links
            ? ` · ${trace.coverage.time_adjacent_links} time-adjacent record, excluded from coverage` : '';
          elements.coverageValue.textContent = `${trace.coverage.percent}% trace coverage · ${links} · ${gapsText}${adjacent}`;
          elements.coverageValue.title = 'Coverage counts recorded predecessor links against named gaps. Time-adjacent records share a request identity in another process within a bounded timestamp window; they are a weaker correlation class and are excluded from coverage. Queue-drop markers describe retained streams and do not identify missing links or prove value flow.';
        } else {
          elements.coverageValue.textContent = '';
          elements.coverageValue.removeAttribute?.('title');
        }
      }
