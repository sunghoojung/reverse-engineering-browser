// Static cleanup in Sources: the backend's deobfuscation report checked against
// the exact source, its changes and their reveal, and the comparison with the
// original. Declarations only: loading it uses nothing that app.js or a later
// script defines.

      function deobfuscationKey(source) {
        return `${sourceIdentity(source)}|intrinsics:${Boolean(state.deobfuscationAssumeIntrinsics)}`;
      }

      async function validateSourceAnalysis(payload, source, assumeIntrinsics) {
        const original = payload?.original_source;
        const representation = payload?.representation;
        const expectedAssumptions = assumeIntrinsics ? ['standard-intrinsics'] : [];
        if (payload?.schema !== 'deobfuscation-analysis-v1' || !['rust-oxc', 'python-lexical'].includes(payload.engine) || payload.mode !== 'derived' || payload.source_truncated !== false ||
            source.source_type !== 'artifact' || payload.artifact_id !== source.artifact_id || payload.script_id !== null ||
            typeof original !== 'string' ||
            !/^[0-9a-f]{64}$/.test(payload.analysis?.source?.sha256) ||
            !/^[0-9a-f]{64}$/.test(source.sha256) ||
            // Lone surrogates are analyzed as U+FFFD, so the analyzed text has its own digest.
            (!payload.lone_surrogates && payload.analysis.source.sha256 !== source.sha256) ||
            JSON.stringify(payload.analysis?.assumptions) !== JSON.stringify(expectedAssumptions) ||
            typeof representation?.text !== 'string' || !Array.isArray(representation.segments) ||
            !['utf-8-byte', 'unicode-code-point', undefined].includes(representation.offset_unit)) {
          throw new Error('The analyzer response does not match the submitted source and representation.');
        }
        // Report metadata grows with the source, as the source does: every
        // table and every change of an artifact of any size is admitted.
        const text = value => typeof value === 'string';
        const rows = (value, check) => value === undefined || (Array.isArray(value) && value.every(check));
        const analysis = payload.analysis;
        if (!rows(analysis.omissions, text) ||
            !rows(analysis.classification?.evidence, value => value && text(value.id) && text(value.detail)) ||
            (analysis.classification?.label !== undefined && !text(analysis.classification.label)) ||
            (analysis.source.lines !== undefined && (!Number.isSafeInteger(analysis.source.lines) || analysis.source.lines < 0)) ||
            (analysis.representation?.status !== undefined && !text(analysis.representation.status)) ||
            (analysis.representation?.truncated !== undefined && typeof analysis.representation.truncated !== 'boolean') ||
            (representation.truncated !== undefined && typeof representation.truncated !== 'boolean') ||
            (analysis.representation?.segment_count !== undefined && analysis.representation.segment_count !== representation.segments.length) ||
            !rows(analysis.representation?.transformations, value => value && text(value.id) && text(value.detail) && Number.isSafeInteger(value.count) && value.count >= 0) ||
            !rows(representation.transformations, value => value && text(value.id) && text(value.detail) && Number.isSafeInteger(value.count) && value.count >= 0) ||
            !rows(analysis.string_tables, value => value && text(value.kind) && Number.isSafeInteger(value.offset) && value.offset >= 0 &&
              value.offset <= original.length && Number.isSafeInteger(value.entry_count) && value.entry_count >= 0 && rows(value.encodings, text) &&
              (value.decoded_preview === undefined || text(value.decoded_preview)))) {
          throw new Error('The analyzer returned malformed report metadata.');
        }
        const bytes = new TextEncoder().encode(original);
        if (new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(bytes) !== original ||
            payload.analysis.source.byte_size !== bytes.length ||
            (source.source_type === 'artifact' && bytes.length !== source.byte_size)) throw new Error('The analyzer source byte size changed.');
        if (payload.lone_surrogates !== undefined && !(Number.isSafeInteger(payload.lone_surrogates) && payload.lone_surrogates > 0)) {
          throw new Error('The analyzer returned an invalid lone surrogate count.');
        }
        if (!globalThis.crypto?.subtle) throw new Error('SHA-256 verification is unavailable in this workspace.');
        const hash = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
        if (hash !== payload.analysis.source.sha256 || (source.source_type === 'artifact' && !payload.lone_surrogates && hash !== source.sha256)) {
          throw new Error('The analyzer original bytes do not match their UTF-8 SHA-256.');
        }
        const segments = sourceSegmentsUTF16(original, representation.text, representation.segments, representation.offset_unit);
        const derivedBytes = new TextEncoder().encode(representation.text);
        if (new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(derivedBytes) !== representation.text ||
            (analysis.representation?.derived_bytes !== undefined && analysis.representation.derived_bytes !== derivedBytes.length) ||
            (payload.engine === 'rust-oxc' && representation.offset_unit !== 'utf-8-byte')) {
          throw new Error('The analyzer returned an invalid derived encoding or byte size.');
        }
        let end = 0, originalEnd = 0, synthetic = 0;
        const changes = [];
        for (const [index, segment] of segments.entries()) {
          if (!['verbatim', 'synthetic', 'replacement'].includes(segment.kind) ||
              ![segment.original_start, segment.original_end, segment.derived_start, segment.derived_end].every(Number.isSafeInteger) ||
              segment.derived_start !== end || segment.derived_end <= end || segment.derived_end > representation.text.length ||
              segment.original_start < originalEnd || (payload.engine === 'rust-oxc' && segment.original_start !== originalEnd) ||
              segment.original_end < segment.original_start || segment.original_end > original.length ||
              (segment.kind === 'synthetic' && segment.original_start !== segment.original_end) ||
              (segment.kind !== 'synthetic' && segment.original_start === segment.original_end) ||
              (segment.kind === 'verbatim' && original.slice(segment.original_start, segment.original_end) !== representation.text.slice(segment.derived_start, segment.derived_end))) {
            throw new Error('The analyzer returned an invalid original-source map.');
          }
          if (segment.kind === 'replacement') changes.push({index, original_start: segment.original_start, original_end: segment.original_end, derived_start: segment.derived_start, derived_end: segment.derived_end});
          if (segment.kind === 'synthetic') synthetic++;
          end = segment.derived_end; originalEnd = segment.original_end;
        }
        if (end !== representation.text.length || (payload.engine === 'rust-oxc' && originalEnd !== original.length)) {
          throw new Error('The analyzer source map is incomplete.');
        }
        if (payload.engine === 'rust-oxc') {
          for (const summary of [analysis.representation?.transformations, representation.transformations]) {
            if (summary && summary.reduce((total, entry) => total + entry.count, 0) !== changes.length) {
              throw new Error('The analyzer transformation counts do not match its mapped replacements.');
            }
          }
        }
        // Local admission metadata, never an analyzer-provided proof or duplicate source.
        const derivedSha256 = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', derivedBytes)), byte => byte.toString(16).padStart(2, '0')).join('');
        return {changes, synthetic, originalBytes: bytes.length, derivedBytes: derivedBytes.length, derivedSha256,
          byteRanges: payload.engine === 'rust-oxc' && representation.offset_unit === 'utf-8-byte'};
      }

      async function loadDeobfuscation(source, {retry = false} = {}) {
        const sourceId = source?.source_type === 'artifact' ? source.artifact_id : null;
        if (!sourceId || !sourceIsCurrent(source)) return;
        const key = deobfuscationKey(source);
        const identity = sourceIdentity(source);
        const assumeIntrinsics = Boolean(state.deobfuscationAssumeIntrinsics);
        const previous = state.deobfuscationRequests.get(key);
        if (previous?.status === 'loading' || (!retry && (['error', 'cancelled'].includes(previous?.status) || state.deobfuscationCache.has(key)))) return;
        retireSourceAnalysis();
        const controller = new AbortController();
        const request = {status: 'loading', error: null, identity, controller, started: Date.now()};
        state.deobfuscationRequests.set(key, request);
        renderSources();
        while (state.deobfuscationRequests.size > 128) state.deobfuscationRequests.delete(state.deobfuscationRequests.keys().next().value);
        const current = () => state.deobfuscationRequests.get(key) === request && request.status === 'loading' &&
          !controller.signal.aborted && sourceIsCurrent(source) && deobfuscationKey(source) === key;
        // The whole artifact is analyzed however long that takes. Elapsed time
        // is shown while it runs, and Cancel stops the backend worker.
        const ticker = setInterval(() => {
          if (request.status === 'loading' && sourceIdentity(selectedSource()) === identity) renderDeobfuscationReport(selectedSource());
        }, 1000);
        try {
          const response = await fetch(`/api/deobfuscation?artifact_id=${encodeURIComponent(sourceId)}&mode=derived&assume_intrinsics=${assumeIntrinsics ? 1 : 0}`, {cache: 'no-store', signal: controller.signal});
          const bytes = await sourceFactsReadBytes(response, Infinity, controller.signal);
          if (!current()) return;
          const payload = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes));
          if (!response.ok) throw new Error(payload.error || `Deobfuscation analysis returned ${response.status}`);
          const inspection = await validateSourceAnalysis(payload, source, assumeIntrinsics);
          if (!current()) return;
          state.sourceAnalysisVersion = (state.sourceAnalysisVersion ?? 0) + 1;
          payload.sourceWindowVersion = state.sourceAnalysisVersion;
          payload.sourceInspection = inspection;
          payload.inspectorView = {change: 0, pages: {}, open: {}, notice: ''};
          payload.sourceDocumentBytes = bytes.length;
          state.deobfuscationCache.delete(key);
          state.deobfuscationCache.set(key, payload);
          boundSourceAnalysis(state.deobfuscationCache, 8, 64 * 1024 * 1024, Infinity, key);
          request.status = 'ready';
        } catch (error) {
          if (!current()) return;
          request.status = 'error';
          request.error = `Analysis unavailable: ${String(error.message).slice(0, 1024)} Original bytes are preserved.`;
        } finally {
          clearInterval(ticker);
          delete request.controller;
          if (state.deobfuscationRequests.get(key) === request && request.status === 'loading') {
            request.status = 'error'; request.error = 'The source changed before analysis completed. Retry explicitly.';
          }
          if (sourceIdentity(selectedSource()) === identity) renderSources();
        }
      }

      function deobfuscationRow(label, value) {
        const row = document.createElement('div');
        row.className = 'deobfuscation-row';
        const name = document.createElement('strong');
        name.textContent = label;
        const detail = document.createElement('span');
        detail.textContent = value;
        row.append(name, ' ', detail);
        return row;
      }

      function deobfuscationOwner(reference, view = null) {
        const source = selectedSource();
        if (!source || !sourceIsCurrent(source) || sourceIdentity(source) !== sourceIdentity(reference) ||
            (reference.deobfuscationAssumption !== undefined && reference.deobfuscationAssumption !== Boolean(state.deobfuscationAssumeIntrinsics))) return null;
        const payload = source.deobfuscation;
        if (view && payload?.inspectorView !== view) return null;
        return {source, payload, key: deobfuscationKey(source)};
      }

      function cancelDeobfuscation(reference, pending = null) {
        const owner = deobfuscationOwner(reference);
        if (!owner) return;
        const request = state.deobfuscationRequests.get(owner.key);
        if (request?.status !== 'loading' || (pending && pending !== request)) return;
        request.status = 'cancelled';
        request.error = 'Analysis cancelled. Its backend work was stopped; original evidence is unchanged.';
        request.controller?.abort();
        delete request.controller;
        renderSources();
      }

      function retryDeobfuscation(reference) {
        const owner = deobfuscationOwner(reference);
        if (owner) return loadDeobfuscation(owner.source, {retry: true});
      }

      function discardStaticCleanup(reference, view) {
        const owner = deobfuscationOwner(reference, view);
        if (!owner) return;
        const request = state.deobfuscationRequests.get(owner.key);
        if (request) {
          request.status = 'cancelled';
          request.error = 'Cleaned result discarded. Original evidence is unchanged. Retry explicitly to create another result.';
          request.controller?.abort();
          delete request.controller;
        }
        retireDeobfuscationReveal(view);
        state.deobfuscationCache.delete(owner.key);
        state.sourceDeobfuscated = false;
        state.sourceFormatted = false;
        renderSources();
      }

      function toggleStaticCleanupComparison(reference, view) {
        const owner = deobfuscationOwner(reference, view);
        if (!owner) return;
        view.compare = !view.compare;
        renderDeobfuscationReport(owner.source);
      }

      function retireDeobfuscationReveal(view) {
        if (!view?.revealToken) return;
        sourceFactsPanel.cancelOwned?.(view.revealToken, 'Original range request cancelled because its analysis selection changed.');
        view.revealing = false;
        view.revealGeneration = (view.revealGeneration ?? 0) + 1;
        delete view.revealToken;
      }

      function updateDeobfuscationView(reference, view, section, delta) {
        const owner = deobfuscationOwner(reference, view);
        if (!owner) return;
        if (section === 'changes') {
          retireDeobfuscationReveal(view);
          const count = owner.payload.sourceInspection?.changes.length ?? 0;
          view.change = Math.max(0, Math.min(count - 1, view.change + delta));
          view.notice = ''; view.revealing = false;
          view.revealGeneration = (view.revealGeneration ?? 0) + 1;
          // The code follows, in whichever of the two texts it shows.
          const change = owner.payload.sourceInspection?.changes[view.change];
          if (change) showSourcePlace({identity: sourceIdentity(owner.source), text: owner.payload.representation.text, offset: change.derived_start, original: change.original_start});
        } else view.pages[section] = Math.max(0, (view.pages[section] ?? 0) + delta);
        renderDeobfuscationReport(owner.source);
      }

      function setDeobfuscationDisclosure(reference, view, section, event) {
        if (deobfuscationOwner(reference, view) && elements.deobfuscationReport.contains(event.currentTarget)) {
          view.open[section] = event.currentTarget.open;
        }
      }

      async function revealDeobfuscationChange(reference, view) {
        const owner = deobfuscationOwner(reference, view);
        const change = owner?.payload.sourceInspection?.changes[view.change];
        if (!change || !owner.payload.sourceInspection.byteRanges || view.revealing) return;
        const wire = owner.payload.representation.segments[change.index];
        const unavailable = sourceFactsUnavailable(owner.source, location.protocol);
        if (unavailable) {view.notice = unavailable; renderDeobfuscationReport(owner.source); return;}
        if (['loading', 'loading-source'].includes(sourceFactsPanel.model.status)) {
          view.notice = 'Original-byte verification is busy. Try revealing this change again when it finishes.';
          renderDeobfuscationReport(owner.source); return;
        }
        view.revealing = true;
        const generation = view.revealGeneration = (view.revealGeneration ?? 0) + 1;
        const token = view.revealToken = {};
        renderDeobfuscationReport(owner.source);
        let failure = '';
        try {
          await sourceFactsPanel.navigate({start: wire.original_start, end: wire.original_end}, {
            owner: token,
            isCurrent: () => Boolean(deobfuscationOwner(reference, view)) && view.revealGeneration === generation && view.revealToken === token,
          });
        }
        catch (error) { failure = `Original range unavailable: ${String(error.message).slice(0, 1024)}`; }
        if (view.revealGeneration !== generation) return;
        view.revealing = false;
        delete view.revealToken;
        const current = deobfuscationOwner(reference, view);
        if (!current) return;
        view.notice = failure || sourceFactsPanel.model.error || '';
        renderDeobfuscationReport(current.source);
      }

      function deobfuscationButton(key, label, action, disabled = false) {
        const button = textElement('button', 'secondary-button', label);
        button.type = 'button'; button.dataset.deobControl = key; button.disabled = disabled;
        button.addEventListener('click', action);
        return button;
      }

      function deobfuscationDisclosure(reference, view, section, label, rows, pageSize = 4) {
        const details = document.createElement('details');
        details.className = 'deobfuscation-disclosure'; details.open = Boolean(view.open[section]);
        const summary = textElement('summary', '', `${label} (${rows.length})`);
        summary.dataset.deobControl = `disclosure-${section}`; details.append(summary);
        details.addEventListener('toggle', setDeobfuscationDisclosure.bind(null, reference, view, section));
        const page = Math.min(view.pages[section] ?? 0, Math.max(0, Math.ceil(rows.length / pageSize) - 1));
        view.pages[section] = page;
        const start = page * pageSize;
        if (!rows.length) { details.append(textElement('p', 'deobfuscation-note', 'None reported.')); return details; }
        details.append(textElement('p', 'deobfuscation-note', `Showing ${start + 1}–${Math.min(start + pageSize, rows.length)} of ${rows.length}`));
        details.append(...rows.slice(start, start + pageSize));
        if (rows.length > pageSize) {
          const controls = document.createElement('div'); controls.className = 'deobfuscation-controls';
          for (const [key, label, delta, disabled] of [['previous', 'Previous page', -1, page === 0], ['next', 'Next page', 1, start + pageSize >= rows.length]]) {
            controls.append(deobfuscationButton(`${section}-${key}`, label,
              updateDeobfuscationView.bind(null, reference, view, section, delta), disabled));
          }
          details.append(controls);
        }
        return details;
      }

      function renderDeobfuscationReport(source) {
        elements.deobfuscationIntrinsics.checked = Boolean(state.deobfuscationAssumeIntrinsics);
        const container = elements.deobfuscationReport;
        if (!container) return;
        const target = source ?? selectedSource();
        if (!target || target.kind !== 'javascript') {
          container.deobfuscationRender = null;
          container.textContent = 'Select a JavaScript source to analyze.';
          return;
        }
        const key = deobfuscationKey(target), request = state.deobfuscationRequests.get(key);
        const payload = target.deobfuscation;
        const inspection = payload?.sourceInspection;
        const view = payload?.inspectorView;
        const elapsed = request?.status === 'loading' ? Math.floor((Date.now() - request.started) / 1000) : null;
        const stampOf = () => JSON.stringify([key, request?.status, request?.error, elapsed, view?.change, view?.pages, view?.notice, view?.revealing, view?.compare]);
        const stamp = stampOf();
        if (container.deobfuscationRender?.stamp === stamp && container.deobfuscationRender?.view === view) return;
        const sameOwner = container.deobfuscationRender?.key === key;
        if (sameOwner && container.deobfuscationRender?.view === view && view) {
          // Native `toggle` events are queued; preserve the actual disclosure
          // state even if a page/control action runs before that event arrives.
          for (const details of container.querySelectorAll('details')) {
            const section = details.querySelector('summary')?.dataset.deobControl?.replace(/^disclosure-/, '');
            if (section) view.open[section] = details.open;
          }
        }
        const focused = sameOwner && container.contains(document.activeElement) ? document.activeElement?.dataset?.deobControl : null;
        const scroller = container.closest('.debug-panes') ?? container;
        const scroll = sameOwner ? scroller.scrollTop : 0;
        const snippetScroll = sameOwner && container.deobfuscationRender?.view === view && container.deobfuscationRender?.change === view?.change
          ? [...container.querySelectorAll('pre')].map(node => [node.dataset.deobControl, node.scrollTop, node.scrollLeft]) : [];
        // Only small view metadata is retained by the DOM. Source bytes stay in
        // the bounded analysis cache and event handlers receive descriptors only.
        container.deobfuscationRender = {key, view, stamp, change: view?.change};
        const reference = {...sourceReference(target), deobfuscationAssumption: Boolean(state.deobfuscationAssumeIntrinsics)}, nodes = [];
        if (request?.status === 'loading') {
          const status = textElement('p', 'deobfuscation-notice', `${payload ? 'Reanalyzing' : 'Analyzing source without executing it'}… ${elapsed} s. The whole artifact is analyzed; Cancel stops the worker.${payload ? ' Last successful report remains below.' : ''}`);
          status.setAttribute('role', 'status'); nodes.push(status);
          nodes.push(deobfuscationButton('cancel', 'Cancel analysis', cancelDeobfuscation.bind(null, reference, request)));
        } else if (['error', 'cancelled'].includes(request?.status)) {
          const status = textElement('p', 'deobfuscation-notice', `${request.error}${payload ? ' Last successful report remains below.' : ''}`);
          status.setAttribute('role', 'status'); nodes.push(status);
          nodes.push(deobfuscationButton('retry', 'Retry analysis', retryDeobfuscation.bind(null, reference)));
        } else if (payload) {
          nodes.push(deobfuscationButton('reanalyze', 'Reanalyze', retryDeobfuscation.bind(null, reference)));
        }
        if (!payload || !view || !inspection) {
          nodes.push(textElement('p', 'deobfuscation-note', payload ? 'This retained report has no validated change-inspection metadata. Retry analysis to inspect exact ranges.' : 'No successful analysis is loaded for this source.'));
        } else {
          const analysis = payload.analysis, summary = analysis.representation ?? {};
          const changes = inspection.changes;
          nodes.push(textElement('strong', 'deobfuscation-title', `Static cleanup · ${changes.length ? `${changes.length} changed ${changes.length === 1 ? 'span' : 'spans'}` : 'No safe rewrites found'}`));
          nodes.push(deobfuscationRow('Bytes', `${formatByteSize(inspection.originalBytes)} → ${formatByteSize(inspection.derivedBytes)}`));
          nodes.push(deobfuscationRow('Source', `Captured artifact ${target.artifact_id}`));
          nodes.push(deobfuscationRow('Original SHA-256', analysis.source.sha256));
          nodes.push(deobfuscationRow('Cleaned SHA-256', inspection.derivedSha256));
          nodes.push(textElement('p', 'deobfuscation-note', 'Original bytes are unchanged. Cleanup runs locally without executing the input or uploading it to a third-party service. SHA-256 identifies each complete UTF-8 text, not its preview. Static reconstruction does not prove equivalent runtime behavior. Pretty printing is a separate display layer.'));
          nodes.push(textElement('p', 'deobfuscation-notice', 'Recovery is partial in scope: unsupported decoding and runtime-dependent behavior remain unresolved. No safe rewrites does not mean the source is unobfuscated.'));
          if (summary.truncated || payload.representation.truncated) nodes.push(textElement('p', 'deobfuscation-notice', 'Partial result: a transformation budget was reached. Unreduced source remains.'));
          if (!inspection.byteRanges) nodes.push(textElement('p', 'deobfuscation-notice', 'Legacy code-point map. Exact UTF-8 change inspection is unavailable for this report.'));
          if (inspection.synthetic) nodes.push(textElement('p', 'deobfuscation-note', `${countText(inspection.synthetic, 'synthetic insertion segment is', 'synthetic insertion segments are')} separate from replacement spans. Verbatim segments preserve identical source slices.`));
          if (changes.length && inspection.byteRanges) {
            view.change = Math.max(0, Math.min(view.change, changes.length - 1));
            const change = changes[view.change], wire = payload.representation.segments[change.index];
            const controls = document.createElement('div'); controls.className = 'deobfuscation-controls';
            controls.append(deobfuscationButton('change-previous', 'Previous change', updateDeobfuscationView.bind(null, reference, view, 'changes', -1), view.change === 0));
            const position = textElement('span', 'deobfuscation-change-position', `Change ${view.change + 1} of ${changes.length}`);
            position.setAttribute('role', 'status'); position.tabIndex = -1; position.dataset.deobControl = 'change-position'; controls.append(position);
            controls.append(deobfuscationButton('change-next', 'Next change', updateDeobfuscationView.bind(null, reference, view, 'changes', 1), view.change + 1 === changes.length));
            nodes.push(controls);
            for (const [label, text, start, end, byteStart, byteEnd] of [
              ['Original', payload.original_source, change.original_start, change.original_end, wire.original_start, wire.original_end],
              ['Derived', payload.representation.text, change.derived_start, change.derived_end, wire.derived_start, wire.derived_end],
            ]) {
              const block = document.createElement('section'); block.className = 'deobfuscation-snippet';
              block.append(textElement('strong', '', `${label} · UTF-8 [${byteStart}, ${byteEnd})`));
              let limit = Math.min(end, start + 2048);
              if (limit < end && /[\uD800-\uDBFF]/.test(text[limit - 1])) limit--;
              const code = textElement('pre', '', text.slice(start, limit));
              code.tabIndex = 0; code.dataset.deobControl = `snippet-${label.toLowerCase()}`;
              code.setAttribute('aria-label', `${label} replacement span`); block.append(code);
              if (limit < end) block.append(textElement('p', 'deobfuscation-note', `Snippet shows ${limit - start} of ${end - start} UTF-16 units. The exact range above covers the full span.`));
              nodes.push(block);
            }
            nodes.push(textElement('p', 'deobfuscation-note', 'Mapped replacement. Per-change rule and assumption details were not provided; the summaries below describe the whole analysis.'));
            const unavailable = target.source_type === 'artifact' ? sourceFactsUnavailable(target, location.protocol) : '';
            nodes.push(deobfuscationButton('reveal', view.revealing ? 'Verifying original bytes…' : 'Reveal original range', revealDeobfuscationChange.bind(null, reference, view), Boolean(view.revealing || unavailable)));
            if (unavailable) nodes.push(textElement('p', 'deobfuscation-note', `Original range navigation: ${unavailable}`));
          }
          const cleanupControls = document.createElement('div'); cleanupControls.className = 'deobfuscation-controls';
          const compare = deobfuscationButton('compare', view.compare ? 'Hide comparison' : 'Compare original / cleaned', toggleStaticCleanupComparison.bind(null, reference, view));
          compare.setAttribute('aria-expanded', String(Boolean(view.compare)));
          cleanupControls.append(compare, deobfuscationButton('discard', 'Discard cleaned result', discardStaticCleanup.bind(null, reference, view)));
          nodes.push(cleanupControls);
          if (view.compare) {
            const comparison = document.createElement('div'); comparison.className = 'static-cleanup-comparison';
            // Both start shortly before the first change: the text ahead of it is the same on each side.
            for (const [label, text, change] of [['Original', payload.original_source, changes[0]?.original_start], ['Cleaned', payload.representation.text, changes[0]?.derived_start]]) {
              let start = Math.max(0, (change ?? 0) - 512);
              if (start && /[\uDC00-\uDFFF]/.test(text[start])) start--;
              let end = Math.min(text.length, start + 8192);
              if (end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1])) end--;
              const whole = !start && end === text.length;
              const block = document.createElement('section'); block.className = 'deobfuscation-snippet';
              block.append(textElement('strong', '', `${label} · ${whole ? 'complete text' : start ? 'preview at the first change' : 'preview from the start'}`));
              const code = textElement('pre', '', text.slice(start, end)); code.tabIndex = 0;
              code.dataset.deobControl = `comparison-${label.toLowerCase()}`;
              code.setAttribute('aria-label', `${label} static cleanup comparison`); block.append(code);
              if (!whole) block.append(textElement('p', 'deobfuscation-note', `Preview shows ${end - start} of ${text.length} UTF-16 units, from unit ${start}. Use the source editor and changed-span inspector for the remaining text.`));
              comparison.append(block);
            }
            nodes.push(comparison);
          }
          if (view.notice) {const notice = textElement('p', 'deobfuscation-notice', view.notice); notice.setAttribute('role', 'status'); nodes.push(notice);}
          const transformations = summary.transformations ?? [];
          const total = transformations.reduce((sum, entry) => sum + entry.count, 0);
          const transformRows = transformations.map(entry => deobfuscationRow(entry.id, `${countText(entry.count, 'rewrite')} · ${entry.detail}`));
          nodes.push(deobfuscationDisclosure(reference, view, 'transformations', `Transformation summary · ${Array.isArray(summary.transformations) ? countText(total, 'reported rewrite') : 'not supplied'}`, transformRows));
          const classificationRows = [deobfuscationRow('Heuristic label', analysis.classification?.label ?? 'unclassified'),
            deobfuscationRow('Meaning', 'Source-shape signals, not a probability or a semantic guarantee.'),
            ...(analysis.classification?.evidence ?? []).map(entry => deobfuscationRow(entry.id, entry.detail))];
          nodes.push(deobfuscationDisclosure(reference, view, 'classification', 'Why this classification', classificationRows));
          const tableRows = (analysis.string_tables ?? []).map(table => deobfuscationRow(`${table.kind} · code-point offset ${table.offset}`,
            `${countText(table.entry_count, 'reported entry', 'reported entries')} · ${(table.encodings ?? []).join(', ')}${table.decoded_preview ? ` · preview: ${table.decoded_preview}` : ''}`));
          nodes.push(deobfuscationDisclosure(reference, view, 'tables', 'Recovered tables', tableRows));
          const limits = [deobfuscationRow('Engine', payload.engine === 'rust-oxc' ? 'Rust / Oxc static rewriting' : 'Legacy lexical analysis'),
            deobfuscationRow('Assumption', analysis.assumptions.length ? 'Standard intrinsics requested. Visible conflicts may suppress the model; this is not evidence of pristine runtime prototypes.' : 'Standard-intrinsics modeling is off.'),
            deobfuscationRow('UI retention', 'The newest analysis is kept whatever its size. Up to 7 earlier ones stay while all of them fit in 64 Mi UTF-16 units of text and 32 MiB of response data; an evicted one is analyzed again on request.'),
            ...(analysis.omissions ?? []).map(message => deobfuscationRow('Unresolved', message))];
          nodes.push(deobfuscationDisclosure(reference, view, 'limits', 'Assumptions and retention', limits));
        }
        container.replaceChildren(...nodes);
        // Rendering clamps the change and page positions, so the stamp is taken again.
        container.deobfuscationRender.stamp = stampOf();
        scroller.scrollTop = scroll;
        for (const node of container.querySelectorAll('pre')) {
          const previous = snippetScroll.find(([key]) => key === node.dataset.deobControl);
          if (previous) {node.scrollTop = previous[1]; node.scrollLeft = previous[2];}
        }
        if (focused) {
          const controls = [...container.querySelectorAll('[data-deob-control]')];
          const neighbor = focused.endsWith('-next') ? focused.replace(/-next$/, '-previous')
            : focused.endsWith('-previous') ? focused.replace(/-previous$/, '-next')
            : ['retry', 'reanalyze'].includes(focused) ? 'cancel' : focused === 'cancel' ? 'retry' : '';
          const control = controls.find(node => node.dataset.deobControl === focused && !node.disabled)
            ?? controls.find(node => node.dataset.deobControl === neighbor && !node.disabled)
            ?? controls.find(node => ['change-position', 'cancel'].includes(node.dataset.deobControl)) ?? container;
          control?.focus({preventScroll: true});
        }
      }
