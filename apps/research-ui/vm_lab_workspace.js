// The VM opcode workspace: owned experiments, host links, session sources,
// native Wasm observations, runtime claims, JavaScript dispatch arming and
// nested guests, the workspace commands and menus, and the finding detail.
// Declarations only: loading it uses nothing that app.js or a later script
// defines.

      const ownedExperimentDrafts = new Map();
      const ownedExperimentResults = new Map();
      // Running and failure text per workspace key. Polls rebuild the form while
      // a request runs, so its outcome cannot live in the form's own DOM node.
      const ownedExperimentNotices = new Map();
      let ownedExperimentPending = false;
      function renderVmOwnedExperiment(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.append(textElement('h4', '', 'Isolated owned opcode experiment'));
        section.append(textElement('p', '', 'Opt-in native fixture only. This disposable process does not use a baseline tab. Confirmation applies only to the listed inputs and does not generalize.'));
        const references = {'32f42d2408c8b2b77539c49ad458f3923d819fedc323e6529bbff7e83b14a52e':'register', 'e757c3029fdbf8ef0c77845e99c9270ad70d533c76a5625fb4d64129543c0812':'stack'};
        const fixture = references[workspace.source_artifact_sha256];
        const candidates = workspace.handlers.flatMap(h => [2,7].includes(h.opcode) ? h.effects.filter(e =>
          ['inferred','observed'].includes(e.evidence_class) && e.operation === (h.opcode === 2 ? 'add_modulo_2_64' : 'branch_nonzero')).map(e=>({opcode:h.opcode,effect:e})) : []);
        if (!fixture || candidates.length === 0) { section.dataset.vmEmpty = 'true'; section.append(textElement('p', '', 'Unavailable: an exact owned reference source and supported effect declaration are required.')); return section; }
        const key = `${state.vmOpcodeWorkspace.document_digest}:${workspace.source_artifact_sha256}:${workspace.interpreter_artifact_id}`;
        const workspaceDigest = state.vmOpcodeWorkspace.document_digest;
        let draft = ownedExperimentDrafts.get(key);
        if (!draft) { if(ownedExperimentDrafts.size>=64) ownedExperimentDrafts.delete(ownedExperimentDrafts.keys().next().value); draft={opcode:String(candidates[0].opcode),left:'7',right:'5',value:'12',next_pc:candidates[0].opcode===2?'3':'10',branch:'true'}; ownedExperimentDrafts.set(key,draft); }
        const form = document.createElement('form'); form.className='vm-experiment-form';
        const select = document.createElement('select'); select.setAttribute('aria-label','Owned opcode');
        candidates.forEach(c=>{ const option=document.createElement('option'); option.value=String(c.opcode); option.textContent=`${c.opcode}: ${c.effect.operation}`;select.append(option); }); select.value=draft.opcode;
        const label = (name,node) => { const l=document.createElement('label');l.append(document.createTextNode(`${name} `),node);form.append(l); };
        label('Opcode',select);
        const fields={};
        for (const [name,title] of [['left','Left input (fixed 7)'],['right','Right input (fixed 5)'],['value','Expected selected value'],['next_pc','Expected next instruction index']]) {
          const input=document.createElement('input');input.type='text';input.inputMode='numeric';input.maxLength=20;input.value=draft[name];
          input.addEventListener('input',()=>{draft[name]=input.value;});fields[name]=input;label(title,input);
        }
        select.addEventListener('change',()=>{draft.opcode=select.value;draft.next_pc=select.value==='2'?'3':'10';fields.next_pc.value=draft.next_pc;});
        const branch=document.createElement('select'); for(const [value,title] of [['true','Taken'],['false','Not taken']]) {const option=document.createElement('option');option.value=value;option.textContent=title;branch.append(option);} branch.value=draft.branch;branch.addEventListener('change',()=>{draft.branch=branch.value;});label('Expected branch (opcode 7)',branch);
        form.append(textElement('p','',fixture==='register'?'Selected state: register 0 for add; unchanged register 2 for branch.':'Selected state: stack slot 0 for add or branch.'));
        const run=document.createElement('button');run.type='submit';run.textContent='Run isolated native experiment';run.disabled=ownedExperimentPending;
        const load=document.createElement('button');load.type='button';load.textContent='Read saved results';
        const output=document.createElement('div');output.className='vm-experiment-output';output.dataset.experimentKey=key;output.setAttribute('role','status');
        const retain = rows => { if(!ownedExperimentResults.has(key) && ownedExperimentResults.size>=64) ownedExperimentResults.delete(ownedExperimentResults.keys().next().value); ownedExperimentResults.set(key,rows); };
        const note = text => { ownedExperimentNotices.delete(key); if(text!==null){ if(ownedExperimentNotices.size>=64) ownedExperimentNotices.delete(ownedExperimentNotices.keys().next().value); ownedExperimentNotices.set(key,text);} };
        // A finished request paints the form now on screen for this key.
        const show = (target = [...document.querySelectorAll('.vm-experiment-output')].find(node=>node.dataset.experimentKey===key) ?? output) => { const text=ownedExperimentNotices.get(key); target.replaceChildren(); if(text!==undefined){target.textContent=text;return;} const rows=ownedExperimentResults.get(key) ?? []; if(rows.length===0) target.append(textElement('p','','No saved result for this exact workspace and selected effect.')); rows.forEach(row=>target.append(textElement('p','',`${row.status}: opcode ${row.request.opcode}, inputs ${row.request.inputs.left}, ${row.request.inputs.right}; expected ${row.request.expected.value}, next PC ${row.request.expected.next_pc}; observed ${row.observed?.effect.value ?? 'unknown'}, handler ${row.observed?.handler_index ?? 'unknown'}, PC ${row.observed?.pc_before ?? 'unknown'} → next PC ${row.observed?.effect.next_pc ?? 'unknown'}. ${row.reason}. These inputs only; does not generalize.`))); };
        show(output);
        form.addEventListener('submit',async event=>{
          event.preventDefault(); if(ownedExperimentPending) return;
          const candidate=candidates.find(c=>String(c.opcode)===select.value); if(!candidate) return;
          const request={command_id:crypto.randomUUID(),fixture,workspace_digest:workspaceDigest,
            source_artifact_sha256:workspace.source_artifact_sha256,interpreter_artifact_id:workspace.interpreter_artifact_id,finding_id:workspace.finding_id,
            opcode:candidate.opcode,effect_id:candidate.effect.effect_id,inputs:{left:fields.left.value,right:fields.right.value},
            expected:{operation:candidate.effect.operation,value:fields.value.value,next_pc:fields.next_pc.value,branch_taken:candidate.opcode===7?branch.value==='true':null}};
          ownedExperimentPending=true;run.disabled=true;note('Running the disposable owned fixture. No automatic retry.');show();
          try {const response=await fetch('/api/analysis/vm/experiments',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(request),signal:AbortSignal.timeout(30000)});
            const row=await response.json();if(!response.ok || !isVmOwnedExperimentRecord(row) || !sameVmOwnedExperimentRequest(row.request,request)) throw new Error('Outcome unknown or refused. Read saved results before trying another experiment.');
            const rows=[...(ownedExperimentResults.get(key) ?? []),row].slice(-64);retain(rows);note(null);
          } catch(error) {note(error.message);} finally {ownedExperimentPending=false;show();document.querySelectorAll('.vm-experiment-form button[type=submit]').forEach(button=>{button.disabled=false;});}
        });
        load.addEventListener('click',async()=>{load.disabled=true;try {const response=await fetch('/api/analysis/vm/experiments',{cache:'no-store',signal:AbortSignal.timeout(5000)});const doc=await response.json();
          if(!response.ok || doc.schema!=='reb-owned-opcode-experiments-v1' || !Array.isArray(doc.records) || doc.records.length>64 || !doc.records.every(isVmOwnedExperimentRecord)) throw new Error('Saved experiment results are unavailable or malformed.');
          const rows=doc.records.filter(r=>r.request.workspace_digest===workspaceDigest && r.request.finding_id===workspace.finding_id && r.request.source_artifact_sha256===workspace.source_artifact_sha256 && r.request.interpreter_artifact_id===workspace.interpreter_artifact_id && candidates.some(c=>c.opcode===r.request.opcode && c.effect.effect_id===r.request.effect_id));retain(rows);note(null);
        }catch(error){note(error.message);}finally{load.disabled=false;show();}});
        form.append(run,load);section.append(form,output);return section;
      }

      function renderVmHostLinks(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.append(textElement('h4', '', 'Host event positions'));
        section.append(textElement('p', '', 'A linked dispatch position does not establish exact request-value provenance.'));
        const report = state.vmHostLinks;
        const bound = report?.workspace_document_digest === state.vmOpcodeWorkspace?.document_digest;
        const row = bound && report.workspaces.find(item => item.interpreter_artifact_id === workspace.interpreter_artifact_id &&
          item.source_artifact_sha256 === workspace.source_artifact_sha256);
        if (state.vmHostLinksStatus === 'unavailable') {
          section.append(textElement('p', 'vm-workspace-empty', 'Host links unavailable. Any matching last valid links are retained.'));
        }
        // An unread report proves nothing either way about the guest position.
        if (!bound && vmHostLinksPending()) {
          section.append(textElement('p', 'vm-workspace-empty', 'Loading host event positions.'));
          return section;
        }
        const view = vmHostLinksView(row || null);
        const banner = document.createElement('p');
        banner.className = view.staticOnly ? 'vm-workspace-notice' : 'vm-workspace-empty';
        if (view.staticOnly) {
          banner.dataset.kind = 'static-only';
          banner.setAttribute('role', 'status');
        }
        banner.textContent = view.headline;
        section.append(banner);
        if (view.countLine) section.append(textElement('p', 'vm-workspace-empty', view.countLine));
        if (row) {
          for (const omission of view.omissionLines) {
            const item = document.createElement('p');
            item.className = 'vm-workspace-empty';
            item.append(textElement('strong', '', omission.reason), document.createTextNode(`: ${omission.detail}`));
            section.append(item);
          }
          appendVmPagedRows(section, row.links, 'host links', link => {
            const item = textElement('details', 'vm-effect-row', '');
            item.append(textElement('summary', '', vmHostLinkLine(link)), textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(link, null, 2)));
            return item;
          });
        }
        return section;
      }

      function renderVmSessionSources(workspace) {
        const section = document.createElement('section'); section.className = 'vm-workspace-card';
        section.setAttribute('aria-label', 'Session sources');
        section.append(textElement('h4', '', 'Session sources'));
        section.append(textElement('p', '', 'Stored artifacts from this native evidence session. Shared session or target is correlation, not loader provenance and not a guest position.'));
        const finding = (state.vmFindings ?? []).find(item => item.findingId === state.selectedVmFindingId);
        const interpreter = vmSourceArtifactForFinding(state.artifacts ?? [], finding, state.vmAnalysisSelection);
        const sessionId = interpreter?.session_id;
        const join = vmSessionSourceJoin({
          artifacts: state.artifacts,
          interpreterArtifactId: workspace.interpreter_artifact_id,
          sessionId
        });
        if (!join.scoped) {
          section.append(textElement('p', 'vm-workspace-empty', 'Interpreter artifact is not in the retained catalog, so same-session JavaScript cannot be listed. /api/artifacts is unchanged.'));
          return section;
        }
        if (join.gapText) {
          const gap = document.createElement('p');
          gap.className = 'vm-workspace-notice';
          gap.dataset.kind = 'static-only';
          gap.setAttribute('role', 'status');
          gap.textContent = join.gapText;
          section.append(gap);
        }
        section.append(textElement('h4', '', 'Stored artifacts'));
        if (join.stored.length === 0) {
          section.append(textElement('p', 'vm-workspace-empty', 'No stored artifact in this session matched the interpreter record.'));
        } else {
          appendVmPagedRows(section, join.stored, 'stored sources', entry => {
            const item = document.createElement('div'); item.className = 'vm-effect-row';
            item.append(textElement('p', 'vm-effect-detail', `${entry.role} · artifact ${entry.artifact_id} · ${entry.kind} · ${entry.capture_origin} · ${entry.url || '(no URL)'}`));
            item.append(textElement('p', 'vm-effect-detail', entry.relation));
            const open = textElement('button', 'secondary-button', 'Open stored artifact'); open.type = 'button';
            open.addEventListener('click', () => { showScreen('sources', open); selectArtifact(entry.artifact_id); });
            item.append(open);
            return item;
          });
        }
        return section;
      }

      function renderNativeWasmObservations(workspace) {
        const panel = document.createElement('section'); panel.className = 'vm-workspace-card';
        panel.append(textElement('h4', '', 'Native Wasm dispatch observations'),
          textElement('p', 'vm-workspace-notice', 'Physical module offsets and selectors are not guest-interpreter PCs or recovered guest opcodes. A direct caller is the live Liftoff function of the same instance when the record walked the stack; a host, other-instance, or non-Liftoff caller is unknown. The parent event id stays unset.'));
        const nativeRow = (row, position) => {
          const item = document.createElement('details'); item.className = 'vm-effect-row';
          const summary = document.createElement('summary');
          summary.append(textElement('span', 'vm-native-row-identity', vmNativeRowIdentityText(row, state.events)), document.createElement('br'),
            textElement('span', 'vm-native-row-position', position));
          item.append(summary, textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(row, null, 2)));
          return item;
        };
        // The backend says when the session left its samples to the recording.
        const recorded = workspace.coverage?.omissions?.find(row => row?.reason === 'sampler-unavailable' &&
          row.detail?.includes('complete recording'))?.detail;
        const rows = Array.isArray(workspace.native_wasm_observations) ? workspace.native_wasm_observations : [];
        appendVmPagedRows(panel, rows, 'native Wasm observations', row => nativeRow(row, vmNativeWasmPositionText(row)));
        if (!rows.length) panel.append(textElement('p', 'vm-selection-empty', recorded ?? 'No native Wasm dispatch observations retained.'));
        const physicalCount = vmNativeAcceptedCount(workspace.native_wasm_observation_count, rows.length);
        if (physicalCount > rows.length) panel.append(textElement('p', 'vm-workspace-notice',
          `${countText(physicalCount - rows.length, 'accepted observation is', 'accepted observations are')} outside the retained window.`));
        const indirectRows = Array.isArray(workspace.native_wasm_indirect_observations) ? workspace.native_wasm_indirect_observations : [];
        panel.append(textElement('h4', '', 'Native call_indirect observations'),
          textElement('p', 'vm-workspace-notice', 'A slot is the dynamic table index of one indirect call and the callee is the table entry it was about to use. Neither is a guest opcode or guest PC.'));
        appendVmPagedRows(panel, indirectRows, 'native call_indirect observations', row => nativeRow(row, vmNativeWasmIndirectPositionText(row)));
        if (!indirectRows.length) panel.append(textElement('p', 'vm-selection-empty', recorded ?? 'No native call_indirect observations retained.'));
        const indirectCount = vmNativeAcceptedCount(workspace.native_wasm_indirect_observation_count, indirectRows.length);
        if (indirectCount > indirectRows.length) panel.append(textElement('p', 'vm-workspace-notice',
          `${indirectCount - indirectRows.length} accepted call_indirect observations are outside the retained window.`));
        const guestRows = Array.isArray(workspace.native_guest_samples) ? workspace.native_guest_samples : [];
        panel.append(textElement('h4', '', 'Native guest state (adapter interpreted)'),
          textElement('p', 'vm-workspace-notice', 'Actual typed local values and memory bytes are retained. Explicit adapters interpret those values; verified-dataflow labels require a reviewed exact module binding. Guest positions on host links require verified guest semantics plus an exact synchronous retained parent.'));
        appendVmPagedRows(panel, guestRows, 'native guest samples', row => nativeRow(row, vmNativeGuestPositionText(row)));
        if (!guestRows.length) panel.append(textElement('p','vm-selection-empty','No native guest samples retained.'));
        const guestCount = vmNativeAcceptedCount(workspace.native_guest_sample_count, guestRows.length);
        if (guestCount > guestRows.length) panel.append(textElement('p', 'vm-workspace-notice',
          `${countText(guestCount - guestRows.length, 'accepted guest sample is', 'accepted guest samples are')} outside the retained window.`));
        if (!physicalCount && !indirectCount && !guestCount) panel.dataset.vmEmpty = 'true';
        return panel;
      }

      const vmObservedStreamLabels = {'native-guest': 'Native guest', 'native-wasm': 'Native br_table',
        'native-wasm-indirect': 'Native call_indirect', 'native-js': 'Native JS dispatch', 'dispatch-sample': 'Native dispatch sample'};
      const vmObservedOmission = reason => /^(?:observed-claim|nested-guest|native-js-)/.test(reason);
      function vmHasRuntimeClaims(workspace) {
        return workspace.observed_claims !== undefined || workspace.nested_guests !== undefined ||
          workspace.js_dispatch_arming !== undefined || workspace.coverage.omissions.some(row => vmObservedOmission(row.reason));
      }
      function vmObservedSiteText(claim) {
        if (claim.site === null) return 'site not recorded, artifact scope';
        if (claim.stream === 'native-js') return `line ${claim.site.line}:${claim.site.column} · anchor byte ${claim.site.anchor_offset}`;
        if (claim.site.line !== null) return `line ${claim.site.line}:${claim.site.column}, sole interpreter candidate`;
        return `f${claim.site.function_index} · byte ${claim.site.byte_offset}`;
      }
      function vmObservedHandlerText(claim) {
        if (claim.handler.kind === 'handler-index') return `handler ${claim.handler.handler_index}`;
        if (claim.handler.kind === 'table-entry') return `function ${claim.handler.callee_function_index}`;
        if (claim.handler.kind === 'switch-case') return `case ${claim.handler.case_value}`;
        if (claim.handler.kind === 'compare-case') return `compared value ${claim.handler.case_value}`;
        if (claim.handler.kind === 'handler-span') return claim.handler.byte_offset === null
          ? 'handler outside this script' : `handler bytes ${claim.handler.byte_offset} + ${claim.handler.byte_size}`;
        return claim.handler.is_default ? `default arm ${claim.handler.arm}` : `arm ${claim.handler.arm}`;
      }
      function vmObservedStaticText(claim) {
        const comparison = claim.static_claim;
        if (claim.stream === 'native-js') {
          if (comparison.state === 'agrees') return `Static claim agrees: recovery at this site names opcode ${comparison.opcode} at byte ${comparison.byte_offset}.`;
          if (comparison.state === 'disagrees') return `Static claim disagrees: recovery names another handler for opcode ${comparison.opcode} at byte ${comparison.byte_offset}. Both are kept.`;
        }
        const javascript = claim.stream === 'dispatch-sample' || claim.stream === 'native-js';
        if (claim.stream === 'native-wasm-indirect') {
          const placed = comparison.handler_index === null ? 'leave this slot empty' : `place function ${comparison.handler_index} in this slot`;
          if (comparison.state === 'agrees') return `Static claim agrees: the element segments ${placed}.`;
          if (comparison.state === 'disagrees') return `Static claim disagrees: the element segments ${placed}, but function ${claim.handler.callee_function_index} ran. The table changed at run time. Both are kept.`;
          if (comparison.state === 'withheld') return `Static claim withheld: table ${claim.handler.table_index} is filled at run time, so its element segments make no claim for slot ${comparison.opcode}.`;
          return 'No static claim: no element segment fills this slot.';
        }
        if (comparison.state === 'agrees') return javascript
          ? `Static claim agrees: recovery names handler ${comparison.handler_index ?? comparison.opcode} for opcode ${comparison.opcode}.`
          : `Static claim agrees: this arm is labeled selector ${comparison.opcode}.`;
        if (comparison.state === 'disagrees') return javascript
          ? `Static claim disagrees: recovery names handler ${comparison.handler_index ?? comparison.opcode} for opcode ${comparison.opcode}. Both are kept.`
          : `Static claim disagrees: this arm is labeled opcode ${comparison.opcode}, but guest opcode ${claim.opcode} ran here. Both are kept.`;
        if (comparison.state === 'withheld') return `Static claim withheld: recovery found opcode ${comparison.opcode}, but no interpreter-candidate site ties it to a table or switch.`;
        return 'No static claim: only runtime evidence names this handler.';
      }
      function vmObservedEventsText(events, total) {
        const listed = events.map(event => `process ${event.process_id} seq ${event.sequence_number}`).join(', ');
        return `Events ${listed}${total > events.length ? `, and ${countText(total - events.length, 'more retained row')}` : ''}`;
      }
      // Where the native JavaScript records ran, or null when only documents
      // did: a claim counts the retained rows of every realm together.
      function vmNativeJsRealmText(workspace) {
        const contexts = workspace.native_js_contexts ?? [];
        const workers = contexts.filter(entry => entry.realm !== 'document');
        if (!workers.length) return null;
        const count = entry => `${entry.accepted_count}${entry.retained_count === entry.accepted_count ? '' : ` (${entry.retained_count} kept)`}`;
        const documents = contexts.filter(entry => entry.realm === 'document');
        const named = workers.slice(0, 8).map(entry => `${count(entry)} in ${entry.realm.replaceAll('-', ' ')} ${entry.context_id}${
          entry.owner_context_id ? ` created by ${entry.owner_context_id}` : ''}`);
        return `Of ${vmCountText(workspace.native_js_observation_count, 'dispatch record')}, ${
          documents.length ? documents.map(count).join(' and ') : 0} ran in documents, ${named.join(', ')}${
          workers.length > 8 ? ` and more in ${countText(workers.length - 8, 'other worker')}` : ''}. Claims count the kept ones together.`;
      }
      function vmGuestBufferText(side) {
        return `memory ${side.memory_index} at ${side.memory_base}, ${countText(side.memory_length, 'byte')}, snapshot ${side.bytecode_artifact_id}`;
      }

      function renderVmRuntimeClaims(workspace) {
        const panel = document.createElement('section'); panel.className = 'vm-workspace-card';
        panel.append(textElement('h4', '', 'Observed dispatch claims'),
          textElement('p', 'vm-workspace-notice', 'Runtime claims from retained native rows at interpreter-candidate sites. They sit beside the static handler list and never replace it. Each claim names its supporting events and how it compares with the static claim.'));
        const realms = vmNativeJsRealmText(workspace);
        if (realms) panel.append(textElement('p', 'vm-workspace-notice', realms));
        const claims = workspace.observed_claims ?? [];
        appendVmPagedRows(panel, claims, 'observed claims', claim => {
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          row.dataset.staticClaim = claim.static_claim.state;
          const summary = document.createElement('summary');
          const opcode = claim.opcode === null ? 'guest opcode not observed' : `opcode ${claim.opcode}`;
          const selector = claim.selector === null ? '' : `${claim.handler.kind === 'table-entry' ? 'slot' : 'selector'} ${claim.selector} to `;
          summary.append(textElement('span', 'vm-native-row-identity', `${vmObservedStreamLabels[claim.stream]} · ${vmObservedSiteText(claim)}`), document.createElement('br'),
            textElement('span', 'vm-native-row-position', `${opcode} · ${selector}${vmObservedHandlerText(claim)} · ${vmCountText(claim.sample_count, 'sample')}`));
          row.append(summary, textElement('p', 'vm-effect-detail vm-observed-static', vmObservedStaticText(claim)));
          if (claim.stream === 'native-js' && vmNativeJsShapes[vmNativeJsClaimSite(workspace, claim)?.instruction] === 'indexed-read') {
            row.append(textElement('p', 'vm-effect-detail', 'Observed where the handler is read from its table. The read picked this handler; the record does not show the call that follows.'));
          }
          row.append(
            textElement('p', 'vm-effect-detail', vmObservedEventsText(claim.events, claim.sample_count)),
            textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(claim, null, 2)));
          return row;
        });
        if (!claims.length) panel.append(textElement('p', 'vm-selection-empty', 'No observed claims. Retained native rows at an interpreter-candidate site would appear here.'));
        for (const omission of workspace.coverage.omissions.filter(row => vmObservedOmission(row.reason))) {
          panel.append(textElement('p', 'vm-workspace-notice', `${omission.reason}: ${omission.detail}`));
        }
        if (workspace.runtime === 'javascript') {
          if (workspace.js_dispatch_arming) renderVmJsDispatchArming(workspace.js_dispatch_arming, panel);
          return renderVmJavaScriptNestedGuests(workspace, panel);
        }
        if (workspace.runtime !== 'webassembly') return panel;
        panel.append(textElement('h4', '', 'Nested guests'),
          textElement('p', 'vm-workspace-notice', 'An inner interpreter is a guest activation that names a parent invocation, runs at another interpreter-candidate site and reads another guest buffer. Its outer handler is the parent dispatch its invocation names exactly, or for older evidence the parent dispatch retained last before it began.'));
        const nested = workspace.nested_guests ?? [];
        appendVmPagedRows(panel, nested, 'nested guests', guest => {
          const {outer, inner} = guest;
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const summary = document.createElement('summary');
          const arm = outer.is_default ? `default arm ${outer.selected_arm}` : `arm ${outer.selected_arm}`;
          summary.append(textElement('span', 'vm-native-row-identity', `Inner f${inner.function_index} · byte ${inner.module_byte_offset} · invocation ${inner.invocation_id}`), document.createElement('br'),
            textElement('span', 'vm-native-row-position', `Driven by outer f${outer.function_index} · byte ${outer.module_byte_offset} · opcode ${outer.opcode}, selector ${outer.selector} to ${arm}`));
          const opcodes = inner.observed_opcodes.map(entry => `${entry.opcode} (${vmCountText(entry.sample_count, 'sample')})`).join(', ');
          const omitted = inner.omitted_opcode_count ? `, and ${countText(inner.omitted_opcode_count, 'more opcode')}` : '';
          const basis = outer.basis === 'exact-parent-dispatch'
            ? 'The inner invocation names this outer dispatch: it was the outer activation\'s current dispatch on the native stack when the inner one began.'
            : outer.basis === 'contiguous-sequence'
              ? 'Every renderer event between the outer dispatch and the inner invocation is retained, so no other outer dispatch ran in between.'
              : 'Events between the outer dispatch and the inner invocation are missing or include a gap, so this is the nearest retained outer dispatch, not proof of the exact one.';
          row.append(summary,
            textElement('p', 'vm-effect-detail', `Inner guest opcodes: ${opcodes || 'none'}${omitted} · ${vmCountText(inner.sample_count, 'retained sample')}`),
            textElement('p', 'vm-effect-detail', `Inner buffer ${vmGuestBufferText(inner)}. Outer buffer ${vmGuestBufferText(outer)}.`),
            textElement('p', 'vm-effect-detail', `Outer dispatch process ${outer.dispatch_event.process_id} seq ${outer.dispatch_event.sequence_number}, invocation ${outer.invocation_id}. ${basis}`),
            textElement('p', 'vm-effect-detail', vmObservedEventsText(inner.events, inner.sample_count)),
            textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(guest, null, 2)));
          return row;
        });
        if (!nested.length) panel.append(textElement('p', 'vm-selection-empty', 'No nested guest retained. An inner interpreter is linked only when it runs at another configured adapter site than its parent; an activation reentering its parent\'s site names that parent but is not a nested guest.'));
        return panel;
      }

      // The native-js-dispatch-sites-v1 file text is shown inert, to save
      // and pass with REB_NATIVE_JS_DISPATCH_SITES; nothing here arms a probe.
      function renderVmJsDispatchArming(arming, panel) {
        panel.append(textElement('h4', '', 'Native probe sites'),
          textElement('p', 'vm-workspace-notice', `${vmCountText(arming.sites.length, 'interpreter-candidate anchor')} can be armed for the native JavaScript dispatch probe (at most 256). A self call takes one for every read that can supply its next handler.${arming.file === null ? '' : ' To arm them, save the text below as a file and start a session with REB_NATIVE_JS_DISPATCH_SITES set to its path. Showing it here arms nothing.'}`));
        for (const site of arming.sites) {
          panel.append(textElement('p', 'vm-effect-detail', `${site.shape} · byte ${site.byte_offset} · UTF-16 anchor ${site.anchor_offset}`));
        }
        if (arming.file !== null) panel.append(textElement('pre', 'vm-effect-detail vm-evidence-audit', arming.file));
        for (const row of arming.refused) {
          panel.append(textElement('p', 'vm-effect-detail', `Not armed: ${row.instruction} at byte ${row.byte_offset} (${row.reason})`));
          if (row.site) {
            panel.append(textElement('p', 'vm-effect-detail', arming.file === null ? 'This may be an ordinary loop over data. If it is an interpreter, save this as the site file:'
              : 'This may be an ordinary loop over data. If it is an interpreter, add this entry to the sites of the file above:'),
              textElement('pre', 'vm-effect-detail vm-evidence-audit', vmCanonicalJson({sites: [row.site], version: 1})));
          }
        }
        if (arming.omitted_refused_count) panel.append(textElement('p', 'vm-workspace-notice', `${countText(arming.omitted_refused_count, 'more refused site was', 'more refused sites were')} not listed by the earlier detector that produced this document.`));
      }

      function renderVmJavaScriptNestedGuests(workspace, panel) {
        panel.append(textElement('h4', '', 'Nested guests'),
          textElement('p', 'vm-workspace-notice', 'An inner interpreter is a native JavaScript activation whose first dispatch named a parent activation that had already dispatched at another interpreter-candidate site. The parent is a call-stack relation, not proof of which outer handler ran it.'));
        const nested = workspace.nested_guests ?? [];
        appendVmPagedRows(panel, nested, 'nested guests', guest => {
          const {outer, inner} = guest;
          const row = document.createElement('details'); row.className = 'vm-effect-row';
          const summary = document.createElement('summary');
          const selector = outer.selector === null ? `${outer.selector_kind} selector` : `selector ${outer.selector}`;
          summary.append(textElement('span', 'vm-native-row-identity', `Inner line ${inner.site.line}:${inner.site.column} · activation ${inner.activation_id}`), document.createElement('br'),
            textElement('span', 'vm-native-row-position', `Driven by outer line ${outer.site.line}:${outer.site.column} · activation ${outer.activation_id}, ${selector}`));
          const opcodes = inner.observed_opcodes.map(entry => `${entry.opcode} (${vmCountText(entry.sample_count, 'sample')})`).join(', ');
          const omitted = inner.omitted_opcode_count ? `, and ${countText(inner.omitted_opcode_count, 'more opcode')}` : '';
          const basis = outer.basis === 'contiguous-sequence'
            ? 'Every renderer event between the outer dispatch and the inner activation is retained, so no other outer dispatch ran in between.'
            : 'Events between the outer dispatch and the inner activation are missing or include a gap, so this is the nearest retained outer dispatch, not proof of the exact one.';
          row.append(summary,
            textElement('p', 'vm-effect-detail', `Inner opcodes: ${opcodes || 'none'}${omitted} · ${vmCountText(inner.sample_count, 'retained sample')}`),
            textElement('p', 'vm-effect-detail', `Outer dispatch process ${outer.dispatch_event.process_id} seq ${outer.dispatch_event.sequence_number}. ${basis}`),
            textElement('p', 'vm-effect-detail', vmObservedEventsText(inner.events, inner.sample_count)),
            textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(guest, null, 2)));
          return row;
        });
        if (!nested.length) panel.append(textElement('p', 'vm-selection-empty', 'No nested guest retained. An activation needs a parent that dispatched first at another interpreter-candidate site.'));
        return panel;
      }

      // An instance without samples whose bytes ran as another artifact: names
      // the best-sampled ones and opens them. They come first among the copies of
      // the finding.
      function vmSiblingSampleNotice(workspace) {
        if (!workspace || vmRuntimeSamples(workspace).total > 0 ||
            workspace.coverage?.omissions?.some(row => row?.reason === 'caller-samples-unverified')) return null;
        const siblings = vmSampledSiblings(state.vmOpcodeWorkspace, workspace), named = siblings.slice(0, 3);
        if (!named.length) return null;
        const notice = document.createElement('div');
        notice.className = 'vm-workspace-notice vm-sibling-samples';
        notice.dataset.kind = 'static-only';
        notice.setAttribute('role', 'status');
        const more = siblings.length > named.length ? `, and ${siblings.length - named.length} more` : '';
        notice.append(textElement('span', '', 'No runtime samples were retained for this artifact. The same bytes have samples as ' +
          `${named.map(item => `artifact ${item.artifactId} (${item.samples.text})`).join(', ')}${more}.`));
        for (const {artifactId} of named) {
          const finding = state.vmFindings.find(item => item.sourceArtifactId === artifactId && vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, item));
          if (!finding) continue;
          const open = textElement('button', 'secondary-button', `Show artifact ${artifactId}`); open.type = 'button';
          open.addEventListener('click', () => selectVmFinding(finding.findingId));
          notice.append(open);
        }
        return notice;
      }

      function renderVmOpcodeWorkspace(selected) {
        const workspace = vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected);
        const container = document.createElement('section'); container.className = 'vm-workspace';
        container.setAttribute('aria-label', 'Opcode workspace');
        const notice = vmWorkspaceNotice(workspace);
        if (notice) container.append(notice);
        const siblingNotice = vmSiblingSampleNotice(workspace);
        const staticSampleText = siblingNotice ? null : vmStaticSampleNoticeText(workspace);
        if (siblingNotice) container.append(siblingNotice);
        if (staticSampleText) {
          const staticNotice = document.createElement('div');
          staticNotice.className = 'vm-workspace-notice';
          staticNotice.dataset.kind = 'static-only';
          staticNotice.setAttribute('role', 'status');
          staticNotice.textContent = staticSampleText;
          container.append(staticNotice);
        }
        if (!workspace) return container;
        const head = document.createElement('div'); head.className = 'vm-workspace-title';
        head.append(
          textElement('div', '', 'Opcode workspace'),
          textElement('span', '', `${workspace.runtime === 'webassembly' ? 'WebAssembly · ' : ''}${vmModelLabel(workspace)} · interpreter artifact ${workspace.interpreter_artifact_id}`)
        );
        const evidence = textElement('p', 'vm-workspace-notice', vmEvidenceClassText(workspace));
        evidence.dataset.kind = workspace.evidence_class || 'unclassified';
        const machine = workspace.machine_state;
        const machineText = !machine ? '' : [
          machine.stack_observed === true ? 'stack observed in effects' : '',
          machine.register_count === null ? '' : `${countText(machine.register_count, 'register')} named by effects`
        ].filter(Boolean).join(' · ');
        const body = document.createElement('div'); body.className = 'vm-workbench-body';
        body.id = 'vm-analysis-handlers';
        const selectedInspector = document.createElement('aside'); selectedInspector.className = 'vm-selection-inspector';
        selectedInspector.setAttribute('aria-label', 'Selected handler');
        const updateSelection = key => {
          const row = vmOpcodeRows(workspace).find(item => item.key === key);
          const heading = document.createElement('div'); heading.className = 'vm-pane-label vm-selection-head';
          const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
          const identity = row ? names?.identityFor('handler', row, workspace) ?? null : null;
          const rename = textElement('button', 'secondary-button', 'Rename'); rename.type = 'button'; rename.id = 'vm-handler-rename';
          rename.setAttribute('aria-keyshortcuts', 'F2');
          rename.disabled = !identity;
          rename.title = identity ? 'Rename this handler (F2)' : row ? 'This handler has no exact retained program identity to name.' : 'Select a handler to name it.';
          heading.append(textElement('span', '', 'Selected handler'), rename);
          const editorHost = document.createElement('div'); editorHost.className = 'evidence-name-host'; editorHost.id = 'vm-handler-name-host';
          if (!row) { selectedInspector.replaceChildren(heading, editorHost, textElement('p', 'vm-selection-empty', 'Select a retained handler to inspect its evidence.')); return; }
          const title = document.createElement('h3');
          const researcherName = identity ? names.nameOf(identity) : null;
          if (researcherName) title.append(textElement('span', 'researcher-name', researcherName), document.createTextNode(' '));
          title.append(textElement('span', 'vm-selection-raw', row.label));
          const fields = document.createElement('div'); fields.className = 'vm-selection-fields';
          for (const [label, value] of [['Opcode', row.opcode], ['Source byte range', row.source], ['Evidence', row.state], ['Samples', String(row.samples)], ['Operand width', row.operandWidth ? `${countText(row.operandWidth, 'byte')} (characterized)` : 'unknown']]) {
            fields.append(textElement('span', '', label), textElement('strong', '', value));
          }
          const observations = document.createElement('div'); observations.className = 'vm-selection-observations';
          observations.append(textElement('h4', '', 'Retained positions'));
          appendVmPagedRows(observations, row.retainedSamples, 'retained samples', sample => {
            const item = document.createElement('details'); item.className = 'vm-effect-row';
            const position = vmNativeIsGuestRow(sample) ? vmNativeGuestPositionText(sample) : sample.module_byte_offset !== undefined ? vmNativeWasmPositionText(sample) : `${sample.provenance ? 'Caller-reported ' : ''}PC ${sample.instruction_pointer} (${sample.instruction_pointer_units}) · handler ${sample.handler_index} · bytecode ${sample.bytecode_artifact_id}`;
            item.append(textElement('summary', '', sample.module_byte_offset !== undefined ? `${vmNativeRowIdentityText(sample, state.events)} · ${position}` : position), textElement('pre', 'vm-effect-detail vm-evidence-audit', JSON.stringify(sample, null, 2)));
            return item;
          });
          if (!row.retainedSamples.length) observations.append(textElement('p', 'vm-selection-empty', 'No retained PC or guest-byte position.'));
          if (row.samples > row.retainedSamples.length) observations.append(textElement('p', 'vm-workspace-notice', `${countText(row.samples - row.retainedSamples.length, 'accepted sample is', 'accepted samples are')} not retained. Missing positions remain unknown.`));
          const notes = document.createElement('div'); notes.className = 'vm-selection-notes';
          notes.append(textElement('h4', '', 'Evidence notes'), textElement('p', '', row.notes));
          selectedInspector.replaceChildren(heading, editorHost, title, fields, observations, notes);
        };
        // Names change without a new workspace; redraw only this inspector.
        selectedInspector.addEventListener('evidence-names-changed', () => updateSelection(state.selectedVmHandlerKey));
        const handlers = renderVmHandlers(workspace, updateSelection); handlers.classList.add('vm-workbench-listing');
        updateSelection(state.selectedVmHandlerKey);
        const inspector = document.createElement('section'); inspector.className = 'vm-workbench-inspector';
        inspector.setAttribute('aria-label', 'Finding analysis tools');
        const navigation = document.createElement('nav'); navigation.className = 'vm-workbench-tabs';
        navigation.setAttribute('aria-label', 'Finding analysis panels');
        const panels = document.createElement('div'); panels.className = 'vm-workbench-panels';
        const definitions = [
          ['effects', 'Effects', renderVmEffects],
          ...(workspace.runtime === 'webassembly' ? [['dispatch', 'Dispatch sites', renderVmDispatchSites], ['tables', 'Handler tables', renderVmHandlerTables], ['native-wasm', 'Native observations', renderNativeWasmObservations]]
            : workspace.dispatch_classification ? [['dispatch', 'Dispatch sites', renderVmDispatchStructure]] : []),
          ...(vmHasRuntimeClaims(workspace) ? [['runtime', 'Runtime claims', renderVmRuntimeClaims]] : []),
          ['bytecode', 'Bytes', renderVmBytecode],
          ['reachability', 'Reachability', renderVmReachability],
          ['coverage', 'Coverage', renderVmWorkspaceCoverage],
          ['unknowns', 'Unknowns', renderVmWorkspaceUnknowns],
          ['experiment', 'Experiment', renderVmOwnedExperiment],
          ['host-links', 'Host links', renderVmHostLinks],
          ['sources', 'Sources', renderVmSessionSources]
        ];
        const rendered = definitions.map(([key, label, renderPanel]) => {
          const panel = renderPanel(workspace); panel.dataset.vmPanelContent = key;
          return {key, label, panel, empty: panel.dataset.vmEmpty === 'true'};
        });
        // The panel the researcher chose stays. Until then the dock opens on the
        // first one that holds something for this finding.
        const active = (rendered.find(entry => entry.key === state.vmWorkspacePanel) ?? rendered.find(entry => !entry.empty) ?? rendered[0]).key;
        const entries = rendered.map(({key, label, panel, empty}) => {
          const button = textElement('button', 'secondary-button', label); button.type = 'button';
          button.dataset.vmPanel = key;
          button.setAttribute('aria-pressed', String(key === active));
          if (empty) { button.dataset.empty = 'true'; button.title = 'Nothing here for this finding'; }
          panel.hidden = key !== active;
          button.addEventListener('click', () => {
            state.vmWorkspacePanel = key;
            entries.forEach(entry => { entry.panel.hidden = entry.key !== key; entry.button.setAttribute('aria-pressed', String(entry.key === key)); });
          });
          navigation.append(button); panels.append(panel);
          return {key, button, panel};
        });
        inspector.append(navigation, panels);
        body.append(handlers, selectedInspector);
        container.append(head, evidence);
        if (machineText) container.append(textElement('p', 'vm-effect-detail', machineText));
        container.append(body, inspector);
        return container;
      }

      function vmWorkspaceCommand(action, invoke = false) {
        const active = document.querySelector('.vm-workspace-switch [aria-pressed="true"]');
        const root = document.getElementById(active?.getAttribute('aria-controls') || 'vm-findings-workspace');
        if (!root) return false;
        if (root.id === 'vm-findings-workspace') {
          const label = action === 'search' ? 'Filter retained handlers' : action === 'next' ? 'Next handler' : 'Previous handler';
          const target = root.querySelector(`[aria-label="${label}"]`);
          if (!target || target.disabled) return false;
          if (invoke) {
            setVmAnalysisExpanded(true);
            if (action === 'search') target.focus(); else target.click();
          }
          return true;
        }
        const capabilities = {search: false, previous: false, next: false};
        root.dispatchEvent(new CustomEvent('vm-workspace-query', {detail: capabilities}));
        if (!capabilities[action]) return false;
        if (invoke) root.dispatchEvent(new CustomEvent(`vm-workspace-${action}`));
        return true;
      }

      function setVmAnalysisExpanded(expanded) {
        document.querySelector('#vm-analysis-toggle').setAttribute('aria-expanded', String(expanded));
        document.querySelector('#vm-findings-workspace > .vm-grid').scrollTop = 0;
        // Reopen the compact navigator on complete rows. A prior selection can
        // leave its nested scroller partway through the first finding.
        if (expanded) document.querySelector('#vm-list').scrollTop = 0;
      }

      function revealVmHandler(handler) {
        setVmAnalysisExpanded(true);
        handler.scrollIntoView({block: 'nearest'});
        if (window.matchMedia('(max-width: 900px), (max-height: 650px)').matches) {
          const grid = document.querySelector('#vm-findings-workspace > .vm-grid');
          const detail = document.querySelector('#vm-detail');
          // Native navigation can reveal the row while leaving a thin tree
          // fragment above the evidence. Start at the complete detail pane.
          grid.scrollTop += Math.max(0, detail.getBoundingClientRect().top - grid.getBoundingClientRect().top);
        }
      }

      function updateVmNavigationMenus() {
        const menuBar = document.querySelector('.vm-menu-bar');
        if (!menuBar) return;
        menuBar.querySelectorAll('[data-vm-command^="vm-handler-"]').forEach(button => {
          const action = button.dataset.vmCommand === 'vm-handler-filter' ? 'search' : button.dataset.vmCommand === 'vm-handler-next' ? 'next' : 'previous';
          button.disabled = !vmWorkspaceCommand(action);
        });
      }

      function renderVmOpcodeWorkspaceInPlace(selected) {
        const host = [...elements.vmDetail.querySelectorAll('.vm-workspace-host')][0]
          ?? (() => {
            const node = document.createElement('div');
            node.className = 'vm-workspace-host';
            elements.vmDetail.append(node);
            return node;
          })();
        host.replaceChildren(...(selected ? [renderVmOpcodeWorkspace(selected)] : []));
        fitVmEvidence(selected);
        updateVmNavigationMenus();
        const symbols = document.querySelector('#vm-symbol-list');
        if (symbols) {
          const workspace = selected && vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected);
          const rows = workspace ? vmOpcodeRows(workspace) : [];
          // An empty tree leaves its half of the column to the findings.
          const tree = document.querySelector('#vm-analysis-tree');
          if (tree) tree.dataset.handlers = rows.length ? 'some' : 'none';
          symbols.replaceChildren();
          const names = globalThis.RebEvidenceNames?.controller?.() ?? null;
          for (const row of rows) {
            const button = textElement('button', 'vm-symbol-row', ''); button.type = 'button';
            const researcherName = names?.nameFor('handler', row, workspace) ?? null;
            if (researcherName) button.append(textElement('span', 'researcher-name', researcherName), document.createTextNode(' '));
            button.append(textElement('span', 'vm-symbol-raw', row.label));
            button.dataset.vmSymbolKey = row.key;
            button.setAttribute('aria-pressed', String(row.key === state.selectedVmHandlerKey));
            button.title = `${researcherName ? `${researcherName} (researcher name) · ` : ''}${row.label} · opcode ${row.opcode} · source ${row.source}`;
            button.addEventListener('click', () => {
              const target = [...host.querySelectorAll('.vm-handler-row')].find(item => item.dataset.handlerKey === row.key);
              if (!target) return;
              const filter = host.querySelector('input[aria-label="Filter retained handlers"]');
              if (filter && target.hidden) { filter.value = ''; filter.dispatchEvent(new Event('input')); }
              target.click(); revealVmHandler(target);
            });
            symbols.append(button);
          }
          // Without a workspace the tree says what the workspace notice says, so
          // it never reports a finding as handler-free while loading or failed.
          const status = state.vmOpcodeWorkspaceStatus;
          symbols.setAttribute('aria-busy', String(!workspace && status === 'loading'));
          if (!rows.length) symbols.append(textElement('p', '', workspace || status === 'ready'
            ? 'No retained handler symbols for this finding.'
            : status === 'loading' ? 'Loading retained handlers.'
            : status === 'malformed' ? 'Handler symbols are unavailable: the opcode workspace was rejected.'
            : 'Handler symbols are unavailable: the opcode workspace is unavailable.'));
        }
      }

      // Without handlers to show, the evidence is what there is: it opens and
      // takes the room the workspace would have had. A researcher's own opening
      // or closing stays for the finding.
      function fitVmEvidence(selected) {
        const evidence = [...elements.vmDetail.querySelectorAll('.vm-finding-provenance')][0];
        if (!evidence) return;
        const alone = Boolean(selected?.analysis) && state.vmOpcodeWorkspaceStatus !== 'loading' &&
          !vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected);
        evidence.dataset.alone = String(alone);
        if (evidence.dataset.chosen !== 'true') evidence.open = alone;
      }

      function renderVmDetail() {
        const selected = state.vmFindings.find(finding => finding.findingId === state.selectedVmFindingId);
        if (!selected) {
          const tree = document.querySelector('#vm-analysis-tree');
          if (tree) tree.dataset.handlers = 'none';
          const symbols = document.querySelector('#vm-symbol-list');
          symbols?.replaceChildren(textElement('p', '', vmAnalysisPending() || !state.vmFindings.length ? 'Handlers appear with the findings.'
            : 'Select a finding to browse its retained handlers.'));
          symbols?.setAttribute('aria-busy', String(vmAnalysisPending()));
          const {weak} = vmFindingGroups(state.vmFindings, state.vmOpcodeWorkspace);
          elements.vmDetail.replaceChildren(weak.length ? vmOnlyWeakNotice(weak) : textElement('div', 'vm-empty', vmNoFindingText()));
          return;
        }
        if (selected.analysis) {
          const result = selected.analysis;
          const summary = document.createElement('div'); summary.className = 'vm-summary';
          [
            ['VM score', result.vm_score],
            ['anti-bot relevance', result.anti_bot_score],
            ['signal families', result.evidence_families?.length ?? 0],
            ['coverage', result.status ?? 'complete']
          ].forEach(([label, value]) => {
            const metric = document.createElement('div'); metric.className = 'vm-metric';
            metric.append(textElement('span', '', label), textElement('strong', '', value));
            summary.append(metric);
          });
          const card = document.createElement('article'); card.className = 'vm-detail-card';
          const head = document.createElement('header'); head.className = 'vm-detail-head';
          const title = document.createElement('div');
          const samples = vmRuntimeSamples(vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected)).text;
          const strength = vmStrengthText(selected, samples);
          title.append(textElement('h2', '', vmFindingNames([selected])(selected).name),
            textElement('p', '', `${selected.hostRuntime} · code analysis · artifact ${selected.sourceArtifactId}`));
          const actions = document.createElement('div'); actions.className = 'vm-detail-actions';
          actions.append(textElement('span', 'vm-confidence', strength));
          const copyPicker = vmCopyPicker(selected);
          if (copyPicker) actions.append(copyPicker);
          const sourceArtifact = vmSourceArtifactForFinding(state.artifacts, selected, state.vmAnalysisSelection);
          if (sourceArtifact) {
            const openSource = textElement('button', 'secondary-button', 'Open in Sources'); openSource.type = 'button';
            const identity = state.vmAnalysisSelection ? {type: 'captured-artifact', session: sourceArtifact.session_id,
              artifact: sourceArtifact.artifact_id, sha256: sourceArtifact.sha256, bytes: sourceArtifact.byte_size} : null;
            openSource.addEventListener('click', () => {
              showScreen('sources', openSource);
              selectArtifact(sourceArtifact.artifact_id, null, {identity});
            });
            actions.append(openSource);
          }
          head.append(title, actions);
          const fields = document.createElement('div'); fields.className = 'vm-fields';
          fields.append(
            vmField('tier', selected.confidence),
            vmField('source artifact', selected.sourceArtifactId),
            vmField('frame context (correlation only)', vmRuntimeContextText(result)),
            vmField('exact response-body links', result.exact_request_links?.map(link =>
              `${link.request_id} · session ${link.root_event.session_id} · process ${link.root_event.process_id} · root ${link.root_event.sequence_number} → response ${link.response_event.sequence_number} → capture ${link.capture_event.sequence_number}`).join('; ') || 'unlinked'),
            vmField('evidence families', result.evidence_families?.join(', ') || 'none'),
            vmField('bytecode snapshot', result.bytecode_snapshot?.snapshot_hex || result.bytecode_snapshot?.unavailable_reason || 'not applicable'),
            vmField('edge semantics', 'observed · inferred · correlated · unknown')
          );
          const evidence = document.createElement('div'); evidence.className = 'vm-analysis-evidence';
          const observations = [...(result.observations ?? []), ...(result.anti_bot_observations ?? [])];
          if (observations.length === 0) {
            evidence.append(textElement('div', 'vm-analysis-rule', 'Mixed finding uses the evidence from both linked artifacts.'));
          } else {
            observations.forEach(observation => {
              const row = document.createElement('div'); row.className = 'vm-analysis-rule';
              row.append(
                textElement('strong', '', observation.rule_id),
                textElement('span', '', observation.detail),
                textElement('b', '', `+${observation.weight}`)
              );
              evidence.append(row);
            });
          }
          (result.coverage?.residual_unknowns ?? []).forEach(unknown => {
            const row = document.createElement('div'); row.className = 'vm-analysis-rule';
            row.append(textElement('strong', '', 'unknown'), textElement('span', '', unknown), textElement('b', '', '?'));
            evidence.append(row);
          });
          const provenance = document.createElement('details'); provenance.className = 'vm-finding-provenance';
          const opener = textElement('summary', '', 'Detection evidence & provenance');
          opener.addEventListener('click', () => { provenance.dataset.chosen = 'true'; });
          const body = document.createElement('div'); body.className = 'vm-provenance-body'; body.append(evidence, fields);
          provenance.append(opener, body);
          card.append(head);
          if (strength === 'Weak') card.append(textElement('p', 'vm-finding-why', `Weak: ${vmWeakReason(result)}. No runtime samples.`));
          const cut = result.coverage?.omissions?.find(row => row?.reason === 'artifact-cut-short');
          if (cut) card.append(textElement('p', 'vm-finding-why', cut.detail));
          const host = document.createElement('div'); host.className = 'vm-workspace-host';
          elements.vmDetail.replaceChildren(card, summary, host, provenance);
          renderVmOpcodeWorkspaceInPlace(selected);
          return;
        }
        const investigation = state.vmFindings.filter(finding => finding.investigationId === selected.investigationId);
        const coverage = investigation.find(finding => finding.kind === 'coverage');
        const coveragePercent = coverage ? Math.round(coverage.observedCount * 100 / coverage.totalCount) : null;
        const summary = document.createElement('div'); summary.className = 'vm-summary';
        [
          ['investigation findings', investigation.length],
          ['interpreters', investigation.filter(finding => finding.kind === 'interpreter').length],
          ['guest programs', investigation.filter(finding => finding.kind === 'guest program').length],
          ['coverage', coveragePercent === null ? 'unknown' : `${coveragePercent}%`]
        ].forEach(([label, value]) => {
          const metric = document.createElement('div'); metric.className = 'vm-metric';
          metric.append(textElement('span', '', label), textElement('strong', '', value));
          summary.append(metric);
        });

        const card = document.createElement('article'); card.className = 'vm-detail-card';
        const head = document.createElement('header'); head.className = 'vm-detail-head';
        const title = document.createElement('div');
        title.append(textElement('h2', '', selected.label), textElement('p', '', `finding ${selected.findingId} · investigation ${selected.investigationId}`));
        const actions = document.createElement('div'); actions.className = 'vm-detail-actions';
        actions.append(textElement('span', 'vm-confidence', selected.confidence));
        const fields = document.createElement('div'); fields.className = 'vm-fields';
        fields.append(
          vmField('evidence kind', selected.kind),
          vmField('host runtime', selected.hostRuntime),
          vmField('subject', selected.subjectId === '0' ? 'not assigned' : selected.subjectId),
          vmField('related subject', selected.relatedSubjectId === '0' ? 'none' : selected.relatedSubjectId),
          vmField('flags', selected.flags.join(', ') || 'none'),
          vmField('event link', `sequence ${selected.sequenceNumber} · parent ${selected.parentEventId}`),
          vmField('source artifact', selected.sourceArtifactId === '0' ? 'not captured' : selected.sourceArtifactId),
          vmField('source range', selected.flags.includes('source range') ? `${selected.sourceOffset} + ${countText(selected.sourceSize, 'byte')}` : 'not captured')
        );
        const sourceArtifact = vmSourceArtifactForFinding(state.artifacts, selected, state.vmAnalysisSelection);
        if (sourceArtifact) {
          const openSource = textElement('button', 'secondary-button', 'Open in Sources');
          openSource.type = 'button';
          openSource.addEventListener('click', () => {
            showScreen('sources', openSource);
            selectArtifact(sourceArtifact.artifact_id);
          });
          actions.append(openSource);
        }
        head.append(title, actions);
        const provenance = document.createElement('details'); provenance.className = 'vm-finding-provenance';
        provenance.append(textElement('summary', '', 'Finding metadata & provenance'), fields);
        card.append(head);
        if (coverage) {
          const coveragePanel = document.createElement('div'); coveragePanel.className = 'vm-coverage';
          const line = document.createElement('div'); line.className = 'vm-coverage-line';
          line.append(textElement('span', '', coverage.label), textElement('strong', '', `${coverage.observedCount} / ${coverage.totalCount}`));
          const bar = document.createElement('div'); bar.className = 'vm-coverage-bar';
          const fill = document.createElement('span'); fill.style.width = `${coveragePercent}%`; bar.append(fill);
          coveragePanel.append(line, bar); provenance.append(coveragePanel);
        }
        elements.vmDetail.replaceChildren(card, summary);
        renderVmOpcodeWorkspaceInPlace(selected);
        elements.vmDetail.append(provenance);
      }

      // Copies with the same bytes, best sampled first, for the selected finding.
      function vmCopyPicker(selected) {
        const copies = vmFindingCopies(state.vmFindings, selected);
        if (copies.length < 2) return null;
        const label = textElement('label', 'vm-copy-picker', 'Copy'); label.title = `The same bytes were loaded ${countText(copies.length, 'time')}`;
        const picker = document.createElement('select'); picker.setAttribute('aria-label', 'Copy with the same bytes');
        copies.forEach((copy, index) => {
          const samples = vmRuntimeSamples(vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, copy)).text;
          const option = textElement('option', '', `${index + 1} of ${copies.length.toLocaleString('en-US')} · artifact ${copy.sourceArtifactId}${samples ? ` · ${samples}` : ''}`);
          option.value = copy.findingId; picker.append(option);
        });
        picker.value = selected.findingId;
        picker.addEventListener('change', () => {
          selectVmFinding(picker.value);
          [...elements.vmDetail.querySelectorAll('.vm-copy-picker')][0]?.children[0].focus();
        });
        label.append(picker);
        return label;
      }
