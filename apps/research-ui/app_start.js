// The end of startup, as steps app.js runs once each, in order: the Console's
// Traffic handoff, the theme, renaming by researcher name, the first render,
// the poll and the VM menus; with the researcher names, their palette entries
// and the views they open. Declarations only: loading it uses nothing that
// app.js or a later script defines.

      const consoleTraffic = new Map();

    function bindConsoleTrafficHandoff() {
      document.querySelector('#console-traffic-back').addEventListener('click', () => setConsoleTrafficView(false));
      document.addEventListener('reb-console-traffic', event => {
        const {session, target, events, dropped} = event.detail;
        if (!/^[1-9][0-9]{0,19}$/.test(session) || !/^[1-9][0-9]{0,19}$/.test(target) || !Array.isArray(events)) return;
        for (const record of events) {
          if (!/^[1-9][0-9]{0,19}$/.test(record.event_id) || record.document_id !== target || typeof record.origin !== 'string' || typeof record.method !== 'string' || !Number.isInteger(record.status) || !Number.isFinite(record.time)) continue;
          consoleTraffic.set(`${session}:${target}:${record.event_id}`, {...record, session});
        }
        if (investigationScreen() === 'traffic') investigationNavigation?.record();
        showScreen('traffic'); setConsoleTrafficView(true);
        document.querySelector('#console-experiment-traffic').dataset.session = session;
        document.querySelector('#console-experiment-traffic').dataset.document = target;
        document.querySelector('#console-traffic-title').textContent = `Console experiment · document ${target}`;
        document.querySelector('#console-traffic-notice').textContent = `Session ${session}. Metadata only; paths, queries, headers and bodies are excluded. “After evaluation request” indicates observation order, not proven causation.${dropped ? ` ${countText(dropped, 'event')} dropped before delivery.` : ''}`;
        const container = document.querySelector('#console-traffic-events'); container.replaceChildren();
        const records = [...consoleTraffic.values()].filter(record => record.session === session && record.document_id === target);
        if (!records.length) container.textContent = 'No completed resources observed in this document since connection. Run a request, then open Experiment activity again.';
        for (const record of records) {
          const row = document.createElement('article'); row.className = 'console-traffic-event';
          const overview = document.createElement('div'); overview.className = 'console-traffic-overview';
          for (const text of [record.method, record.status || `error ${record.network_error}`, record.origin]) { const item = document.createElement('span'); item.textContent = String(text); overview.append(item); }
          const command = document.createElement('button'); command.type = 'button'; command.className = 'native-console-location'; command.textContent = record.after_request_id === '0' ? 'Background activity' : `After evaluation request ${record.after_request_id}`;
          command.disabled = record.after_request_id === '0';
          command.addEventListener('click', () => {
            if (!/^[1-9][0-9]{0,19}$/.test(record.after_request_id)) return;
            // The transcript renders only the rows around its viewport, so it
            // finds the row and scrolls it into view itself.
            const result = globalThis.RebNativeConsole?.reveal(record.after_request_id, session, target);
            if (!result) {investigationNotice('This evaluation belongs to a Console session or document whose output was cleared.', 'stale'); return;}
            result.tabIndex = -1; result.focus({preventScroll: true});
            investigationNotice(`Console session ${session} · document ${target} · evaluation request ${record.after_request_id}${result.dataset.commandNumber ? ` · displayed command #${result.dataset.commandNumber}` : ''}. Observation order is not proof of causation.`);
          });
          overview.append(command);
          const details = document.createElement('details'); const summary = document.createElement('summary'); summary.textContent = `Event #${record.event_id} · resource ${record.resource_id}`;
          const metadata = document.createElement('pre'); metadata.textContent = JSON.stringify(record, null, 2); details.append(summary, metadata); row.append(overview, details); container.append(row);
        }
      });
      document.addEventListener('reb-console-location', event => {
        if (!investigationSourceSearch(event.detail ?? {})) event.detail.unavailable = true;
      });
    }

    // The color theme. In Origin Trace it is the app's appearance setting, which
    // Settings also changes: the app names it before the page draws and again on
    // each change (AppearanceBridge.swift). A browser remembers its own choice.
    function startTheme() {
      const root = document.documentElement;
      const app = globalThis.webkit?.messageHandlers?.appearance;
      const systemDark = globalThis.matchMedia?.('(prefers-color-scheme: dark)');
      let choice = app ? globalThis.rebAppearance : null;
      if (!app) {
        try { choice = localStorage.getItem('reb-theme'); } catch { /* Keep the default theme. */ }
      }
      const apply = () => {
        if (choice === 'system') root.dataset.theme = systemDark?.matches ? 'dark' : 'light';
        else if (choice === 'light' || choice === 'dark') root.dataset.theme = choice;
      };
      document.querySelector('#theme-toggle').addEventListener('click', () => {
        choice = root.dataset.theme === 'light' ? 'dark' : 'light';
        apply();
        if (app) app.postMessage({appearance: choice});
        else try { localStorage.setItem('reb-theme', choice); } catch { /* Private mode may not persist preferences. */ }
      });
      // With System chosen, the page follows macOS as it changes.
      systemDark?.addEventListener?.('change', apply);
      globalThis.RebAppearance = {set(next) { choice = next; apply(); }};
      apply();
    }

      // Researcher names (evidence_names.js). Each kind reuses the exact
      // identity the investigation navigation uses; a name is only ever shown
      // beside the raw evidence and never changes or hides it.
      const vmNameArtifact = workspace => {
        const candidates = state.artifacts.filter(artifact => artifact.artifact_id === workspace?.interpreter_artifact_id);
        return candidates.length === 1 ? candidates[0] : null;
      };

      const sameName = (left, right) => Boolean(left && right) && RebEvidenceNames.keyOf(left) === RebEvidenceNames.keyOf(right);
      // Return focus to the control that started the rename while it remains in
      // the document, otherwise to the surface's Rename button.
      const nameRestore = (invoker, fallback) => () => {
        const target = (invoker?.isConnected && invoker !== document.body && !invoker.disabled ? invoker : null) ?? document.querySelector(fallback);
        // An item of a menu that has closed cannot take focus; the menu's own button can.
        return target?.closest?.('details:not([open])')?.querySelector('summary') ?? target;
      };

      function renderEvidenceNames() {
        renderRequests();
        updateSelectionSummary(state.requests.find(request => request.id === state.selectedRequestId) ?? null);
        renderSourceTree(false);
        renderSourceTabs();
        refreshVmHandlerNames();
        // Wasm function names (wasm_function_names.js) patch their views in place.
        if (typeof RebWasmFunctionNames !== 'undefined') RebWasmFunctionNames.changed();
      }

      // Names change without a new VM workspace. Patch the listing, Symbol Tree
      // and Selected handler in place so filters, scroll and focus survive.
      function refreshVmHandlerNames() {
        const selected = state.vmFindings.find(finding => finding.findingId === state.selectedVmFindingId);
        const workspace = selected && vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected);
        if (!workspace) return;
        const rows = new Map(vmOpcodeRows(workspace).map(row => [row.key, row]));
        const nameOf = row => row ? evidenceNames.nameFor('handler', row, workspace) : null;
        for (const node of elements.vmDetail.querySelectorAll('.vm-handler-row')) {
          const slot = node.querySelector('.vm-handler-label > .researcher-name'), name = nameOf(rows.get(node.dataset.handlerKey));
          if (slot) {slot.textContent = name ?? ''; slot.hidden = !name;}
        }
        for (const button of document.querySelectorAll('#vm-symbol-list [data-vm-symbol-key]')) {
          const row = rows.get(button.dataset.vmSymbolKey), name = nameOf(row);
          if (!row) continue;
          button.replaceChildren(...(name ? [textElement('span', 'researcher-name', name), document.createTextNode(' ')] : []), textElement('span', 'vm-symbol-raw', row.label));
          button.title = `${name ? `${name} (researcher name) · ` : ''}${row.label} · opcode ${row.opcode} · source ${row.source}`;
        }
        const filter = elements.vmDetail.querySelector('input[aria-label="Filter retained handlers"]');
        if (filter?.value) filter.dispatchEvent(new Event('input'));
        elements.vmDetail.querySelector('.vm-selection-inspector')?.dispatchEvent(new CustomEvent('evidence-names-changed'));
      }

      function renameSelectedRequest() {
        const request = state.requests.find(item => item.id === state.selectedRequestId);
        const identity = evidenceNames.identityFor('request', request);
        if (!identity || !state.trafficDetailOpen) return false;
        return evidenceNames.begin({identity, label: `${request.method} ${request.path}`, host: document.querySelector('#request-name-host'),
          restore: nameRestore(document.activeElement, '#request-rename'),
          isCurrent: () => sameName(identity, evidenceNames.identityFor('request', state.requests.find(item => item.id === state.selectedRequestId)))});
      }
      function renameSelectedSource() {
        const source = selectedSource();
        const identity = evidenceNames.identityFor('artifact', source);
        if (!identity) return false;
        return evidenceNames.begin({identity, label: sourceDisplayName(source), host: document.querySelector('#source-name-host'),
          // Tabs are redrawn after a save; return to the selected tab then.
          restore: nameRestore(document.activeElement, document.activeElement?.closest?.('.source-editor-tab') ? '#source-editor-tabs [aria-selected="true"]' : '#source-rename'),
          isCurrent: () => sameName(identity, evidenceNames.identityFor('artifact', selectedSource()))});
      }
      function renameSelectedVmHandler() {
        const selected = state.vmFindings.find(finding => finding.findingId === state.selectedVmFindingId);
        const workspace = selected && vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, selected);
        const row = workspace && vmOpcodeRows(workspace).find(item => item.key === state.selectedVmHandlerKey);
        const identity = row ? evidenceNames.identityFor('handler', row, workspace) : null;
        const host = elements.vmDetail.querySelector('#vm-handler-name-host');
        if (!identity || !host) return false;
        return evidenceNames.begin({identity, label: `${row.label}, opcode ${row.opcode}, source ${row.source}`, host,
          restore: nameRestore(document.activeElement, '#vm-handler-rename'),
          isCurrent: () => host.isConnected && sameName(identity, evidenceNames.identityFor('handler', row, workspace))});
      }

    function bindRenameControls() {
      document.querySelector('#request-rename').addEventListener('click', renameSelectedRequest);
      document.querySelector('#source-rename').addEventListener('click', renameSelectedSource);
      elements.vmDetail.addEventListener('click', event => {if (event.target?.closest?.('#vm-handler-rename')) renameSelectedVmHandler();});
      // F2 renames the focused or selected evidence item, as in a disassembler.
      // Text fields and modal dialogs keep the key.
      document.addEventListener('keydown', event => {
        if (event.key !== 'F2' || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.repeat || event.defaultPrevented) return;
        if (event.target?.closest?.('input, textarea, select, [contenteditable="true"]') || document.querySelector('dialog:modal')) return;
        const screen = investigationScreen(), target = event.target;
        let started = false;
        if (screen === 'traffic') {
          const row = target?.closest?.('.request-row');
          if (row && (row.dataset.requestId !== state.selectedRequestId || !state.trafficDetailOpen)) row.click();
          started = renameSelectedRequest();
        } else if (screen === 'sources') {
          // A focused folder row has nothing to rename; it never falls back to the open file.
          const item = target?.closest?.('.source-tree-row[data-artifact-id], .source-editor-tab');
          if (!item && target?.closest?.('.source-tree-row')) return;
          if (item && item.getAttribute('aria-selected') !== 'true') item.click();
          started = renameSelectedSource();
        } else if (screen === 'vm') {
          const row = target?.closest?.('.vm-handler-row, [data-vm-symbol-key]');
          const key = row?.dataset.handlerKey ?? row?.dataset.vmSymbolKey;
          if (row && key !== state.selectedVmHandlerKey) row.click();
          started = renameSelectedVmHandler();
        }
        if (started) event.preventDefault();
      });
    }

      // Palette entries open the exact retained item through the same selection
      // paths as the UI. Items whose identity is missing or shared are omitted.
      function evidenceNameCatalog() {
        const items = [], seen = new Set();
        const add = (kind, identity, detail, open) => {
          const key = RebEvidenceNames.keyOf(identity);
          if (key && !seen.has(key) && evidenceNames.nameOf(identity)) {seen.add(key); items.push({kind, identity, detail, open});}
        };
        if (evidenceNames.has('captured-request')) for (const request of state.requests) {
          add('Request', evidenceNames.identityFor('request', request), `${request.method} ${request.path}`, () => openNamedRequest(evidenceNames.identityFor('request', request)));
        }
        if (evidenceNames.has('captured-artifact')) for (const source of capturedSources()) {
          add('Source', evidenceNames.identityFor('artifact', source), `${sourceDisplayName(source)} · artifact ${source.artifact_id}`, () => openNamedSource(evidenceNames.identityFor('artifact', source)));
        }
        if (evidenceNames.has('vm-handler')) for (const finding of state.vmFindings) {
          const workspace = vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, finding);
          if (!workspace) continue;
          for (const row of vmOpcodeRows(workspace)) {
            const identity = evidenceNames.identityFor('handler', row, workspace);
            add('VM handler', identity, `${row.label} · opcode ${row.opcode} · source ${row.source} · artifact ${workspace.interpreter_artifact_id}`,
              () => openNamedVmHandler(finding.findingId, identity));
          }
        }
        return items;
      }
      const namedRelation = 'Opened by its researcher name. The name is your interpretation; the evidence is the exact retained record.';
      function openNamedRequest(identity) {
        const matches = state.requests.filter(request => sameName(identity, evidenceNames.identityFor('request', request)));
        if (matches.length !== 1) {investigationNotice('This named request is no longer retained, or its identity is shared. Nothing was substituted.', 'stale'); return false;}
        const navigation = investigationRequestIdentity(matches[0]);
        if (navigation) return openInvestigation({kind: 'request', identity: navigation, relation: namedRelation});
        // Demo rows have no navigation identity; open them as a row click does.
        showScreen('traffic'); selectRequest(matches[0].id); revealTrafficRow(matches[0].id); focusRequestRow(matches[0].id);
        return true;
      }
      function openNamedSource(identity) {
        if (!identity) {investigationNotice('This named source is no longer retained, or its artifact ID is shared. Nothing was substituted.', 'stale'); return false;}
        return openInvestigation({kind: 'artifact', identity: {type: 'captured-artifact', session: identity.session, artifact: identity.artifact,
          sha256: identity.sha256, bytes: identity.bytes}, relation: namedRelation});
      }
      function openNamedVmHandler(findingId, identity) {
        const finding = state.vmFindings.find(item => item.findingId === findingId);
        const workspace = finding && vmOpcodeWorkspaceForFinding(state.vmOpcodeWorkspace, finding);
        const row = workspace && vmOpcodeRows(workspace).find(item => sameName(identity, evidenceNames.identityFor('handler', item, workspace)));
        if (!row) {investigationNotice('This named handler is no longer retained in its exact program. Nothing was substituted.', 'stale'); return false;}
        showScreen('vm');
        if (state.selectedVmFindingId !== findingId) {state.selectedVmFindingId = findingId; renderVmLab();}
        // The Symbol Tree entry is the UI's own path: it clears an excluding
        // filter, selects the row and reveals it. Retiring the screen's pending
        // default focus keeps focus on the handler that was asked for.
        const symbol = [...document.querySelectorAll('#vm-symbol-list [data-vm-symbol-key]')].find(button => button.dataset.vmSymbolKey === row.key);
        if (!symbol) return false;
        investigationBeforeSelection();
        symbol.click();
        return true;
      }

    function renderFirstView() {
      state.trafficIndex = location.protocol === 'file:' || typeof createTrafficIndex !== 'function' ? null
        : createTrafficIndex({onChange: trafficIndexChanged});
      if (typeof mountTrafficColumns === 'function') mountTrafficColumns(document.querySelector('#screen-traffic .request-table'));
      state.trafficOverview = typeof mountTrafficOverview === 'function'
        ? mountTrafficOverview(document.querySelector('#request-overview'), {onRange: range => {
          state.trafficRange = range;
          renderRequests();
        }}) : null;
      renderRequests();
      renderInspector();
      renderEvidence();

      renderSources();
      renderVmLab();
      renderApiCollection();
      renderLocalAnalyst();
      renderTools();
    }

    function startPolling() {
      if (location.protocol === 'file:') {
        useStandalonePreview();
      } else {
        refresh();
        refreshApiCollection();
        refreshLocalAnalyst();
        refreshDecoderEngine();
        // Comments of the modules on screen follow the same list of changes.
        const followComments = names => Promise.resolve(names).then(() => globalThis.RebWasmComments?.sync());
        followComments(evidenceNames.load());

        // The same tick asks whether the names library changed (one stat on
        // the backend while it has not), so names an agent sets appear.
        setInterval(() => { refresh(); followComments(evidenceNames.poll?.()); }, 2000);
      }
    }

      const closeVmMenus = () => vmMenus.forEach(menu => { menu.open = false; });

    function bindVmMenus() {
      vmMenus.forEach(menu => {
        menu.addEventListener('toggle', () => {
          if (menu.open) {
            vmMenus.forEach(other => { if (other !== menu) other.open = false; });
            updateVmNavigationMenus();
          }
        });
        menu.addEventListener('keydown', event => {
          if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); menu.open = false; menu.querySelector('summary').focus(); }
        });
        enableMenuKeyboardNavigation(menu, '.vm-menu-items button');
      });
      document.addEventListener('pointerdown', event => { if (!event.target.closest('.vm-menu')) closeVmMenus(); });
      document.querySelectorAll('[data-vm-command]').forEach(button => {
        button.addEventListener('click', () => {
          const command = button.dataset.vmCommand;
          const summary = button.closest('.vm-menu').querySelector('summary');
          closeVmMenus(); summary.focus();
          if (command === 'vm-return-traffic') { showScreen('traffic'); return; }
          if (command.startsWith('vm-handler-')) {
            vmWorkspaceCommand(command === 'vm-handler-filter' ? 'search' : command === 'vm-handler-next' ? 'next' : 'previous', true);
            return;
          }
          const target = document.getElementById(command);
          if (target) { target.click(); target.focus(); }
        });
      });
    }
