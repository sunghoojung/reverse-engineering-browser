// The VM screen's reads and finding sections: the opcode workspace, host link
// and analysis refreshes, then session status, dispatch structure and
// inventory, handler tables and handlers, effects, reachability, bytecode, and
// workspace coverage and unknowns. Declarations only: loading it uses nothing
// that app.js or a later script defines.

      function acceptVmOpcodeWorkspace(document, requestId, etag = null, embedded = false) {
        if (!isVmOpcodeWorkspaceDocument(document)) {
          retainVmOpcodeWorkspaceOnFailure(state, 'malformed', 'Malformed opcode workspace response');
          return false;
        }
        state.vmOpcodeWorkspace = document;
        state.lastValidVmOpcodeWorkspace = document;
        state.vmOpcodeWorkspaceStatus = 'ready';
        state.vmOpcodeWorkspaceError = null;
        state.vmOpcodeWorkspaceRequestId = requestId;
        state.vmOpcodeWorkspaceEtag = etag;
        state.vmOpcodeWorkspaceEmbedded = embedded;
        return true;
      }

      // What shows the session's analysis: the VM screen, a script of the Analyst
      // that takes it, and a search of the palette. Nothing else asks for it.
      function vmAnalysisShown() {
        return !document.querySelector('#screen-vm').hidden ||
          !document.querySelector('#screen-analyst').hidden && analystElements.includeVm.checked ||
          document.querySelector('#command-palette')?.open === true;
      }

      // Keeps the analysis up with the session while something shows it: called
      // after each valid poll, and at once (`now`) when a view of it opens. The
      // backend goes on from where its last analysis stopped, but the documents
      // are read and drawn whole, so in a growing session the next read waits
      // ten times as long as the last one took, at most half a minute.
      function followVmAnalysis(now = false) {
        if (!vmAnalysisShown()) return null;
        const resting = !now && Date.now() < state.vmAnalysisRestUntil;
        if (now || resting || state.vmAnalysisReading) noteVmAnalysisScope();
        return state.vmAnalysisReading ?? (resting ? null : refreshVmAnalysis());
      }

      // Whether the store has records the analysis on screen does not hold.
      function noteVmAnalysisScope() {
        state.vmAnalysisBehind = state.vmAnalysisDocument?.store_changed === true || state.vmAnalysisRevision !== state.evidenceRevision;
        renderVmAnalysisScope();
      }

      // For which part of the session the findings on screen hold.
      function renderVmAnalysisScope() {
        const label = elements.vmAnalysisScope;
        if (!label) return;
        const time = state.vmAnalysisTime;
        label.hidden = !state.vmAnalysisDocument;
        label.textContent = state.vmAnalysisBehind ? `Analyzed up to ${time}` : 'Whole session analyzed';
        label.title = state.vmAnalysisBehind
          ? 'Records stored since then are not in these findings yet. The analysis follows while this screen is open.'
          : `These findings hold every record stored up to ${time}. None has been stored since.`;
      }

      // How far a running analysis is, as its last answer said.
      function vmAnalysisProgressText(progress) {
        if (!progress) return '';
        const {phase, done, total} = progress;
        if (phase === 'artifacts') return `${done.toLocaleString('en-US')} of ${countText(total, 'artifact')} analyzed`;
        if (phase === 'documents') return 'the results are being written';
        const share = phase === 'artifact_manifest' || !(total > 0) ? 0 : Math.floor(done / total * 100);
        return `${share}% of the event store read${phase === 'conflicting_events' ? ' again' : ''}`;
      }

      // One document of the analysis. While the analysis runs the answer says
      // how far it is, and the read is made again until the document is there,
      // nobody wants it any more or a newer read took over (then null).
      async function readVmDocument(path, headers, current, wanted) {
        for (;;) {
          const response = await fetch(path, {cache: 'no-store', headers});
          if (!current()) return null;
          if (response.status === 304 || !response.ok) return {response, document: null};
          const body = await response.json();
          if (!current()) return null;
          if (response.status !== 202) {
            state.vmAnalysisProgress = null;
            return {response, document: body};
          }
          state.vmAnalysisProgress = body.progress ?? null;
          renderVmLab();
          if (!wanted()) return null;
        }
      }

      async function refreshVmOpcodeWorkspace(analysisDocument, requestId, current = () => true, wanted = () => true) {
        const embedded = analysisDocument?.opcode_workspace;
        if (embedded !== undefined) {
          state.vmOpcodeWorkspaceRequestId = requestId;
          state.vmOpcodeWorkspaceEmbedded = true;
          acceptVmOpcodeWorkspace(embedded, requestId, null, true);
          return;
        }
        if (analysisDocument === null && requestId === state.vmOpcodeWorkspaceRequestId &&
            state.vmOpcodeWorkspaceEmbedded) return;
        const sameSelection = requestId === state.vmOpcodeWorkspaceRequestId;
        const headers = sameSelection && state.vmOpcodeWorkspaceEtag
          ? { 'If-None-Match': state.vmOpcodeWorkspaceEtag }
          : {};
        // A poll of the same selection revalidates in the background: what is
        // shown stays as it is until the answer changes it, so a render during
        // the request neither flashes a notice nor rebuilds the workspace.
        if (!sameSelection) {
          state.vmOpcodeWorkspaceEtag = null;
          state.vmOpcodeWorkspaceStatus = 'loading';
        }
        state.vmOpcodeWorkspaceEmbedded = false;
        try {
          const answer = await readVmDocument(`/api/analysis/vm/opcodes?${vmDocumentQuery()}`, headers, current, wanted);
          if (!answer) return;
          const {response, document} = answer;
          if (response.status === 304) {
            state.vmOpcodeWorkspaceStatus = 'ready';
            state.vmOpcodeWorkspaceError = null;
            return;
          }
          if (!response.ok) throw await responseError(response, `Opcode workspace returned ${response.status}`);
          acceptVmOpcodeWorkspace(document, requestId, response.headers.get('ETag'));
        } catch (error) {
          if (!current()) return;
          retainVmOpcodeWorkspaceOnFailure(
            state,
            error instanceof SyntaxError ? 'malformed' : 'unavailable',
            error.message
          );
          state.vmOpcodeWorkspaceRequestId = requestId;
          if (state.vmOpcodeWorkspaceStatus === 'unavailable') state.vmOpcodeWorkspaceEtag = null;
        }
      }

      // How long one read waits for a running analysis before it says how far
      // it is, and the analysis on screen, which the workspace and host links are
      // to be of: a record stored in between must not start another.
      const VM_ANALYSIS_WAIT_MS = 2000;
      function vmDocumentQuery() {
        const query = new URLSearchParams({wait_ms: String(VM_ANALYSIS_WAIT_MS)});
        const digest = state.vmAnalysisDocument?.document_digest;
        if (typeof digest === 'string') query.set('analysis_digest', digest);
        return query;
      }

      async function refreshVmHostLinks(wanted = () => true) {
        const workspace = state.vmOpcodeWorkspace;
        if (!workspace || state.vmOpcodeWorkspaceEmbedded) return;
        // The links on screen are of this workspace already.
        if (state.vmHostLinksStatus === 'ready' && state.vmHostLinks?.workspace_document_digest === workspace.document_digest) return;
        const generation = ++state.vmHostLinksGeneration;
        const current = () => generation === state.vmHostLinksGeneration && state.vmOpcodeWorkspace?.document_digest === workspace.document_digest;
        try {
          const answer = await readVmDocument(`/api/analysis/vm/host-links?${vmDocumentQuery()}`, {}, current, wanted);
          if (!answer) return;
          const {response, document} = answer;
          if (!response.ok) throw await responseError(response, `Host links returned ${response.status}`);
          if (!isVmHostLinksDocument(document, workspace)) throw new TypeError('Malformed or stale host links');
          state.vmHostLinks = document;
          state.vmHostLinksStatus = 'ready';
        } catch {
          if (current()) state.vmHostLinksStatus = 'unavailable';
        }
      }

      // Reads the analysis, the opcode workspace and the host links of the
      // session or of one exact request. A newer read takes over from this one.
      async function refreshVmAnalysis(selection = state.vmAnalysisSelection ?? null, wanted = vmAnalysisShown) {
        if (location.protocol === 'file:') return;
        if (selection !== null && !isVmRequestSelection(selection)) return;
        const reading = state.vmAnalysisReading = readVmAnalysis(selection, wanted);
        try { await reading; }
        finally { if (state.vmAnalysisReading === reading) state.vmAnalysisReading = null; }
      }

      async function readVmAnalysis(selection, wanted) {
        const key = vmRequestSelectionKey(selection);
        const sameSelection = key === vmRequestSelectionKey(state.vmAnalysisSelection);
        const generation = state.vmAnalysisGeneration = (state.vmAnalysisGeneration ?? 0) + 1;
        const current = () => generation === state.vmAnalysisGeneration &&
          key === vmRequestSelectionKey(state.vmAnalysisSelection);
        state.vmAnalysisSelection = selection;
        state.vmAnalysisRequestId = selection?.request_id ?? null;
        if (!sameSelection) {
          state.vmAnalysisEtag = null;
          state.vmAnalysisDocument = null;
          state.lastValidAnalysisFindings = [];
          state.selectedVmFindingId = null;
          state.vmFindings = vmVisibleFindings(state);
          state.vmOpcodeWorkspace = state.lastValidVmOpcodeWorkspace = null;
          state.vmOpcodeWorkspaceRequestId = null;
          state.vmOpcodeWorkspaceEtag = null;
          state.vmOpcodeWorkspaceEmbedded = false;
          state.vmOpcodeWorkspaceStatus = 'loading';
          state.vmOpcodeWorkspaceError = null;
          state.vmHostLinks = null;
          state.vmHostLinksStatus = 'loading';
          state.vmHostLinksGeneration += 1;
          state.selectedVmHandlerKey = null;
        }
        // The lab lists findings, so a session of many plain scripts reads as
        // a count rather than one result per artifact.
        const query = `?${new URLSearchParams({...(selection ? {request_id: selection.request_id,
          session_id: selection.root_event.session_id, root_process_id: String(selection.root_event.process_id),
          root_sequence_number: selection.root_event.sequence_number} : {}), view: 'findings', wait_ms: String(VM_ANALYSIS_WAIT_MS)})}`;
        state.vmAnalysisStatus = 'loading';
        state.vmAnalysisError = null;
        // The answer holds every record stored by now, so by this poll at least.
        // While that analysis runs the answer can be an earlier one: it is shown,
        // and asked again for the one that holds them.
        const revision = state.evidenceRevision, time = new Date();
        const earlier = () => state.vmAnalysisDocument?.store_changed === true && state.vmAnalysisDocument.analyzed_up_to_ms < time;
        if (!sameSelection) renderVmLab();
        try {
          do {
            const headers = state.vmAnalysisEtag ? {'If-None-Match': state.vmAnalysisEtag} : {};
            const answer = await readVmDocument(`/api/analysis/vm${query}`, headers, current, wanted);
            if (!current()) return;
            if (!answer) {
              // Nothing shows the analysis any more. It goes on in the backend, and
              // the next view of it finds it further on or done.
              if (state.vmAnalysisDocument) state.vmAnalysisStatus = 'ready';
              return;
            }
            const {response, document} = answer;
            if (response.status === 304) {
              if (selection && (!state.vmAnalysisDocument || !vmAnalysisMatchesSelection(state.vmAnalysisDocument, selection))) {
                throw new TypeError('VM analysis cache has no matching selection');
              }
              state.vmAnalysisStatus = 'ready';
              noteVmAnalysisCovers(revision, time);
              await refreshVmOpcodeWorkspace(null, key, current, wanted);
            } else {
              if (!response.ok) throw await responseError(response, `Analyzer returned ${response.status}`);
              if (!isVmAnalysisDocument(document) || !vmAnalysisMatchesSelection(document, selection)) {
                throw new TypeError('Malformed or mismatched VM analysis response');
              }
              state.vmAnalysisEtag = response.headers.get('ETag');
              state.vmAnalysisStatus = 'ready';
              state.vmAnalysisDocument = document;
              state.lastValidAnalysisFindings = vmFindingsFromAnalysis(document);
              state.vmFindings = vmVisibleFindings(state);
              noteVmAnalysisCovers(revision, time);
              await refreshVmOpcodeWorkspace(document, key, current, wanted);
            }
            if (!current()) return;
            await refreshVmHostLinks(wanted);
            if (current() && response.status !== 304 && earlier()) renderVmLab();
          } while (current() && earlier() && wanted());
        } catch (error) {
          if (!current()) return;
          retainVmAnalysisOnFailure(state,
            error instanceof TypeError || error instanceof SyntaxError ? 'malformed' : 'unavailable', error.message);
        } finally {
          if (current()) {
            state.vmAnalysisProgress = null;
            renderVmLab();
            // The Analyst counts the findings a script would get.
            if (typeof renderAnalystExecution === 'function' && !document.querySelector('#screen-analyst').hidden) renderAnalystExecution();
            state.vmAnalysisRestUntil = Date.now() + Math.min(10 * (Date.now() - time), 30000);
          }
        }
      }

      // `store_changed` marks an analysis of an earlier state, sent because the
      // one of this state outlasted the read, and says up to when it holds.
      function noteVmAnalysisCovers(revision, time) {
        const {store_changed: changed, analyzed_up_to_ms: upTo} = state.vmAnalysisDocument ?? {};
        state.vmAnalysisRevision = revision;
        state.vmAnalysisTime = (changed ? new Date(upTo) : time).toLocaleTimeString([], {hour: '2-digit', minute: '2-digit', second: '2-digit'});
        noteVmAnalysisScope();
      }

      function vmField(label, value) {
        const field = document.createElement('div'); field.className = 'vm-field';
        field.append(textElement('span', '', label), textElement('strong', '', value));
        return field;
      }

      // Host links are read after a fetched workspace, never for an embedded one.
      function vmHostLinksPending() {
        return state.vmHostLinksStatus === 'loading' && Boolean(state.vmOpcodeWorkspace) && !state.vmOpcodeWorkspaceEmbedded;
      }

      function vmRuntimeContextText(result) {
        const context = result.runtime_context;
        if (!context) return result.runtime === 'mixed' ? 'see each linked artifact' : 'not recorded';
        const count = (value, word) => `${value.toLocaleString('en-US')} ${word}${value === 1 ? '' : 's'}`;
        const total = key => context.signal_records.reduce((sum, signal) => sum + signal[key], 0);
        const own = `${count(total('observed'), 'browser-signal record')} naming this artifact`;
        if (context.frame_attribution === 'unavailable') return `frame unknown · ${own}`;
        return `frame ${context.frame_id} · ${count(context.request_records, 'request record')} · ` +
          `${own} · ${count(total('correlated'), 'other signal record')}`;
      }

      function vmSessionPresentation(targetState) {
        const analysis = targetState.vmAnalysisDocument;
        const finding = targetState.vmFindings?.find(item => item.findingId === targetState.selectedVmFindingId);
        const workspaceDocument = targetState.vmOpcodeWorkspace;
        const workspace = finding && workspaceDocument?.analysis_digest === analysis?.document_digest
          ? vmOpcodeWorkspaceForFinding(workspaceDocument, finding) : null;
        const mode = workspace?.capture_mode ?? analysis?.capture_mode ?? 'unknown';
        if (mode === 'native-stealth') {
          return {
            mode: 'stealth',
            label: 'Native stealth',
            copy: 'This capture was launched without the DevTools endpoint. This records launch mode; it does not establish that the session was undetectable.'
          };
        }
        if (mode === 'cdp-attached') {
          return {
            mode: 'cdp',
            label: 'CDP attached',
            copy: 'This capture was launched with a DevTools endpoint for CDP. This does not establish which inspector domains were enabled.'
          };
        }
        return {
          mode: 'recorded',
          label: 'Recorded evidence',
          copy: 'Stored findings do not prove which live session mode produced them.'
        };
      }

      function renderVmSessionStatus() {
        if (!elements.vmSessionStatus) return;
        const presentation = vmSessionPresentation(state);
        const chip = textElement('span', 'vm-session-chip', presentation.label);
        chip.dataset.mode = presentation.mode;
        elements.vmSessionStatus.replaceChildren(
          chip,
          textElement('span', 'vm-session-copy', presentation.copy)
        );
      }

      function vmWorkspaceNotice(workspace) {
        const notice = document.createElement('div');
        notice.className = 'vm-workspace-notice';
        let kind = state.vmOpcodeWorkspaceStatus;
        let message = '';
        if (kind === 'malformed') {
          message = `Malformed opcode workspace was rejected. Detection findings remain visible.${workspace ? ' The last valid workspace is retained.' : ''}`;
        } else if (kind === 'unavailable') {
          message = `Opcode workspace unavailable. Detection findings remain visible.${workspace ? ' The last valid workspace is retained.' : ''}`;
        } else if (kind === 'loading') {
          message = 'Loading opcode workspace.';
        } else if (!workspace) {
          kind = 'empty';
          message = 'No opcode handlers were mapped for this file. What put it on the list is below.';
        }
        if (!message) return null;
        notice.dataset.kind = kind;
        notice.setAttribute('role', 'status');
        notice.textContent = message;
        return notice;
      }

      function formatVmHexPreview(hex) {
        if (!hex) return '';
        const bytes = hex.match(/.{2}/g) ?? [];
        const lines = [];
        for (let offset = 0; offset < bytes.length; offset += 16) {
          lines.push(bytes.slice(offset, offset + 16).join(' '));
        }
        return lines.join('\n');
      }

      function vmModelLabel(workspace) {
        if (workspace.model === 'stack') return 'stack model';
        if (workspace.model === 'register') return 'register model';
        return 'stack or registers unproven';
      }

      function vmEvidenceClassText(workspace) {
        switch (workspace.evidence_class) {
          case 'guest-opcode-isa':
            return 'Guest opcode ISA. Samples or owned effects bind an opcode to one handler with guest PC units.';
          case 'handler-table-candidate':
            return 'Handler table candidate. Static selector arms map to entries. This is not a proven guest opcode ISA.';
          case 'call-indirect-table':
            return 'Call-indirect table. Funcref or element entries are handlers. Targets are not guest opcodes.';
          case 'cff-helper':
            return 'CFF helper. Small branch table, demoted when a larger dispatch site is present. Not a guest opcode ISA.';
          default:
            return 'No handler table was recovered. Missing arms are not a guest opcode ISA.';
        }
      }

      function vmDispatchEvidenceText(site) {
        switch (site.evidence_class) {
          case 'cff-helper': return 'CFF helper';
          case 'handler-table-candidate': return 'Handler table candidate';
          case 'call-indirect-table': return 'Call-indirect table';
          default: return 'Static dispatch candidate';
        }
      }

      // Structural dispatch classification, inserted as text only. A router
      // never supplies guest opcodes, whatever its arm count.
      function vmDispatchShapeSite(workspace, byteOffset) {
        return workspace.dispatch_classification?.sites.find(site => site.location.byte_offset === byteOffset) ?? null;
      }

      function vmCountText(count, singular, plural = `${singular}s`) {
        return `${count} ${count === 1 ? singular : plural}`;
      }

      // Older documents carry no classification; their rows stay unchanged.
      function vmDispatchShapeSuffix(workspace, byteOffset) {
        return workspace.dispatch_classification ? ` · ${vmDispatchShapeText(vmDispatchShapeSite(workspace, byteOffset))}` : '';
      }

      function vmDispatchShapeText(site) {
        if (!site) return 'structure not classified';
        const axes = `${site.dispatch_kind} / ${site.selector_source} / ${site.repeats}`;
        if (site.role === 'multiplexer') return `${axes} · router, no guest opcodes claimed`;
        const helper = site.selector.through_helper ? ', fetched through a helper' : '';
        if (site.selector.arming_withheld) return `${axes} · cursor-loop interpreter candidate${helper}, not armed by itself (${site.selector.arming_withheld})`;
        if (site.role === 'interpreter-candidate') return `${axes} · cursor-loop interpreter candidate${helper}`;
        if (['string', 'arguments'].includes(site.buffer_kind)) return `${axes} · ${site.buffer_kind} scan, no guest opcodes claimed`;
        if (site.selector.ladder_left_out) return `${axes} · may be ordinary code (${site.selector.ladder_left_out}), no guest opcodes claimed`;
        if (site.selector.through_lookup) return `${axes} · second-level lookup, no guest opcodes claimed`;
        return `${axes} · not an interpreter loop`;
      }

      function renderVmDispatchStructure(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.append(textElement('h4', '', 'Dispatch structure'));
        const classification = workspace.dispatch_classification;
        if (!classification) {
          section.dataset.vmEmpty = 'true';
          section.append(textElement('p', '', 'No structural dispatch classification is retained in this document.'));
          return section;
        }
        const roles = classification.role_counts;
        section.append(textElement('p', '', `${vmCountText(classification.site_count, 'classified site')}: ${vmCountText(roles['interpreter-candidate'], 'cursor-loop interpreter candidate')}, ${vmCountText(roles.multiplexer, 'router')}, ${roles.other} other. ${classification.omitted_site_count ? `${classification.sites.length} listed; ${classification.omitted_site_count} more were not listed by the earlier detector that produced this document.` : 'Every classified site is listed.'}`));
        for (const omission of classification.omissions) {
          const count = omission.omitted_records === undefined ? '' : ` ${vmCountText(omission.omitted_records, 'record')} omitted.`;
          section.append(textElement('p', 'vm-workspace-notice', `${omission.reason}: ${omission.detail}${count}`));
        }
        section.append(textElement('p', '', 'Structural classification only: kind / selector source / repeats. A router dispatches once on a call argument; its arms and constants are routing labels and no guest opcodes are claimed. Only a cursor-loop interpreter candidate supplies opcode handlers.'));
        appendVmPagedRows(section, classification.sites, 'dispatch sites', site => {
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const where = site.location.line !== null
            ? `line ${site.location.line}:${site.location.column}`
            : `${site.location.function_index === null ? 'module' : `f${site.location.function_index}`} · byte ${site.location.byte_offset}`;
          row.append(textElement('summary', '', `${site.instruction} · ${where} · ${vmDispatchShapeText(site)}`));
          const loop = site.loop ? `loop bytes [${site.loop.byte_offset}, ${site.loop.byte_offset + site.loop.byte_size})` : 'no enclosing loop';
          const arms = site.arm_count === null ? 'arm count unknown' : `${site.arm_count} ${site.dispatch_kind === 'compare_chain' ? 'comparisons' : 'arms'}`;
          const buffer = site.buffer_kind === null ? '' : ` · buffer ${site.buffer_kind}`;
          row.append(textElement('p', 'vm-effect-detail', `Selector ${site.selector.expression} · ${arms} · ${loop}${buffer}`));
          if (site.table) {
            // A site lists the first 32 slots of the set its table and type share.
            const more = (site.table.matching_slot_count ?? 0) - (site.table.matching_slots?.length ?? 0);
            const slots = site.table.matching_slots === null ? 'table layout unknown'
              : `${site.table.matching_slot_count} of ${countText(site.table.populated_slot_count, 'placed slot')} match type ${site.table.type_index}: ${site.table.matching_slots.join(', ') || 'none'}${more > 0 ? `, and ${more} more` : ''}`;
            row.append(textElement('p', 'vm-effect-detail', `Table ${site.table.table_index} · ${slots}`));
          }
          return row;
        });
        return section;
      }

      function renderVmHandlerTables(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.append(textElement('h4', '', 'Handler tables'));
        const tables = Array.isArray(workspace.handler_tables) ? workspace.handler_tables : [];
        if (!tables.length) {
          section.dataset.vmEmpty = 'true';
          section.append(textElement('p', '', 'No clustered handler table is retained. Static arms are not a guest opcode ISA.'));
          return section;
        }
        section.append(textElement('p', '', 'Duplicate targets are clustered. selector_count is exact. A listed selector prefix is not a shorter table. These rows do not prove a guest PC, stack, or registers.'));
        appendVmPagedRows(section, tables, 'handler tables', table => {
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const count = table.kind === 'br_table'
            ? `${countText(table.arm_count, 'arm')}, ${countText(table.unique_target_count, 'unique target')}`
            : table.kind === 'element'
              ? `${countText(table.entry_count, 'slot')}, ${countText(table.unique_target_count, 'unique function')}`
              : 'dynamic target';
          const shape = table.byte_offset === null ? '' : vmDispatchShapeSuffix(workspace, table.byte_offset);
          row.append(textElement('summary', '', `${table.kind} · ${table.evidence_class} · ${count}${shape}`));
          const clusters = table.clusters.map(cluster => {
            const noun = table.kind === 'element' ? 'function' : 'label depth';
            const more = cluster.selectors.length < cluster.selector_count ? ` · listed ${cluster.selectors.length} of ${cluster.selector_count}` : '';
            return `${noun} ${cluster.target} · selectors ${cluster.selectors.join(', ') || 'none'}${more}`;
          });
          if (table.omitted_cluster_count) clusters.push(`${countText(table.omitted_cluster_count, 'additional target cluster')} omitted`);
          row.append(textElement('p', 'vm-effect-detail', clusters.join('; ') || 'No static targets.'));
          if (Array.isArray(table.segments) && table.segments.length) {
            row.append(textElement('p', 'vm-effect-detail', table.segments.map(segment => segment.placement === 'placed'
              ? `segment ${segment.segment_index} at slot ${segment.offset} · ${countText(segment.entry_count, 'entry', 'entries')}`
              : segment.placement === 'relative'
                ? `segment ${segment.segment_index} relative to imported global ${segment.global_index} · ${countText(segment.entry_count, 'entry', 'entries')}, slots unknown`
                : segment.placement === 'out-of-range'
                  ? `segment ${segment.segment_index} at slot ${segment.offset} ends past the declared table size · ${countText(segment.entry_count, 'entry', 'entries')}, not placed`
                  : segment.placement === 'unreached'
                    ? `segment ${segment.segment_index} at slot ${segment.offset} follows an out-of-range segment · ${countText(segment.entry_count, 'entry', 'entries')}, never applied`
                    : `segment ${segment.segment_index} offset unresolved · ${countText(segment.entry_count, 'entry', 'entries')}, slots unknown`).join('; ') +
              (table.omitted_segment_count ? `; ${vmCountText(table.omitted_segment_count, 'more segment')} not listed` : '')));
          }
          return row;
        });
        return section;
      }

      function renderVmDispatchSites(workspace) {
        const panel = document.createElement('div');
        panel.append(renderVmDispatchInventory(workspace));
        if (workspace.dispatch_classification) panel.append(renderVmDispatchStructure(workspace));
        return panel;
      }

      function renderVmDispatchInventory(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.append(textElement('h4', '', 'Static dispatch inventory'));
        const inventory = workspace.dispatch_inventory;
        if (!inventory) {
          section.append(textElement('p', '', 'No module-wide dispatch inventory is retained in this document.'));
          return section;
        }
        section.append(textElement('p', '', `${vmCountText(inventory.site_count, 'module site')}: ${inventory.br_table_count} br_table, ${inventory.call_indirect_count} call_indirect. ${inventory.omitted_site_count ? `${vmCountText(inventory.candidates.length, 'ranked site')} retained; ${inventory.omitted_site_count} more were not listed by the earlier detector that produced this document.` : 'Every site is ranked and listed.'}`));
        section.append(textElement('p', '', 'Candidate dispatchers are ranked by loop shape, then by br_table arm count or call_indirect element fanout. Arm counts exclude the default. Unique branch targets cluster repeated Wasm labels. A small br_table is a CFF/relooper candidate, a large br_table is a handler-table candidate, and call_indirect is an indirect funcref candidate. None of these is a proven guest opcode ISA. This inventory does not invent registers, a stack, or a guest PC.'));
        const retainedRows = vmOpcodeRows(workspace);
        const classificationLabel = classification => classification === 'cff-helper-candidate' ? 'CFF / relooper candidate'
          : classification === 'indirect-handler-candidate' ? 'indirect funcref candidate' : 'handler-table candidate';
        appendVmPagedRows(section, inventory.candidates, 'dispatch candidates', site => {
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const selected = site.byte_offset === inventory.selected_byte_offset;
          const count = site.kind === 'call_indirect'
            ? (site.element_fanout === null ? 'element fanout unknown' : counted(site.element_fanout, 'static element entry', 'static element entries'))
            : `${counted(site.arm_count, 'arm')} + default · ${counted(site.unique_target_count, 'unique branch target')}`;
          const rank = inventory.candidates.indexOf(site) + 1;
          const classification = classificationLabel(site.classification);
          const honesty = site.kind === 'call_indirect'
            ? 'Static funcref initializers only. No arm index, guest opcode, guest PC, register, or stack is inferred.'
            : site.classification === 'dispatch-candidate'
              ? 'Selector index to Wasm branch target. Samples are absent, so this is a handler-table candidate, not a proven guest opcode ISA. No guest PC, register, or stack is inferred.'
              : 'Static CFF or relooper arms. No guest opcode, guest PC, register, or stack is inferred.';
          // Rank and the heuristic label stay in the collapsed summary. Opening
          // every row is not usable once a module lists hundreds of sites.
          row.append(textElement('summary', '', `#${rank} · ${selected ? 'Default · ' : ''}f${site.function_index} · ${site.kind} · ${count} · byte ${site.byte_offset} · ${classification}${vmDispatchShapeSuffix(workspace, site.byte_offset)}`));
          if (selected) row.open = true;
          row.append(textElement('p', 'vm-effect-detail', `${classification} · ${vmDispatchEvidenceText(site)} · body ${countText(site.function_body_size, 'byte')} · loop depth ${site.loop_depth} · IP-like read/write pattern ${site.ip_like ? 'present' : 'absent'}. ${honesty}`));
          const retained = retainedRows.find(candidate => candidate.source === `${site.byte_offset} + ${countText(site.byte_size, 'byte')}`);
          if (retained) {
            const select = textElement('button', 'secondary-button', 'Select retained site'); select.type = 'button';
            const chooseRetainedSite = () => {
              const handler = [...document.querySelectorAll('.vm-handler-row')].find(item => item.dataset.handlerKey === retained.key);
              if (!handler) return;
              // An excluding filter hides the row. Clear it before activation so
              // the analyst lands on the site instead of a hidden selection.
              if (handler.hidden) {
                const scope = handler.closest('.vm-workspace') || handler.closest('.vm-workspace-card') || document;
                const filter = scope.querySelector('input[aria-label="Filter retained handlers"], input[type="search"]');
                if (filter) { filter.value = ''; filter.dispatchEvent(new Event('input')); }
              }
              handler.click(); revealVmHandler(handler); handler.focus({preventScroll: true});
            };
            select.addEventListener('click', chooseRetainedSite);
            // Own Enter and Space here. A keydown without the browser's default
            // button activation must still clear an excluding filter.
            select.addEventListener('keydown', event => {
              if (event.repeat || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
              if (event.key !== 'Enter' && event.key !== ' ') return;
              event.preventDefault();
              chooseRetainedSite();
            });
            row.append(select);
          } else {
            row.append(textElement('p', 'vm-effect-detail', 'Not in the retained handler neighborhood. This inventory does not expand or execute it.'));
          }
          return row;
        });
        return section;
      }

      function renderVmHandlers(workspace, onSelection = null) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        const rows = vmOpcodeRows(workspace);
        const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
        const nameOf = row => names?.nameFor('handler', row, workspace) ?? null;
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        const listingCount = workspace.runtime !== 'webassembly'
          ? counted(workspace.handlers.length, 'candidate handler')
          : rows.length === workspace.handlers.length
            ? counted(workspace.handlers.length, 'dispatch-arm candidate', 'dispatch-arm candidates')
            : `${counted(rows.length, 'dispatch site')} · ${counted(workspace.handlers.length, 'retained arm')}`;
        heading.append(textElement('h4', '', 'Handler listing'), textElement('span', '', listingCount));
        section.append(heading);
        if (!rows.some(row => row.key === state.selectedVmHandlerKey)) {
          state.selectedVmHandlerKey = rows[0]?.key ?? null;
        }
        if (rows.length === 0) {
          section.append(textElement('div', 'vm-workspace-empty', 'No handler candidates were characterized. Missing samples do not suppress inferred handlers.'));
          return section;
        }
        const header = document.createElement('div'); header.className = 'vm-handler-head';
        header.setAttribute('aria-hidden', 'true');
        ['Source offset', 'Opcode', 'Operation / handler', 'Evidence', 'Samples'].forEach(label => header.append(textElement('span', '', label)));
        const list = document.createElement('div'); list.className = 'vm-handler-list';
        list.setAttribute('role', 'listbox'); list.setAttribute('aria-label', 'Opcode handlers');
        const selectRow = (row, focus = true) => {
          state.selectedVmHandlerKey = row.dataset.handlerKey;
          [...list.querySelectorAll('.vm-handler-row')].forEach(candidate => {
            const selected = candidate === row;
            candidate.setAttribute('aria-selected', String(selected));
            candidate.tabIndex = selected ? 0 : -1;
          });
          if (focus) row.focus({ preventScroll: true });
          if (onSelection) onSelection(row.dataset.handlerKey);
          document.querySelectorAll('[data-vm-symbol-key]').forEach(symbol => symbol.setAttribute('aria-pressed', String(symbol.dataset.vmSymbolKey === row.dataset.handlerKey)));
        };
        rows.forEach(rowData => {
          const row = document.createElement('button'); row.className = 'vm-handler-row'; row.type = 'button';
          row.dataset.handlerKey = rowData.key;
          row.setAttribute('role', 'option');
          row.setAttribute('aria-selected', String(rowData.key === state.selectedVmHandlerKey));
          row.tabIndex = rowData.key === state.selectedVmHandlerKey ? 0 : -1;
          const label = document.createElement('span'); label.className = 'vm-handler-label';
          // A researcher name leads the cell; the analyzer label, opcode and
          // source offsets stay visible beside it.
          const researcher = textElement('span', 'researcher-name', nameOf(rowData) ?? '');
          researcher.hidden = !researcher.textContent;
          label.append(researcher, textElement('strong', '', rowData.label), textElement('small', '', `source ${rowData.source}`));
          for (const position of rowData.positions) label.append(textElement('small', '', position));
          if (!rowData.positions.length) label.append(textElement('small', '', 'PC unknown · sampled handler unknown · bytecode unknown'));
          if (rowData.samples > rowData.positions.length) label.append(textElement('small', '',
            `${countText(rowData.samples - rowData.positions.length, 'additional accepted sample')}; ${countText(rowData.retainedPositions, 'position')} retained in the workspace.`));
          const epistemic = textElement('span', 'vm-handler-state', rowData.state);
          epistemic.dataset.state = rowData.state;
          row.append(
            textElement('span', 'vm-handler-source', rowData.source),
            textElement('strong', 'vm-handler-opcode', rowData.opcode),
            label,
            epistemic,
            textElement('span', 'vm-handler-samples', String(rowData.samples)),
            textElement('span', 'vm-handler-notes', rowData.notes)
          );
          row.addEventListener('click', () => selectRow(row));
          row.addEventListener('keydown', event => {
            if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            const options = [...list.querySelectorAll('.vm-handler-row')].filter(option => !option.hidden);
            const current = options.indexOf(row);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? options.length - 1
              : (current + (event.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length;
            selectRow(options[next]);
          });
          list.append(row);
        });
        const toolbar = document.createElement('div'); toolbar.className = 'vm-listing-toolbar';
        toolbar.setAttribute('role', 'group'); toolbar.setAttribute('aria-label', 'Handler navigation');
        for (const [label, direction, glyph] of [['Previous handler', -1, '↑'], ['Next handler', 1, '↓']]) {
          const button = textElement('button', 'secondary-button', glyph); button.type = 'button';
          button.title = label; button.setAttribute('aria-label', label);
          button.addEventListener('click', () => {
            const visible = [...list.children].filter(row => !row.hidden);
            if (!visible.length) return;
            const index = visible.findIndex(row => row.dataset.handlerKey === state.selectedVmHandlerKey);
            const nextIndex = index < 0 ? (direction < 0 ? visible.length - 1 : 0) : (index + direction + visible.length) % visible.length;
            const next = visible[nextIndex];
            selectRow(next); next.scrollIntoView({block: 'nearest'});
          });
          toolbar.append(button);
        }
        const search = document.createElement('input'); search.type = 'search'; search.placeholder = 'Filter handlers';
        search.setAttribute('aria-label', 'Filter retained handlers'); search.maxLength = 256;
        const count = textElement('span', 'vm-listing-count', counted(rows.length, 'handler'));
        count.setAttribute('role', 'status');
        search.addEventListener('input', () => {
          const query = search.value.trim().toLowerCase();
          const visible = [...list.children].filter((row, index) => {
            row.hidden = !`${rows[index].source} ${rows[index].opcode} ${rows[index].label} ${nameOf(rows[index]) ?? ''}`.toLowerCase().includes(query);
            return !row.hidden;
          });
          [...list.children].forEach(row => { row.tabIndex = -1; });
          const selected = visible.find(row => row.dataset.handlerKey === state.selectedVmHandlerKey) ?? visible[0];
          if (selected) selected.tabIndex = 0;
          count.textContent = `${visible.length} / ${counted(rows.length, 'handler')}`;
          [...toolbar.querySelectorAll('button')].forEach(button => { button.disabled = !visible.length; });
          updateVmNavigationMenus();
        });
        toolbar.append(search, count);
        section.append(toolbar, header, list);
        return section;
      }

      // Nothing to page draws nothing: the panel's own line says why it is empty.
      function appendVmPagedRows(target, items, label, renderRow, pageSize = 32) {
        if (!items.length) return;
        const controls = document.createElement('div'); controls.className = 'vm-evidence-pager';
        controls.setAttribute('role', 'group'); controls.setAttribute('aria-label', `${label} pages`);
        const previous = textElement('button', 'secondary-button', `Previous ${label}`); previous.type = 'button';
        const next = textElement('button', 'secondary-button', `Next ${label}`); next.type = 'button';
        const status = textElement('span', 'vm-listing-count', ''); status.setAttribute('role', 'status');
        const rows = document.createElement('div'); rows.dataset.vmPagedRows = label;
        let page = 0;
        const draw = () => {
          const start = page * pageSize;
          rows.replaceChildren(...items.slice(start, start + pageSize).map(renderRow));
          status.textContent = `${items.length ? start + 1 : 0}–${Math.min(items.length, start + pageSize)} of ${items.length} ${label}`;
          previous.disabled = page === 0; next.disabled = start + pageSize >= items.length;
        };
        previous.addEventListener('click', () => { if (previous.disabled) return; page--; draw(); (previous.disabled ? next : previous).focus(); });
        next.addEventListener('click', () => { if (next.disabled) return; page++; draw(); (next.disabled ? previous : next).focus(); });
        controls.append(previous, status, next); target.append(controls, rows); draw();
      }

      function vmEffectCellText(cell) {
        const location = cell.index ?? (cell.operand === null ? 'unknown' : `operand ${cell.operand}`);
        return `${cell.space}[${location}] = ${cell.value ?? 'unknown'}`;
      }

      function renderVmEffects(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.setAttribute('aria-label', 'Declarative opcode effects');
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        heading.append(textElement('h4', '', 'Declarative effects'), textElement('span', '', 'owned declarations · no execution'));
        section.append(heading);
        const effects = workspace.handlers.flatMap(handler => handler.effects.map(effect => ({handler, effect})));
        appendVmPagedRows(section, effects, 'effects', ({handler, effect}) => {
            const row = document.createElement('details'); row.className = 'vm-effect-row';
            const summary = document.createElement('summary');
            summary.textContent = `Opcode ${handler.opcode ?? 'unknown'} · ${effect.operation} · ${effect.evidence_class}`;
            row.append(summary);
            const fields = document.createElement('div'); fields.className = 'vm-fields';
            const span = value => value === null ? 'unknown' : `${value.byte_offset} + ${countText(value.byte_size, 'byte')}`;
            const target = effect.flow.target_operand === null ? effect.flow.target_offset ?? 'unknown' : `operand ${effect.flow.target_operand}`;
            fields.append(vmField('effect', effect.effect_id), vmField('instruction bytes', effect.instruction_size ?? 'unknown'),
              vmField('flow', `${effect.flow.kind}${['branch', 'jump', 'call'].includes(effect.flow.kind) ? ` → ${target}` : ''}`),
              vmField('atomic group', span(effect.atomic_group)), vmField('superoperator', span(effect.superoperator)));
            row.append(fields);
            const body = document.createElement('div'); body.className = 'vm-effect-detail';
            body.append(textElement('div', '', `Operands: ${effect.operand_layout.length ? effect.operand_layout.map(operand => `${operand.name} (${operand.kind}): ${operand.byte_offset === null ? 'byte location unknown' : `+${operand.byte_offset}, ${countText(operand.byte_size, 'byte')}, little-endian`}`).join('; ') : 'none declared'}`),
              textElement('div', '', `Reads: ${effect.reads.length ? effect.reads.map(vmEffectCellText).join('; ') : 'none declared'}`),
              textElement('div', '', `Writes: ${effect.writes.length ? effect.writes.map(vmEffectCellText).join('; ') : 'none declared'}`));
            row.append(body);
            if (handler.effects.length > 1 && !vmUniqueWorkspaceEffect(handler)) row.append(textElement('p', 'vm-workspace-notice', 'Conflicting declarations. None is selected for traversal.'));
            return row;
        });
        if (effects.length === 0) section.dataset.vmEmpty = 'true';
        if (effects.length === 0) section.append(textElement('div', 'vm-workspace-empty', 'No source-bound declarative effects are available. Observed changed cells do not establish reads or causes.'));
        return section;
      }

      function renderVmReachability(workspace) {
        const traversal = workspace.traversal;
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.setAttribute('aria-label', 'Reachable guest instructions');
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        heading.append(textElement('h4', '', 'Reachable instructions'), textElement('span', '', `${countText(traversal.instructions.length, 'position')} · ${traversal.complete ? 'walk complete' : 'frontier remains'}`));
        section.append(heading);
        if (!traversal.instructions.length) section.dataset.vmEmpty = 'true';
        section.append(textElement('div', 'vm-effect-detail', 'Declared static possibilities. Both branch edges are followed without executing captured source or modules.'));
        const rows = document.createElement('div'); rows.className = 'vm-reachable-list';
        const outgoing = new Map();
        for (const edge of traversal.edges) {
          const key = `${edge.artifact_id}:${edge.from_offset}`;
          if (!outgoing.has(key)) outgoing.set(key, []);
          outgoing.get(key).push(edge);
        }
        appendVmPagedRows(rows, traversal.instructions, 'reachable instructions', instruction => {
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const title = document.createElement('summary');
          title.textContent = `Artifact ${instruction.artifact_id} · byte ${instruction.byte_offset} · opcode ${instruction.opcode} · ${countText(instruction.byte_size, 'byte')}`;
          const edges = outgoing.get(`${instruction.artifact_id}:${instruction.byte_offset}`) ?? [];
          row.append(title, textElement('div', 'vm-effect-detail', `${instruction.effect_id}: ${edges.length ? edges.map(edge => `${edge.kind} → ${edge.to_offset ?? 'unknown'}`).join('; ') : 'halt, no successor'}`));
          return row;
        });
        section.append(rows);
        const frontier = document.createElement('ul'); frontier.className = 'vm-coverage-omissions';
        if (traversal.frontier.length === 0) frontier.append(textElement('li', '', 'No unresolved reachable edge. This does not prove runtime termination or semantics.'));
        for (const stop of traversal.frontier) frontier.append(textElement('li', '', `Artifact ${stop.artifact_id ?? 'unknown'} · byte ${stop.byte_offset ?? 'unknown'}: ${stop.reason}`));
        section.append(frontier);
        return section;
      }

      function renderVmBytecode(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        heading.append(textElement('h4', '', 'Bytecode'), textElement('span', '', 'bounded evidence preview'));
        section.append(heading);
        const previews = [...workspace.snapshots];
        if (workspace.captured_module_preview) previews.push({...workspace.captured_module_preview, origin: 'captured-module'});
        const selector = document.createElement('select'); selector.className = 'vm-snapshot-selector'; selector.setAttribute('aria-label', 'Retained byte evidence');
        previews.forEach((snapshot, index) => { const option = document.createElement('option'); option.value = String(index); option.textContent = `Artifact ${snapshot.artifact_id} · ${snapshot.origin === 'captured-module' ? `dispatch at byte ${snapshot.byte_offset} · ` : ''}${countText(snapshot.byte_count, 'byte')}`; selector.append(option); });
        if (!previews.some(snapshot => snapshot.preview_hex)) section.dataset.vmEmpty = 'true';
        if (!previews.length) selector.append(Object.assign(textElement('option', '', 'No retained byte evidence'), {value: '0'}));
        const initial = Math.max(0, previews.findIndex(snapshot => snapshot.artifact_id === workspace.bytecode_artifact_id));
        selector.value = String(initial); selector.disabled = previews.length === 0;
        const label = document.createElement('label'); label.append(document.createTextNode('Retained evidence '), selector);
        const previewPanel = document.createElement('div'); section.append(label, previewPanel);
        const draw = () => {
          const snapshot = previews[Number(selector.value)] ?? null;
          previewPanel.replaceChildren();
          const fields = document.createElement('div'); fields.className = 'vm-fields vm-bytecode-fields';
          fields.append(
            vmField('artifact', snapshot?.artifact_id ?? workspace.bytecode_artifact_id ?? 'not captured'),
            vmField('digest', snapshot?.sha256 ?? 'not recorded'),
            vmField('origin', snapshot?.origin ?? 'unavailable'),
            vmField(snapshot?.origin === 'captured-module' ? 'instruction bytes' : 'snapshot bytes', snapshot?.byte_count ?? 0),
            vmField('truncation', snapshot?.truncated === true ? 'preview truncated' : snapshot?.truncated === false ? 'complete preview' : 'not recorded'),
            vmField('unavailable reason', snapshot?.unavailable_reason ?? 'none')
          );
          if (snapshot?.origin === 'captured-module') fields.append(vmField('module byte offset', snapshot.byte_offset));
          previewPanel.append(fields);
          if (snapshot?.artifact_id && state.artifacts?.some(artifact => artifact.artifact_id === snapshot.artifact_id && isSourceArtifact(artifact))) {
            const mapButton = textElement('button', 'secondary-button', 'Open map');
            mapButton.type = 'button';
            mapButton.addEventListener('click', () => { showScreen('sources'); if (selectArtifact(snapshot.artifact_id)) entropyMap.open(); });
            previewPanel.append(mapButton);
          }
          const preview = formatVmHexPreview(snapshot?.preview_hex);
          if (preview) {
            const bytes = textElement('pre', 'vm-bytecode-preview', preview);
            bytes.setAttribute('aria-label', snapshot?.origin === 'captured-module' ? 'Captured module instruction hex preview' : 'Bytecode hex preview');
            previewPanel.append(bytes);
            if (snapshot?.origin === 'captured-module') {
              previewPanel.append(textElement('p', 'vm-effect-detail', 'Dispatch instruction bytes from the captured module. This is not a runtime memory snapshot.'));
            }
          } else {
            previewPanel.append(textElement('div', 'vm-workspace-empty', snapshot?.unavailable_reason || 'No bytecode preview was retained.'));
          }
        };
        selector.addEventListener('change', draw); draw();
        return section;
      }

      function renderVmWorkspaceCoverage(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        heading.append(textElement('h4', '', 'Coverage'), textElement('span', '', workspace.coverage.complete ? 'complete' : 'partial'));
        const coverage = workspace.coverage;
        const percent = coverage.retained_snapshot_bytes > 0
          ? Math.max(0, Math.min(100, coverage.characterized_bytes * 100 / coverage.retained_snapshot_bytes))
          : 0;
        const panel = document.createElement('div'); panel.className = 'vm-coverage';
        const line = document.createElement('div'); line.className = 'vm-coverage-line';
        line.append(
          textElement('span', '', 'characterized bytes / retained snapshot bytes'),
          textElement('strong', '', `${coverage.characterized_bytes} / ${coverage.retained_snapshot_bytes}`)
        );
        const bar = document.createElement('div'); bar.className = 'vm-coverage-bar';
        bar.setAttribute('role', 'progressbar'); bar.setAttribute('aria-valuemin', '0');
        bar.setAttribute('aria-valuemax', '100'); bar.setAttribute('aria-valuenow', String(percent));
        const fill = document.createElement('span'); fill.style.width = `${percent}%`; bar.append(fill);
        panel.append(line, bar, textElement('div', 'vm-coverage-counts',
          `${countText(coverage.uncharacterized_bytes, 'uncharacterized byte')} · ${countText(coverage.handler_count, 'handler candidate')}`));
        const omissions = document.createElement('ul'); omissions.className = 'vm-coverage-omissions';
        if (coverage.omissions.length === 0) {
          omissions.append(textElement('li', '', coverage.complete ? 'No named omissions.' : 'Partial coverage has no named omission.'));
        } else {
          coverage.omissions.forEach(omission => {
            const item = document.createElement('li');
            item.append(textElement('strong', '', omission.reason));
            if (omission.detail) item.append(document.createTextNode(`: ${omission.detail}`));
            omissions.append(item);
          });
        }
        section.append(heading, panel, omissions);
        section.append(textElement('h4', '', 'Characterized byte ranges'), textElement('p', 'vm-effect-detail', 'Source-bound attributed bytes, not execution coverage. Ranges may overlap; totals count their union.'));
        appendVmPagedRows(section, coverage.attributions, 'byte attributions', attribution =>
          textElement('p', 'vm-effect-detail', `Artifact ${attribution.artifact_id} · bytes [${attribution.byte_offset}, ${attribution.byte_offset + attribution.byte_size}) · ${countText(attribution.byte_size, 'byte')} · opcode ${attribution.opcode} · ${attribution.kind} · ${attribution.evidence_class}`));
        return section;
      }

      function renderVmWorkspaceUnknowns(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        const heading = document.createElement('div'); heading.className = 'vm-workspace-heading';
        heading.append(textElement('h4', '', 'Residual unknowns'), textElement('span', '', `${workspace.unknowns.length} unresolved`));
        const evidence = document.createElement('div'); evidence.className = 'vm-analysis-evidence vm-workspace-unknowns';
        if (workspace.unknowns.length === 0) {
          const row = document.createElement('div'); row.className = 'vm-analysis-rule';
          row.append(textElement('strong', '', 'unknowns'), textElement('span', '', 'No residual unknowns were reported.'), textElement('b', '', '0'));
          evidence.append(row);
        } else {
          workspace.unknowns.forEach(unknown => {
            const row = document.createElement('div'); row.className = 'vm-analysis-rule';
            row.append(textElement('strong', '', 'unknown'), textElement('span', '', unknown), textElement('b', '', '?'));
            evidence.append(row);
          });
        }
        section.append(heading, evidence);
        return section;
      }
