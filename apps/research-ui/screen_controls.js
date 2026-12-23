// Each screen's controls, as steps app.js runs once each at startup, in this
// order: Fingerprinting and its capture actions, the workspace shortcuts,
// Traffic, Sources, API Collection, Analyst and Tools, with the functions those
// controls call. Declarations only: loading it uses nothing that app.js or a
// later script defines.

      // One capture action at a time. The poll re-renders these buttons from
      // state, so the in-flight action is state rather than a disabled button.
      async function performCaptureAction(action) {
        const button = action === 'stop' ? elements.signalStopCapture : elements.signalClearEvents;
        if (state.captureAction || button.disabled) return;
        if (action === 'clear' && !window.confirm(
          'Clear all recorded events, traces, and request signal profiles from this capture session? Canvas artifacts and other saved files will remain on disk, except a complete recording of this session, which is removed with them. This cannot be undone.'
        )) return;
        state.captureAction = action;
        state.captureActionGeneration += 1;
        state.captureActionError = null;
        renderFingerprintActivity();
        // Stop waits up to 5 seconds for the broker. Past this deadline the
        // outcome is unknown, and the next valid poll shows the capture state.
        const deadline = AbortSignal.timeout(15000);
        try {
          const response = await fetch('/api/capture/actions', {
            method: 'POST', cache: 'no-store', signal: deadline,
            headers: {'Content-Type': 'application/json'},
            body: JSON.stringify(action === 'clear' ? {action, confirm: true} : {action})
          });
          const result = await response.json();
          if (!response.ok) throw new Error(result.error || `Capture action failed (${response.status})`);
          state.captureStopped = result.capture_stopped === true;
          if (action === 'clear') {
            state.signalStore = null;
            state.signalPage = 0;
            state.signalKnownKeys = null;
            state.signalNewKeys.clear();
            state.selectedSignalEventKey = null;
            state.signalSelectedKeysByTab.clear();
            state.signalProfile = null;
            state.signalProfileEtag = null;
            state.signalProfileKey = null;
          }
          state.eventEtag = null;
        } catch (error) {
          state.captureActionError = deadline.aborted
            ? `${action === 'stop' ? 'Stop' : 'Clear'} did not answer within 15 seconds; its outcome is unknown. The next refresh shows the current capture state.`
            : error.message;
        } finally {
          state.captureAction = null;
          state.captureActionGeneration += 1;
        }
        renderFingerprintActivity();
        // A poll that overlapped the action is discarded and repeats itself.
        await refresh();
        renderFingerprintActivity();
      }

    function bindFingerprintingControls() {
      elements.signalFilters.forEach(button => button.addEventListener('click', () => {
        state.signalCategoryFilter = button.dataset.signalFilter;
        state.signalPage = 0;
        renderFingerprintActivity();
        elements.signalRows.querySelector('.signal-event-row')?.focus({preventScroll: true});
      }));
      elements.signalLatest.addEventListener('click', () => {
        const visible = fingerprintEventsFromEvents(state.events).filter(event =>
          state.signalTabId === 'all' || signalTabKey(event) === state.signalTabId);
        visible.forEach(event => state.signalNewKeys.delete(signalEventKey(event)));
        state.signalPage = 0;
        renderFingerprintActivity();
        elements.signalRows.scrollTop = 0;
        elements.signalRows.querySelector('.signal-event-row')?.focus({preventScroll: true});
      });
      elements.signalNewer.addEventListener('click', () => showSignalPage(-1));
      elements.signalOlder.addEventListener('click', () => showSignalPage(1));
      elements.signalDetailToggle.addEventListener('click', () => {
        state.signalDetailOpen = !state.signalDetailOpen;
        renderFingerprintActivity();
      });
      elements.signalStopCapture.addEventListener('click', () => performCaptureAction('stop'));
      elements.signalClearEvents.addEventListener('click', () => performCaptureAction('clear'));
      elements.signalViewTabs.forEach(button => button.addEventListener('click', () => {
        state.signalView = button.dataset.signalView;
        renderFingerprintActivity();
      }));
      enableTabKeyboardNavigation('[data-signal-view]');
      elements.signalRows.addEventListener('keydown', event => {
        if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
        const rows = [...elements.signalRows.querySelectorAll('.signal-event-row')];
        if (!rows.length) return;
        event.preventDefault();
        const current = Math.max(0, rows.indexOf(document.activeElement));
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
          : Math.max(0, Math.min(rows.length - 1, current + (event.key === 'ArrowDown' ? 1 : -1)));
        const targetKey = rows[next].dataset.signalEventKey;
        rows[next].click();
        [...elements.signalRows.querySelectorAll('.signal-event-row')]
          .find(row => row.dataset.signalEventKey === targetKey)?.focus({preventScroll: true});
      });
    }

      // What the keyboard is for on each of these screens: the first of these
      // that is shown takes it when a link or a shortcut opens the screen.
      const screenMainControls = {
        vm: ['#vm-list .vm-row[tabindex="0"]', '#vm-list .vm-weak-toggle', '.vm-workspace-switch button[aria-pressed="true"]'],
        backend: ['.backend-map-tabs [aria-selected="true"]'],
        analyst: ['#analyst-tree .analyst-tree-row[tabindex="0"]', '#analyst-new-script'],
        tools: ['#decoder-input', '#jwt-token', '.tools-tab[aria-selected="true"]'],
        evidence: ['#evidence-search']
      };
      const usableControl = node => node.tabIndex >= 0 && !node.disabled && node.getClientRects().length > 0;

      // Puts the keyboard in a screen that a link or a shortcut opened: on
      // Traffic's selected row or its filter, elsewhere on the screen's main
      // control. Sources names none: the code takes the keyboard there when the
      // control that had it went away with its screen, unless the debugger was
      // asked for a record, whose row takes it.
      function focusScreen(screenName, otherwise = () => null) {
        const revision = investigationRevision;
        requestAnimationFrame(() => {
          if (revision !== investigationRevision || investigationScreen() !== screenName) return;
          if (screenName === 'traffic') {
            // A citation already put the keyboard on the list.
            if (elements.requestRows.contains(document.activeElement)) return;
            const id = state.selectedRequestId;
            if (id !== null && state.trafficRenderedView?.positionOf(id) !== null) holdRequestRowFocus(id);
            else elements.requestFilter.focus({ preventScroll: true, focusVisible: true });
            return;
          }
          const code = () => {
            if (screenName !== 'sources' || globalThis.RebDebuggerSidebar?.revealing?.()) return null;
            const held = document.activeElement;
            return !held || held === document.body || held.closest('.screen[hidden]') ? elements.sourceCodeWrap : null;
          };
          const main = () => (screenMainControls[screenName] ?? [])
            .map(selector => document.querySelector(`#screen-${screenName} ${selector}`)).find(node => node && usableControl(node));
          (main() ?? otherwise() ?? code())?.focus({ preventScroll: true, focusVisible: true });
        });
      }

      // A workspace chosen by its shortcut or in the command palette: what a
      // click on its sidebar entry does, with the keyboard in the screen. A
      // screen without a main control starts at its first one, and the screen
      // that is already open keeps the focus it has.
      function openWorkspaceByKeyboard(entry) {
        const name = entry.dataset.screen, screen = document.querySelector(`#screen-${name}`), before = document.activeElement;
        entry.click();
        if (screen.contains(before) && before === document.activeElement) return;
        focusScreen(name, () => [...screen.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex]')].find(usableControl));
      }

      // A menu made of <details>. Down and Up open it from its button and enter
      // it, then move through what can be used now; Home and End go to its ends.
      function enableMenuKeyboardNavigation(menu, itemSelector) {
        menu.addEventListener('keydown', event => {
          if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          if (!menu.open) {
            if (!event.key.startsWith('Arrow')) return;
            menu.open = true;
          }
          event.preventDefault();
          const items = [...menu.querySelectorAll(itemSelector)].filter(usableControl);
          if (!items.length) return;
          const at = items.indexOf(document.activeElement), last = items.length - 1;
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? last
            : event.key === 'ArrowDown' ? (at + 1) % items.length : at <= 0 ? last : at - 1;
          items[next].focus({ focusVisible: true });
        });
      }

      // Escape that nothing closer used closes what is open around the screen:
      // the pane that has the keyboard, else the one it was in last, else the
      // first open one. So it still works after Tab has left the pane. A field
      // outside the pane keeps the key, and keeps the keyboard when a pane it is
      // not in closes. On the window, so every handler on the page comes first.
      function bindPaneEscape() {
        const history = document.querySelector('#investigation-navigation details');
        const panes = [
          {root: history, shown: () => history.open && history.getClientRects().length > 0, close() { history.open = false; history.querySelector('summary').focus(); }},
          ...[['#agent-dock', '#agent-close'], ['#xrefs-dock', '#xrefs-close'], ['#native-console-panel', '#native-console-close']].map(([root, close]) =>
            ({root: document.querySelector(root), shown() { return !this.root.hidden; }, close: () => document.querySelector(close).click()}))
        ];
        let last = null;
        document.addEventListener('focusin', event => { last = panes.find(pane => pane.root.contains(event.target)) ?? last; });
        window.addEventListener('keydown', event => {
          if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.repeat || document.querySelector('dialog:modal')) return;
          const held = document.activeElement, open = panes.filter(pane => pane.shown());
          const inside = open.find(pane => pane.root.contains(held));
          if (!inside && held?.matches?.('input, textarea, select, [contenteditable="true"]')) return;
          const pane = inside ?? (open.includes(last) ? last : open[0]);
          if (!pane) return;
          event.preventDefault();
          pane.close();
          if (!inside && held && held !== document.body) held.focus({ preventScroll: true, focusVisible: true });
        });
      }

    function bindWorkspaceShortcuts() {
      // Cmd/Ctrl + 1-9 opens the sidebar workspace at that position and moves
      // the keyboard into it. Digits follow the visible order, so the hints
      // stay true.
      // Physical digit keys keep the shortcut stable across keyboard layouts;
      // a modal dialog keeps the keyboard.
      document.addEventListener('keydown', event => {
        if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey || event.repeat) return;
        const digit = /^Digit([1-9])$/.exec(event.code)?.[1];
        if (!digit || document.querySelector('dialog:modal')) return;
        const button = document.querySelectorAll('.primary-nav .nav-button[data-screen]')[Number(digit) - 1];
        if (!button || button.disabled) return;
        event.preventDefault();
        openWorkspaceByKeyboard(button);
      });
      bindPaneEscape();
    }

      function closeRequestDetails() {
        state.trafficDetailOpen = false;
        renderInspector();
        const row = [...elements.requestRows.querySelectorAll('.request-row')].find(node => node.dataset.requestId === state.selectedRequestId);
        (row ?? elements.requestRows.querySelector('.request-row') ?? elements.requestRows).focus({preventScroll: true});
      }

    function bindTrafficControls() {
      document.querySelectorAll('.type-filter').forEach(button => button.addEventListener('click', () => {
        state.requestType = button.dataset.filter;
        document.querySelectorAll('.type-filter').forEach(candidate => candidate.setAttribute('aria-pressed', String(candidate === button)));
        renderRequests();
      }));
      // Only Traffic's flags: other screens reuse the class for its look.
      document.querySelectorAll('.request-flag[data-flag]').forEach(button => button.addEventListener('click', () => {
        if (button.dataset.flag === 'hideInternal') return setHideBrowserInternal(!state.hideBrowserInternal);
        state.trafficFlags = {...state.trafficFlags, [button.dataset.flag]: !state.trafficFlags[button.dataset.flag]};
        button.setAttribute('aria-pressed', String(state.trafficFlags[button.dataset.flag]));
        renderRequests();
      }));
      document.querySelectorAll('.field-tab').forEach(button => button.addEventListener('click', () => {
        state.fieldTab = button.dataset.fieldTab;
        state.selectedField = fieldSets[state.fieldTab].find(field => field.traceable) || null;
        renderInspector();
        renderEvidence();
      }));
      const showInspectorTab = tab => {
        state.inspectorTab = tab;
        if (state.inspectorTab === 'evidence' && state.fieldTab === 'headers') {
          state.fieldTab = 'body';
          const request = state.requests.find(candidate => candidate.id === state.selectedRequestId);
          state.selectedField = request?.traceable ? fieldSets.body.find(field => field.traceable) : null;
        }
        renderInspector();
        renderEvidence();
        if (state.inspectorTab === 'signals') refreshRequestSignalProfile();
      };
      document.querySelectorAll('.inspector-tab').forEach(button => button.addEventListener('click', () => showInspectorTab(button.dataset.inspectorTab)));
      document.querySelector('#request-evidence-toggle').addEventListener('click', () => {
        const shown = state.inspectorTab === 'evidence';
        if (!shown) state.inspectorTabBeforeEvidence = state.inspectorTab;
        showInspectorTab(shown ? state.inspectorTabBeforeEvidence ?? 'general' : 'evidence');
      });
      enableTabKeyboardNavigation('.inspector-tab');
      enableTabKeyboardNavigation('.field-tab');
      enableTabKeyboardNavigation('.source-side-tab:not(:disabled)');
      elements.traceRequest.addEventListener('change', async () => {
        selectRequest(elements.traceRequest.value);
        await refreshOriginTrace();
      });
      elements.traceLoad.addEventListener('click', refreshOriginTrace);
      elements.traceFirstRequest.addEventListener('click', async () => {
        const first = state.requests.find(candidate => requestTraceRoot(candidate));
        if (!first) return;
        selectRequest(first.id);
        await refreshOriginTrace();
        elements.backtraceSteps.querySelector('.trace-row')?.focus();
      });
      elements.requestFilter.addEventListener('input', renderRequests);
      document.querySelector('#request-detail-close').addEventListener('click', closeRequestDetails);
      document.querySelector('#screen-traffic').addEventListener('keydown', event => {
        if (event.key !== 'Escape' || event.defaultPrevented) return;
        const disclosure = event.target.closest?.('details');
        if (disclosure?.open) { disclosure.open = false; disclosure.querySelector('summary')?.focus(); }
        else if (event.target.matches?.('input, textarea, select')) return;
        else if (state.trafficDetailOpen) closeRequestDetails();
        else return;
        event.preventDefault(); event.stopPropagation();
      });
      document.querySelectorAll('[data-request-sort]').forEach(button => button.addEventListener('click', () => {
        // Ascending, descending, then back to capture order.
        const active = state.trafficSort === button.dataset.requestSort;
        state.trafficSort = active && state.trafficSortDirection < 0 ? 'capture' : button.dataset.requestSort;
        state.trafficSortDirection = active ? -1 : 1;
        renderRequests();
      }));
      document.querySelector('#request-order').addEventListener('click', () => {
        state.trafficSort = 'capture'; state.trafficSortDirection = -1; renderRequests();
      });
      elements.requestLatest.addEventListener('click', () => {
        state.trafficSort = 'capture'; state.trafficSortDirection = -1;
        state.trafficNewIds.clear(); state.trafficPendingCount = 0;
        state.trafficWindowStart = 0; state.trafficWindowAnchor = null;
        elements.requestRows.scrollTop = 0;
        renderRequests();
      });
      document.querySelector('#payload-inspector').addEventListener('click', event => {
        const control = event.target.closest?.('.traffic-body-read');
        if (!control?.dataset.contentKey) return;
        if (control.dataset.contentAction === 'cancel') cancelRequestContent(control.dataset.contentKey);
        else readRequestContent(control.dataset.contentKey);
      });
      // The list holds focus while a keyboard target loads; rows handle their own keys.
      elements.requestRows.addEventListener('keydown', event => {
        if (event.target === elements.requestRows) moveRequestSelection(event);
        // Tab goes on to the open request. The list's footer comes between the
        // two on the page, and Shift+Tab from the request goes through it.
        // Option+Tab is WebKit's Tab while macOS keeps Tab to text fields.
        if (event.key !== 'Tab' || event.shiftKey || event.ctrlKey || event.metaKey || !state.trafficDetailOpen) return;
        const tab = document.querySelector('.inspector-tab[aria-selected="true"]');
        if (!tab || !usableControl(tab)) return;
        event.preventDefault();
        tab.focus({ focusVisible: true });
      });
      elements.requestRows.addEventListener('scroll', () => {
        if (state.trafficScrollFrame) return;
        state.trafficScrollFrame = requestAnimationFrame(() => {
          state.trafficScrollFrame = 0;
          const total = state.trafficRenderedView?.visibleCount ?? 0;
          if (state.trafficPendingCount && trafficAtNewest()) {
            state.trafficPendingCount = 0; state.trafficNewIds.clear(); renderTrafficLatest();
          }
          if (trafficBlockStart(elements.requestRows, total, state.trafficWindowStart) !== state.trafficWindowStart) renderRequests();
          else remountTrafficRows(elements.requestRows);
        });
      }, {passive: true});
      // A list that gains height, or is shown, mounts the rows that come into view.
      if (typeof ResizeObserver === 'function') new ResizeObserver(() => remountTrafficRows(elements.requestRows)).observe(elements.requestRows);
      // A short stacked split compacts the list's chrome (traffic_ledger.css).
      if (typeof watchTrafficSplit === 'function') watchTrafficSplit(document.querySelector('#screen-traffic .traffic-grid'));
      // Right-click, the context-menu key or Shift+F10 on a row selects it and opens the menu the strip's Copy opens.
      state.trafficRowMenu = createTrafficRowMenu({rows: elements.requestRows, button: elements.requestCopyUrl,
        select(id, opener) { state.trafficRowMenuOpener = opener; if (id !== state.selectedRequestId) selectTrafficRow(id); },
        actions: trafficRowActions});
      elements.requestCopyUrl.addEventListener('click', () => {
        if (state.trafficRowMenu.isOpen()) { state.trafficRowMenu.close(); return; }
        const id = state.selectedRequestId;
        if (id === null) return;
        const box = elements.requestCopyUrl.getBoundingClientRect();
        state.trafficRowMenu.open(id, elements.requestCopyUrl, box.left, box.bottom + 4);
      });
      {
        const gaps = document.querySelector('#request-header-gaps');
        const gapsDetail = document.querySelector('#request-header-gaps-detail');
        gaps?.addEventListener('click', () => {
          if (typeof setTrafficHeaderGapsOpen === 'function') {
            setTrafficHeaderGapsOpen(gaps, gapsDetail, gaps.getAttribute('aria-expanded') !== 'true');
          }
        });
        // Escape closes the breakdown and returns focus to its button.
        for (const node of [gaps, gapsDetail]) {
          node?.addEventListener('keydown', event => {
            if (event.key !== 'Escape' || gaps.getAttribute('aria-expanded') !== 'true') return;
            event.preventDefault();
            event.stopPropagation();
            setTrafficHeaderGapsOpen(gaps, gapsDetail, false);
            gaps.focus();
          });
        }
      }
      document.querySelector('#request-unresolved').addEventListener('click', () => {
        state.requestTabId = state.requestTabId === 'unresolved' ? 'all' : 'unresolved';
        state.requestDomain = 'all';
        renderRequests();
      });
    }

      // Fixed to the window, the open sentence follows its button when the
      // window resizes or a pane holding the button scrolls.
      const followTrafficNotKept = () => { if (trafficNotKept.dataset.expanded === 'true') placeTrafficNotKept(); };

    function bindTrafficNotKept() {
      document.querySelector('#request-not-kept-toggle').addEventListener('click', () => toggleTrafficNotKept());
      trafficNotKept.addEventListener('keydown', event => {
        if (event.key !== 'Escape' || trafficNotKept.dataset.expanded !== 'true') return;
        event.preventDefault();
        event.stopPropagation();
        toggleTrafficNotKept(false);
        document.querySelector('#request-not-kept-toggle').focus();
      });
      trafficNotKept.addEventListener('focusout', event => {
        if (trafficNotKept.dataset.expanded === 'true' && !trafficNotKept.contains(event.relatedTarget)) toggleTrafficNotKept(false);
      });
      document.addEventListener('pointerdown', event => {
        if (trafficNotKept.dataset.expanded === 'true' && !trafficNotKept.contains(event.target)) toggleTrafficNotKept(false);
      }, true);
      addEventListener('resize', followTrafficNotKept);
      document.addEventListener('scroll', followTrafficNotKept, true);
    }

    function bindRequestPivots() {
      elements.requestDomain.addEventListener('change', () => {
        state.requestDomain = elements.requestDomain.value;
        renderRequests();
      });
      elements.traceButton.addEventListener('click', () => {
        const request = state.requests.find(candidate => candidate.id === state.selectedRequestId);
        openRequestLineage(request, 'Captured request → recorded trace. Shared-identifier relationships and missing predecessors remain explicit.');
      });

      elements.requestCollectionPivot.addEventListener('click', copyInvestigationRequestToCollection);
      elements.requestDecoderPivot.addEventListener('click', useSelectedFieldInDecoder);

      elements.requestVmCandidates.addEventListener('click', async () => {
        const selection = vmRequestSelection(state.requests, state.selectedRequestId);
        if (!selection) {
          investigationNotice('Unlinked: this Traffic row has no unique retained native request start with exact session, process and sequence identifiers. Legacy rows cannot establish a captured-response-body link. Choose another native row, or use VM navigation separately for session-wide findings.',
            'unavailable');
          return;
        }
        const refresh = refreshVmAnalysis(selection);
        showScreen('vm', elements.requestVmCandidates);
        await refresh;
      });
      elements.vmWasmSamplingReset.addEventListener('click', resetVmWasmSampleBudgets);
    }

      function openSourceGoto() {
        if (!state.sourceEditorView) return;
        elements.sourceMore.open = false;
        elements.sourceWindow.hidden = false;
        renderSourceWindowControls();
        elements.sourceWindowLine.focus();
        elements.sourceWindowLine.select();
      }
      function closeSourceGoto(restoreFocus) {
        if (elements.sourceWindow.hidden) return;
        elements.sourceWindow.hidden = true;
        if (restoreFocus) elements.sourceCodeWrap.focus({preventScroll: true});
      }

      // The raw range of formatted text as its two status-bar parts, or null when this view has none.
      function sourceRawRangeParts(editor, start, end) {
        const view = editor?.view;
        if (!view?.formatted || view.derived) return null;
        const local = sourceWhitespaceRange(view.formatted.map, view.formatted.sourceInput ?? view.active, view.formatted.text, start, end);
        if (!local) return null;
        const base = view.formatted.base ?? 0, range = {start: local.start + base, end: local.end + base};
        const original = editor.originalIndex ??= sourceDocumentIndex(view.active), from = sourceDocumentPosition(original, range.start), to = sourceDocumentPosition(original, range.end);
        return from && to ? {raw: ` · raw ${from.line + 1}:${from.column + 1}–${to.line + 1}:${to.column + 1}`, offsets: ` (offsets ${range.start}–${range.end})`} : null;
      }
      // The status bar follows the caret and the selection in the mounted source text.
      function syncSourceSelection() {
        const editor = state.sourceEditorView, selection = globalThis.getSelection?.();
        const anchor = selection?.rangeCount ? sourceTextPoint(editor, selection.anchorNode, selection.anchorOffset) : null;
        const focus = anchor ? sourceTextPoint(editor, selection.focusNode, selection.focusOffset) : null;
        const length = focus ? Math.abs(focus.offset - anchor.offset) : 0;
        elements.sourceSelection.hidden = !length;
        elements.sourceSelection.textContent = length ? `${length} selected` : '';
        if (focus) {
          const start = anchor.offset <= focus.offset ? anchor : focus;
          state.sourceCaret = {editor, line: start.line, column: start.column, from: [editor.window.line, editor.window.column].join()};
          const raw = length ? sourceRawRangeParts(editor, start.offset, start.offset + length) : null;
          // Separate parts, so a narrow status bar can move the offsets, then the
          // raw range, into the position's tooltip instead of cutting the text.
          if (raw) {
            elements.sourcePosition.replaceChildren(`Line ${start.line + 1}, Column ${start.column + 1}`,
              textElement('span', 'source-position-raw', raw.raw), textElement('span', 'source-position-offsets', raw.offsets));
          } else {
            // A hex selection is named by its first byte, the one Graph and Readable open on.
            const at = editor.view.hex ? start : focus;
            elements.sourcePosition.textContent = sourcePositionText(editor, at.line, at.column);
          }
        }
      }
      let sourceSelectionFrame = 0;

    function bindSourcesControls() {
      elements.sourceWindowPrevious.addEventListener('click', () => {
        const current = state.sourceEditorView?.window;
        if (current?.start) moveSourceWindow(current.start - 1);
      });
      elements.sourceWindowNext.addEventListener('click', () => {
        const current = state.sourceEditorView?.window;
        if (current) moveSourceWindow(current.end);
      });
      elements.sourceGoto.addEventListener('click', openSourceGoto);
      elements.sourceWindow.addEventListener('submit', event => {
        event.preventDefault();
        if (moveSourceWindow(Number(elements.sourceWindowLine.value) - 1, Number(elements.sourceWindowColumn.value) - 1)) closeSourceGoto(false);
        else elements.sourcePosition.textContent = 'Choose a retained line and column within that line.';
      });
      elements.sourceWindow.addEventListener('keydown', event => {
        if (event.key === 'Escape') {event.preventDefault(); closeSourceGoto(true);}
      });
      elements.sourceMore.addEventListener('click', event => {
        const action = event.target.closest?.('.source-more-menu button');
        if (!action) return;
        elements.sourceMore.open = false;
        if (document.activeElement === action || document.activeElement === document.body) elements.sourceMore.querySelector('summary').focus();
      });
      enableMenuKeyboardNavigation(elements.sourceMore, '.source-more-menu button');
      document.addEventListener('pointerdown', event => {
        if (elements.sourceMore.open && !elements.sourceMore.contains(event.target)) elements.sourceMore.open = false;
        if (!elements.sourceWindow.hidden && !elements.sourceWindow.contains(event.target) && !elements.sourceMore.contains(event.target)) closeSourceGoto(false);
      });
      // Cmd/Ctrl+F finds in the open source and Ctrl+G goes to a line, as in VS Code.
      document.addEventListener('keydown', event => {
        if (document.querySelector('#screen-sources').hidden || event.altKey || event.shiftKey || event.repeat || document.querySelector('dialog:modal')) return;
        if (event.key === 'Escape' && elements.sourceMore.open) {
          event.preventDefault();
          const inside = elements.sourceMore.contains(document.activeElement);
          elements.sourceMore.open = false;
          if (inside) elements.sourceMore.querySelector('summary').focus();
        } else if (event.code === 'KeyF' && (event.metaKey || event.ctrlKey)) {
          event.preventDefault();
          elements.sourceSearch.focus();
          elements.sourceSearch.select();
        } else if (event.code === 'KeyG' && event.ctrlKey && !event.metaKey) {
          event.preventDefault();
          openSourceGoto();
        }
      });
      document.addEventListener('selectionchange', () => {
        if (sourceSelectionFrame || document.querySelector('#screen-sources').hidden) return;
        sourceSelectionFrame = requestAnimationFrame(() => {sourceSelectionFrame = 0; syncSourceSelection();});
      });
      elements.sourceSearch.addEventListener('paste', event => {
        const pasted = event.clipboardData?.getData('text/plain');
        if (typeof pasted === 'string' && /[\r\n\u2028\u2029]/u.test(pasted)) {
          event.preventDefault();
          elements.sourcePosition.textContent = 'Multiline paste refused. Find accepts a single-line literal; the existing query is unchanged.';
        }
      });
      elements.sourceSearch.addEventListener('beforeinput', event => {
        if (typeof event.data === 'string' && /[\r\n\u2028\u2029]/u.test(event.data)) {
          event.preventDefault();
          elements.sourcePosition.textContent = 'Line separators are not supported in Find; the existing query is unchanged.';
        }
      });
      elements.sourceSearch.addEventListener('input', () => applySourceSearch());
      elements.sourceSearch.addEventListener('keydown', event => {
        if (event.key !== 'Enter') return;
        event.preventDefault();
        applySourceSearch(false, event.shiftKey ? -1 : 1);
      });
      document.querySelectorAll('[data-source-collection]').forEach(button => button.addEventListener('click', () => {
        state.sourcePane = 'files';
        state.sourceCollection = button.dataset.sourceCollection;
        const artifact = state.artifacts.find(candidate => candidate.artifact_id === state.selectedArtifactId && isSourceArtifact(candidate)) ??
          state.artifacts.find(isSourceArtifact);
        if (artifact) selectArtifact(artifact.artifact_id);
        else renderSources();
      }));
      elements.deobfuscationIntrinsics.addEventListener('change', () => {
        retireSourceAnalysis();
        state.deobfuscationAssumeIntrinsics = elements.deobfuscationIntrinsics.checked;
        renderSources();
      });
      elements.sourceDeob.addEventListener('click', () => {
        investigationPassiveSource = false;
        sourceFactsPanel.cancel();
        state.sourceDeobfuscated = !state.sourceDeobfuscated;
        // Keep the editor's reading area and the user's Details preference.
        // At narrow widths Details is an overlay, so opening it here hides code.
        if (state.sourceDeobfuscated) document.querySelector('#deobfuscation-details').open = true;
        renderSources();
      });
      elements.sourceWasm.addEventListener('click', () => {
        const source = selectedSource();
        if (source?.kind !== 'wasm' || source.source_type !== 'artifact') return;
        sourceFactsPanel.cancel();
        state.sourceWasm = !state.sourceWasm;
        if (state.sourceWasm) loadWasmInspection(source);
        renderSources();
      });
      elements.sourcePretty.addEventListener('click', () => {
        sourceFactsPanel.cancel();
        const source = selectedSource();
        state.sourceFormatted = !state.sourceFormatted;
        // Show original means the captured text, not the cleaned text without its layout.
        if (!state.sourceFormatted) state.sourceDeobfuscated = false;
        if (source) state.sourceFormatChoices.set(sourceIdentity(source), state.sourceFormatted);
        if (state.sourceFormatted) sourceFormatClient.forget(source);
        renderSources();
      });
      elements.sourceCode.addEventListener('keydown', sourceGutterKeydown);
      elements.sourceCode.addEventListener('focusin', event => {
        const gutter = event.target.closest?.('.source-gutter');
        if (gutter) setSourceGutterStop(Number(gutter.closest('.source-line').dataset.localLine));
      });
      // A click selects the formatted token, whose characters are its raw range; the status bar then names that range.
      elements.sourceCode.addEventListener('click', event => {
        const editor = state.sourceEditorView, view = editor?.view;
        const token = event.target instanceof Element ? event.target.closest('.source-text > span:not(.source-indent)') : null;
        if (!view?.formatted || view.derived || !token || editor.identity !== sourceIdentity(selectedSource())) return;
        codeViewSelectToken(token);
        // After the caret update that the same click schedules.
        requestAnimationFrame(syncSourceSelection);
      });
    }

      // Search all files: the backend's artifact search reads every text file
      // Sources lists whole and counts every match. Hex kinds are not text, so
      // they are named instead of searched.
      function sourceSearchDescribe(artifactId) {
        const sources = capturedSources(artifactId);
        if (sources.length !== 1) return null;
        const [source] = sources;
        return {identity: sourceIdentity(source), name: `${sourceDisplayName(source)} · artifact ${source.artifact_id}`, label: sourceDisplayName(source),
          url: source.url ?? '', icon: sourceIcon(source), fileIcon: sourceTreeFileIcon(source), origin: source.capture_origin ?? ''};
      }
      function sourceSearchKinds() {
        return [...new Set(capturedSources().filter(source => !sourceHexArtifact(source)).map(source => source.kind))].sort();
      }
      function sourceSearchBinaryFiles() {
        return capturedSources().filter(sourceHexArtifact).length;
      }
      // A result opens through the Sources selection with its location, so
      // Back returns to these results with their scroll and focus.
      function openSourceSearchMatch(file, match) {
        const matches = state.artifacts.filter(artifact => artifact.artifact_id === file.artifactId);
        if (!file.identity || matches.length !== 1 || sourceIdentity(matches[0]) !== file.identity) {
          state.sourceNoticeKind = 'warning';
          state.sourceNotice = 'This file changed or left the retained catalog after the search. Search again before opening it.';
          renderSourceHealth();
          return false;
        }
        if (investigationScreen() === 'sources') investigationNavigation?.record();
        if (selectArtifact(file.artifactId, match.line, {passive: true, column: match.column, length: match.length}) === false) return false;
        if (investigationScreen() !== 'sources') showScreen('sources');
        return true;
      }

      function openSourceSearch(query) {
        showScreen('sources');
        state.sourcePane = 'search';
        renderSourcePane();
        return sourceSearchPanel.search(query);
      }

    function bindSourcesSearchAndSidebar() {
      document.querySelector('#source-tab-search').addEventListener('click', () => {
        state.sourcePane = 'search';
        renderSourcePane();
        document.querySelector('#source-search-all-input').focus();
      });

      bindQuickOpen();

      elements.sourceSidebarToggle.addEventListener('click', () => {
        state.sourceSidebarOpen = elements.sourceSidebar.hidden;
        renderSourceSidebar();
      });
    }

    function bindApiCollectionControls() {
      elements.collectionRetry.addEventListener('click', () => refreshApiCollection(true));
      elements.collectionDiscardRequest.addEventListener('click', () => {
        if (state.apiCollectionSaving) return;
        state.collectionDraftDirty = false; state.collectionRequestDraftId = null;
        setCollectionNotice(state.apiCollectionNeedsReload ? 'conflict' : 'ready', state.apiCollectionNeedsReload
          ? 'Request edits discarded. Retry load to inspect the current collection.' : 'Request edits discarded. The saved request is unchanged.'); renderApiCollection();
      });
      elements.collectionDiscardFolder.addEventListener('click', () => {
        if (state.apiCollectionSaving) return;
        state.collectionFolderDirty = false; state.collectionFolderDraftId = null;
        setCollectionNotice(state.apiCollectionNeedsReload ? 'conflict' : 'ready', state.apiCollectionNeedsReload
          ? 'Folder edits discarded. Retry load to inspect the current collection.' : 'Folder edits discarded. Saved variables are unchanged.'); renderApiCollection();
      });
      const tabs = [...document.querySelectorAll('[data-collection-tab]')];
      tabs.forEach((tab, index) => {
        tab.addEventListener('click', () => selectCollectionContent(tab.dataset.collectionTab));
        tab.addEventListener('keydown', event => {
          if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
          event.preventDefault();
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
            : (index + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
          selectCollectionContent(tabs[next].dataset.collectionTab, true);
        });
      });
      elements.collectionNewFolder.addEventListener('click', () => {
        if (!collectionMayLeaveDraft()) return;
        elements.collectionNewFolderForm.hidden = false;
        elements.collectionNewFolderName.value = '';
        requestAnimationFrame(() => elements.collectionNewFolderName.focus());
      });
      elements.collectionCancelFolder.addEventListener('click', () => {
        elements.collectionNewFolderForm.hidden = true;
        elements.collectionNewFolderName.value = '';
        elements.collectionNewFolder.focus();
      });
      elements.collectionConfirmFolder.addEventListener('click', createCollectionFolder);
      elements.collectionNewFolderName.addEventListener('keydown', event => {
        if (event.key === 'Enter') { event.preventDefault(); createCollectionFolder(); }
        if (event.key === 'Escape') elements.collectionCancelFolder.click();
      });
      for (const button of [elements.collectionNewRequest, elements.collectionEmptyNewRequest]) {
        button.addEventListener('click', () => createCollectionRequest());
      }
      elements.collectionFolderForm.addEventListener('submit', event => {
        event.preventDefault(); saveCollectionFolder();
      });
      elements.collectionFolderForm.querySelectorAll('input, textarea, select').forEach(field => field.addEventListener('input', () => {
        state.collectionFolderDirty = true;
        state.collectionDeleteFolderId = null;
        renderCollectionFolderForm();
      }));
      elements.collectionDeleteFolder.addEventListener('click', deleteCollectionFolder);
      elements.collectionRequestForm.addEventListener('submit', event => {
        event.preventDefault(); saveCollectionRequest();
      });
      elements.collectionRequestForm.querySelectorAll('input, textarea, select').forEach(field => field.addEventListener('input', () => {
        state.collectionDraftDirty = true;
        state.collectionDeleteRequestId = null;
        renderCollectionRequestForm();
      }));
      elements.collectionDuplicateRequest.addEventListener('click', duplicateCollectionRequest);
      elements.collectionDeleteRequest.addEventListener('click', deleteCollectionRequest);
    }

    function bindAnalystControls() {
      analystElements.newFolder.addEventListener('click', createAnalystFolder);
      analystElements.newScript.addEventListener('click', () => createAnalystFile('analyst-script'));
      analystElements.newNote.addEventListener('click', () => createAnalystFile('scratchpad'));
      analystElements.editorEmpty.querySelector('#analyst-empty-new-script')?.addEventListener('click', () => {
        analystElements.newScript.click();
      });
      analystElements.editorEmpty.querySelector('#analyst-empty-new-note')?.addEventListener('click', () => {
        analystElements.newNote.click();
      });
      analystElements.folderForm.addEventListener('submit', event => {
        event.preventDefault();
        saveAnalystFolder();
      });
      analystElements.folderForm.querySelectorAll('input, select').forEach(field => field.addEventListener('input', () => {
        state.analystFolderDirty = true;
        state.analystDeleteFolderId = null;
        renderAnalystFolderForm();
      }));
      analystElements.deleteFolder.addEventListener('click', deleteAnalystFolder);
      analystElements.editorForm.addEventListener('submit', event => {
        event.preventDefault();
        saveAnalystFile();
      });
      analystElements.editorForm.querySelectorAll('input, textarea, select').forEach(field => field.addEventListener('input', () => {
        state.analystDraftDirty = true;
        state.analystDeleteFileId = null;
        if (field === analystElements.kind && field.value === 'analyst-script') analystElements.language.value = 'javascript';
        renderAnalystEditor();
        renderAnalystExecution();
      }));
      analystElements.revert.addEventListener('click', () => discardAnalystDraft());
      analystElements.revertFolder.addEventListener('click', () => discardAnalystDraft(true));
      analystElements.reload.addEventListener('click', async () => {
        await refreshLocalAnalyst(true);
        // The control is off while it loads and gone once there is nothing to
        // retry, so the focus it held goes on to the saved files.
        if (document.activeElement && document.activeElement !== document.body) return;
        (analystElements.reload.hidden ? analystElements.tree.querySelector('[aria-selected="true"]') ?? analystElements.newFolder
          : analystElements.reload).focus({preventScroll: true});
      });
      window.addEventListener('beforeunload', guardUnsavedWorkUnload);
      analystElements.deleteFile.addEventListener('click', deleteAnalystFile);
      analystElements.runForm.addEventListener('submit', event => {
        event.preventDefault();
        runLocalAnalystScript();
      });
      analystElements.runForm.addEventListener('input', () => showAnalystRunRefusal(null));
      [analystElements.includeEvents, analystElements.includeArtifacts, analystElements.includeTrace,
        analystElements.includeSignals, analystElements.includeVm, analystElements.includeSelected,
        analystElements.confirm, analystElements.confirmSensitive].forEach(field => field.addEventListener('change', () => {
          renderAnalystExecution();
        }));
      analystElements.includeVm.addEventListener('change', () => followVmAnalysis(true));
      analystElements.cancel.addEventListener('click', cancelLocalAnalystScript);
      analystElements.clearHistory.addEventListener('click', () => {
        if (state.analystRunPending) return;
        state.analystRuns = [];
        state.analystSelectedRunId = null;
        state.analystHistoryShown = ANALYST_LIST_PAGE;
        state.analystLogsShown = ANALYST_LIST_PAGE;
        state.analystNextRunId = 1;
        setAnalystNotice(state.localAnalyst.files.length ? 'ready' : 'empty', 'Ephemeral analyst run history was cleared. Saved files were not changed.');
        renderLocalAnalyst();
      });
    }

      let decoderInputRenderFrame = 0;
      const scheduleDecoderInputRender = () => {
        if (decoderInputRenderFrame) return;
        decoderInputRenderFrame = requestAnimationFrame(() => {
          decoderInputRenderFrame = 0;
          renewToolsNotice();
          renderTools();
        });
      };

    function bindToolsControls() {
      toolsElements.tabs.forEach(tab => tab.addEventListener('click', () => setToolsTab(tab.dataset.toolsTab)));
      enableTabKeyboardNavigation('[data-tools-tab]');
      toolsElements.form.addEventListener('submit', event => {
        event.preventDefault();
        appendDecoderTransform();
      });
      toolsElements.cancel.addEventListener('click', () => state.decoderController?.abort());
      toolsElements.jwtCancel.addEventListener('click', () => state.jwtController?.abort());
      toolsElements.jwtCreateCancel.addEventListener('click', () => state.jwtController?.abort());
      toolsElements.input.addEventListener('input', scheduleDecoderInputRender);
      toolsElements.inputEncoding.addEventListener('change', scheduleDecoderInputRender);
      const clearToolsError = () => {
        if (state.decoderStatus !== 'error') return;
        renewToolsNotice();
        renderTools();
      };
      toolsElements.operation.addEventListener('change', () => { clearToolsError(); renderTools(); });
      toolsElements.source.addEventListener('change', () => {
        state.decoderSourceStepId = Number(toolsElements.source.value) || null;
        clearToolsError();
        renderTools();
      });
      for (const field of [toolsElements.jwtToken, toolsElements.jwtSecret, toolsElements.jwtPayload,
        toolsElements.jwtExpiry, toolsElements.jwtCreateSecret]) field.addEventListener('input', () => jwtInputChanged(field === toolsElements.jwtToken));
      toolsElements.useField.addEventListener('click', useSelectedFieldInDecoder);
      toolsElements.removeAfter.addEventListener('click', () => {
        const index = state.decoderSteps.findIndex(step => step.id === state.decoderSelectedStepId);
        if (index < 0) return;
        state.decoderSteps = state.decoderSteps.slice(0, index);
        state.decoderSelectedStepId = state.decoderSteps.at(-1)?.id ?? null;
        setToolsNotice('ready', 'Selected transform and every later transform were removed.');
        renderTools();
      });
      toolsElements.reset.addEventListener('click', () => resetDecoderChain());
      toolsElements.pipeline.addEventListener('keydown', event => {
        if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
        const rows = [...toolsElements.pipeline.querySelectorAll('.decoder-step')];
        const current = rows.indexOf(document.activeElement);
        if (current < 0 || !rows.length) return;
        event.preventDefault();
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1
          : Math.max(0, Math.min(rows.length - 1, current + (event.key === 'ArrowDown' ? 1 : -1)));
        rows[next].click();
        rows[next].focus();
      });
      toolsElements.viewButtons.forEach(button => button.addEventListener('click', () => {
        state.decoderView = button.dataset.decoderView;
        renderTools();
      }));
      toolsElements.copyOutput.addEventListener('click', async () => {
        try {
          await navigator.clipboard.writeText(toolsElements.output.textContent);
          setToolsNotice('ready', 'Visible output copied. Truncated previews stay visibly marked.');
        } catch (error) {
          setToolsNotice('error', `Output could not be copied: ${error.message}`);
        }
        renderTools();
      });
      toolsElements.jwtInspectForm.addEventListener('submit', event => {
        event.preventDefault();
        runJwtAction('jwt_inspect');
      });
      toolsElements.jwtVerify.addEventListener('click', () => runJwtAction('jwt_verify'));
      toolsElements.jwtClear.addEventListener('click', () => {
        toolsElements.jwtToken.value = '';
        toolsElements.jwtSecret.value = '';
        state.jwtRevision += 1; state.jwtResult = null; state.jwtDropped = false;
        setToolsNotice(state.decoderEngine.available ? 'ready' : 'error', 'JWT input and ephemeral result cleared.');
        renderTools();
      });
      toolsElements.jwtCreateForm.addEventListener('submit', event => {
        event.preventDefault();
        createJwtToken();
      });
      toolsElements.jwtAlgorithm.addEventListener('change', () => {
        toolsElements.jwtConfirmUnsigned.checked = false;
        toolsElements.jwtCreateSecret.value = '';
        jwtInputChanged(false);
      });
    }
