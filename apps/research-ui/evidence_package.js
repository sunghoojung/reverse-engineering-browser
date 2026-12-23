// Cold-path presentation only. The Rust package reader owns duplicate rejection,
// the closed metadata projection, canonical identity and guarded source reads.
const evidencePackagePageSize = 50;
const evidencePackageResolutions = {
  included: 'Included', outside_selection: 'Outside selection',
  missing_in_retained_source: 'Missing in retained source', not_inspected: 'Not inspected',
  insufficient_identity: 'Unknown identity'
};

function evidencePackageKey(kind, value) {
  const decimal = text => typeof text === 'string' && /^[1-9][0-9]{0,19}$/.test(text) && BigInt(text) <= 18446744073709551615n;
  if (!value || !decimal(value.session_id)) return null;
  if (kind === 'event') {
    if (!decimal(value.sequence_number) || !Number.isSafeInteger(value.process_id) || value.process_id < 1 || value.process_id > 4294967295) return null;
    return {session_id: value.session_id, process_id: value.process_id, sequence_number: value.sequence_number};
  }
  return kind === 'artifact' && decimal(value.artifact_id) ? {session_id: value.session_id, artifact_id: value.artifact_id} : null;
}

function evidencePackageKeyText(kind, key) {
  return key ? kind === 'event'
    ? `session ${key.session_id} / process ${key.process_id} / event ${key.sequence_number}`
    : `session ${key.session_id} / artifact ${key.artifact_id}` : 'Identity unavailable';
}

function evidencePackageSelectionKey(selection) {
  // Object-member order is not identity; the Rust exporter sorts JSON keys.
  return JSON.stringify(['events', 'artifacts'].map(kind => selection[kind].map(key =>
    JSON.stringify(kind === 'events' ? [key.session_id, key.process_id, key.sequence_number] : [key.session_id, key.artifact_id])).sort()));
}

function evidencePackageUnavailable(protocol) {
  return ['http:', 'https:'].includes(protocol) ? '' : protocol === 'reb:'
    ? 'Package export and validation are unavailable in stored-evidence native mode. Open a live workspace or the local browser development UI.'
    : 'Open the local browser development UI for package export and validation.';
}

async function evidencePackageReadBytes(response, maximum, signal) {
  if (!response.body?.getReader) throw new Error('Bounded response reading is unavailable.');
  const reader = response.body.getReader();
  let cancelled = false;
  const cancel = () => {
    if (cancelled) return;
    cancelled = true;
    // A producer's cleanup can remain pending forever. Request ownership and
    // deadlines must not wait for it; cancelling retires pending reader reads.
    void reader.cancel().catch(() => {});
  };
  const checkAbort = () => { if (signal?.aborted) throw new Error('The package response was cancelled.'); };
  signal?.addEventListener('abort', cancel, {once: true});
  try {
    checkAbort();
    // Own each chunk immediately so tiny views cannot retain huge backing
    // stores. With no maximum (Infinity) the whole response is kept.
    const whole = maximum === Infinity, bytes = whole ? null : new Uint8Array(maximum), parts = [];
    let size = 0, chunks = 0;
    while (true) {
      const {done, value} = await reader.read();
      checkAbort();
      if (done) {
        if (!whole) return bytes.subarray(0, size);
        const joined = new Uint8Array(size);
        parts.reduce((at, part) => { joined.set(part, at); return at + part.byteLength; }, 0);
        return joined;
      }
      if (++chunks > 65536 && !whole) throw new Error('The package response exceeded its transport chunk limit.');
      if (!(value instanceof Uint8Array)) throw new Error('The package response contained a non-byte chunk.');
      if (whole) parts.push(value.byteOffset === 0 && value.byteLength === value.buffer.byteLength ? value : value.slice());
      else if (value.byteLength > maximum - size) throw new Error('The package response exceeded its byte limit.');
      else bytes.set(value, size);
      size += value.byteLength;
      // Include empty chunks, and yield so timeout/Cancel tasks can run even if
      // every read is immediately fulfilled by a fragmented producer.
      if (chunks % 256 === 0) { await new Promise(resolve => setTimeout(resolve, 0)); checkAbort(); }
    }
  } catch (error) { cancel(); throw error; }
  finally { signal?.removeEventListener('abort', cancel); reader.releaseLock(); }
}

function evidencePackageValidationResult(value) {
  if (!value || value.protocol_version !== 1 || !['valid', 'invalid', 'unsupported'].includes(value.status) ||
      value.origin !== 'untrusted_input' || value.authenticity !== 'not_established' ||
      value.artifact_bytes !== 'not_present_not_reverified' || !Array.isArray(value.issues) || value.issues.length > 64 ||
      typeof value.issues_truncated !== 'boolean' || !value.checks) return false;
  const checks = ['structure', 'semantic_digest', 'references', 'metadata_profile'];
  if (!checks.every(key => ['passed', 'failed', 'not_run'].includes(value.checks[key])) ||
      !value.issues.every(issue => issue && /^[a-z_]{1,64}$/.test(issue.code) && /^[a-z_]{1,64}$/.test(issue.section) &&
        (issue.index === null || (Number.isSafeInteger(issue.index) && issue.index >= 0)))) return false;
  if (value.package_id !== null && !/^reb-package-v1:sha256:[0-9a-f]{64}$/.test(value.package_id)) return false;
  return value.status !== 'valid' || (value.package_id !== null && !value.issues.length &&
    !value.issues_truncated && checks.every(key => value.checks[key] === 'passed'));
}

function evidencePackageError(status) {
  return ({400: 'The package request was rejected as malformed.',
    404: 'An exact selected identity is unavailable. Refresh the retained view and review the selection.',
    408: 'The request did not reach the local package service in time. No package was saved; retry only when you choose.',
    409: 'Export was refused: a writer may still hold a lease, the source changed, or identities conflict. No writer was stopped. Review the stores before retrying.',
    413: 'A retained source row nests deeper than the 32 levels the package reader parses. No package was produced.',
    422: 'The retained source or artifact integrity check failed. No package was produced.',
    503: 'Package operations are unavailable or busy. Export requires guarded stores from updated writers and safe local files; legacy stores are unsupported. No guard was created.'})[status] || `The local package service returned HTTP ${status}.`;
}

function evidencePackageView(document, validation) {
  // This runs only AFTER the exact original bytes passed the authoritative
  // validator. It is not a second parser/validator or an authentication check.
  if (document?.format !== 'reb-evidence-package' || document.protocol_version !== 1 ||
      document.package_id !== validation.package_id || document.redaction_profile !== 'reb-metadata-only-v1' ||
      !document.coverage || !document.provenance || !document.records ||
      !Array.isArray(document.records.events) || !Array.isArray(document.records.artifacts) ||
      !Array.isArray(document.relationships) || !Array.isArray(document.gaps)) throw new Error('The validated package response is not supported by this view.');
  return document;
}

// No deadline: an operation shows its elapsed seconds until it finishes or
// Cancel aborts it, which stops the local service's work too.
function createEvidencePackageController({getSelection, onChange, protocol, fetcher = fetch}) {
  const model = {status: 'idle', message: '', validation: null, document: null, bytes: null, origin: null, selectionKey: null, revision: 0};
  let generation = 0;
  let active = null;
  const changed = () => { model.revision += 1; onChange(model); };
  const cancel = (message = 'Cancelled. The local service stops the operation; no result was applied.') => {
    if (!active) return;
    generation += 1; clearInterval(active.timer); active.controller.abort(); active = null;
    model.status = 'cancelled'; model.message = message; changed();
  };
  const clear = () => {
    cancel(); generation += 1;
    Object.assign(model, {status: 'idle', message: '', validation: null, document: null, bytes: null, origin: null, selectionKey: null}); changed();
  };
  const run = async (kind, file = null) => {
    if (active) return;
    const unavailable = evidencePackageUnavailable(protocol);
    if (unavailable) { model.status = 'error'; model.message = unavailable; changed(); return; }
    const selection = getSelection();
    if (kind === 'export' && (!selection.events.length && !selection.artifacts.length)) return;
    if (kind === 'file' && (!file || !Number.isSafeInteger(file.size) || file.size < 1)) {
      clear(); model.status = 'error'; model.message = 'Choose one nonempty package file.'; changed(); return;
    }
    const token = ++generation;
    const controller = new AbortController();
    const current = () => generation === token && active?.controller === controller;
    const selectionCurrent = () => kind !== 'export' || evidencePackageSelectionKey(getSelection()) === model.selectionKey;
    const working = kind === 'export' ? 'Reading the exact selection under cooperative stopped-store leases…' : 'Validating the original file bytes with the local service…';
    const started = Date.now();
    const timer = setInterval(() => {
      if (!current()) return;
      model.message = `${working} ${Math.floor((Date.now() - started) / 1000)} s`; changed();
    }, 1000);
    timer?.unref?.();
    active = {controller, timer};
    Object.assign(model, {status: 'loading', message: working,
      validation: null, document: null, bytes: null, origin: kind, selectionKey: kind === 'export' ? evidencePackageSelectionKey(selection) : null}); changed();
    const post = async (operation, bytes, maximum) => {
      const response = await fetcher(`/api/evidence/packages/${operation}`, {method: 'POST', cache: 'no-store',
        headers: {'Content-Type': 'application/json'}, body: bytes, signal: controller.signal});
      if (!current()) return null;
      if (!response.ok) throw new Error(evidencePackageError(response.status));
      const result = await evidencePackageReadBytes(response, maximum, controller.signal);
      return current() ? result : null;
    };
    try {
      let bytes;
      if (kind === 'export') {
        // Only closed composite keys cross this boundary, never event objects.
        const request = new TextEncoder().encode(JSON.stringify({protocol_version: 1, profile: 'reb-metadata-only-v1', selection}));
        bytes = await post('export', request, Infinity);
      } else {
        bytes = new Uint8Array(await file.arrayBuffer());
        if (bytes.byteLength !== file.size) throw new Error('The selected file changed while it was read.');
      }
      if (!current() || !bytes) return;
      if (!selectionCurrent()) { clear(); return; }
      // Do not JSON.parse, stringify, decode/re-encode or otherwise normalize
      // supplied bytes before validation: that would hide duplicate JSON keys.
      const validationBytes = await post('validate', bytes, 64 * 1024);
      if (!current() || !validationBytes) return;
      if (!selectionCurrent()) { clear(); return; }
      const validation = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(validationBytes));
      if (!evidencePackageValidationResult(validation)) throw new Error('The package service returned an unsupported validation response.');
      model.validation = validation;
      if (validation.status === 'valid') {
        const document = evidencePackageView(JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes)), validation);
        if (kind === 'export' && evidencePackageSelectionKey(document.selection) !== model.selectionKey) throw new Error('The exported package did not match the exact selected identities.');
        model.document = document; model.bytes = bytes; model.status = 'ready';
        model.message = kind === 'export' ? 'Selected metadata exported and validated locally. Nothing has been saved yet.' : 'The supplied package is internally consistent untrusted metadata.';
      } else {
        model.status = validation.status; model.message = validation.status === 'invalid' ? 'Invalid package. No evidence was imported.' : 'Unsupported package version or profile. No best-effort interpretation was attempted.';
      }
    } catch (error) {
      if (!current()) return;
      model.status = 'error'; model.message = error instanceof Error ? error.message : 'The local package service is unavailable.';
    } finally {
      if (current()) { clearInterval(timer); active = null; changed(); }
    }
  };
  return {model, cancel, clear, export: () => run('export'), validate: file => run('file', file)};
}

function createEvidencePackagePanel({getContext, protocol = location.protocol}) {
  const host = document.querySelector('#evidence-package-panel');
  const scope = host.querySelector('[data-package-scope]');
  const candidates = host.querySelector('[data-package-candidates]');
  const selectionSummary = host.querySelector('[data-package-selection]');
  const selectionList = host.querySelector('[data-package-selected]');
  const notice = host.querySelector('[data-package-notice]');
  const report = host.querySelector('[data-package-report]');
  const file = host.querySelector('[data-package-file]');
  const exportButton = host.querySelector('[data-package-export]');
  const validateButton = host.querySelector('[data-package-validate]');
  const cancelButton = host.querySelector('[data-package-cancel]');
  const downloadButton = host.querySelector('[data-package-download]');
  const copyButton = host.querySelector('[data-package-copy]');
  const saveNote = host.querySelector('[data-package-save-note]');
  const nativeShell = document.documentElement.classList.contains('native-shell');
  let copying = false;
  const selected = {events: new Map(), artifacts: new Map()};
  let contextKey = null;
  let page = 0;
  let rows = [];
  let signature = null;
  let visible = false;
  let viewRevision = 0;
  let selectionSignature = null;
  // The stored range the investigation view shows, or null for the newest records.
  let rangeEvents = null;
  // The array the candidates were last listed from. A refresh replaces the
  // catalog and the event window when they change and appends to the catalog
  // otherwise, so the same array at the same length lists the same identities.
  let listed = null;
  const getSelection = () => ({events: [...selected.events.values()], artifacts: [...selected.artifacts.values()]});
  const node = (tag, text, className = '') => { const element = document.createElement(tag); element.textContent = text; element.className = className; return element; };
  const button = (text, action) => { const element = node('button', text, 'secondary-button'); element.type = 'button'; element.addEventListener('click', action); return element; };
  const paragraph = text => node('p', text, 'package-note');
  const facts = entries => {
    const list = node('dl', '', 'package-facts');
    entries.forEach(([label, value]) => list.append(node('dt', label), node('dd', String(value)))); return list;
  };
  const paged = (title, entries) => {
    const disclosure = node('details', '', 'package-disclosure');
    disclosure.append(node('summary', `${title} · ${entries.length}`));
    const list = node('ol', '', 'package-report-rows');
    const toolbar = node('div', '', 'package-toolbar');
    const label = node('span', ''); let start = 0;
    const render = () => {
      list.replaceChildren(...entries.slice(start, start + evidencePackagePageSize).map(text => node('li', text)));
      label.textContent = entries.length ? `${start + 1}–${Math.min(start + evidencePackagePageSize, entries.length)} of ${entries.length}` : 'No records';
      previous.disabled = start === 0; next.disabled = start + evidencePackagePageSize >= entries.length;
    };
    const previous = button('Previous', () => { start = Math.max(0, start - evidencePackagePageSize); render(); });
    const next = button('Next', () => { start += evidencePackagePageSize; render(); });
    previous.setAttribute('aria-label', `Previous ${title.toLowerCase()}`); next.setAttribute('aria-label', `Next ${title.toLowerCase()}`);
    toolbar.append(previous, label, next); disclosure.append(list, toolbar); render(); return disclosure;
  };
  const renderReport = model => {
    report.replaceChildren();
    const validation = model.validation;
    if (validation) {
      report.append(facts(Object.entries(validation.checks).map(([name, value]) => [name.replaceAll('_', ' '), value])));
      if (validation.issues.length) report.append(paged('Validation issues', validation.issues.map(issue => `${issue.section} · ${issue.code}${issue.index === null ? '' : ` · index ${issue.index}`}`)));
      if (validation.issues_truncated) report.append(paragraph('Additional validation issues were omitted by the service limit.'));
    }
    const value = model.document;
    if (!value) return;
    report.append(node('h3', 'Package coverage'), paragraph('Valid means internally consistent untrusted metadata. Authenticity, full recording, artifact bytes and equivalence are not established.'),
      facts([['Package ID', value.package_id], ['Profiles', `${value.serialization_profile} / ${value.redaction_profile} / ${value.semantics_profile}`], ['Source', model.origin === 'export' ? 'This explicit local guarded export' : 'Supplied file; exporter claims are untrusted'],
        ['Consistency', model.origin === 'export' ? 'Cooperative stopped-store export; supported writers only' : `Unverified claim: ${value.provenance.consistency}`],
        ['Producer and browser build', 'Unknown historical facts'], ['Capture configuration / authorization', 'Unknown / not attested'],
        ['Observer regime', 'Probe sites, execution tier, forced mode, mutation, serialization and measured overhead: unknown'],
        ['Epochs and context', 'Document, execution-context and catalog epochs: unknown. Recorded IDs are shown below when present; they do not identify the currently active page.'],
        ['API completion coverage', 'Markers only. Return, throw, WASM trap, reentry and Promise settlement were not recorded.']]));
    for (const kind of ['events', 'artifacts']) {
      const section = value.coverage[kind];
      report.append(node('h4', kind === 'events' ? 'Native events' : 'Artifacts'), facts([
        ['Selected metadata', `${section.selected_count} · ${section.selection_state.replaceAll('_', ' ')}`],
        ['Retained-source scan', `${section.source_scan.replaceAll('_', ' ')}${model.origin === 'file' ? ' (unverified exporter claim)' : ''}`],
        ['Capture coverage', section.capture_state === 'partial' ? 'Partial: scoped loss observations' : 'Unknown'],
        ['Limitations', section.limitations.map(text => text.replaceAll('_', ' ')).join(', ')]]));
    }
    report.append(paragraph('A complete retained-source scan is not a complete recording. Empty, disconnected or absent records do not establish disabled, expired, evicted or filtered capture.'),
      paragraph(`Outside this metadata profile: ${value.coverage.excluded_sections.map(text => text.replaceAll('_', ' ')).join(', ')}. Payloads, URLs, headers, cookies, bodies and hook values are never exported.`));
    const counts = Object.keys(evidencePackageResolutions).map(resolution => [evidencePackageResolutions[resolution], value.relationships.filter(row => row.resolution === resolution).length]);
    report.append(node('h4', 'Reference coverage'), facts(counts), paragraph('Included targets are selected. Outside selection means retained but omitted. Missing means absent from the scanned retained source. Not inspected and unknown identity cannot establish absence.'));
    const drops = value.gaps.filter(gap => gap.kind === 'queue_drop_marker');
    const holes = value.gaps.filter(gap => gap.kind === 'sequence_discontinuity');
    report.append(node('h4', 'Loss observations'), facts([['Native queue-drop markers', `${countText(drops.length, 'record')}; counts may be unknown`], ['Sequence discontinuities', countText(holes.length, 'range')]]),
      paragraph('Queue-drop counts and sequence holes can overlap. They are never added as a unique lost-event total. Sparse selection alone does not create sequence gaps.'));
    report.append(paged('Event metadata', value.records.events.map(event => `${evidencePackageKeyText('event', event.key)} · time ${event.monotonic_time_ns} ns (monotonic) · ${event.category}/${event.type} · ${event.operation ?? 'No recognized API operation'} · marker seen; outcome not recorded; placement unknown · navigation ${event.navigation_id}; frame ${event.frame_id}; thread ${event.thread_id}; tab ${event.tab_id ?? 'unknown'}; browser context ${event.browser_context_id_high === null ? 'unknown' : `${event.browser_context_id_high}:${event.browser_context_id_low}`}`)),
      paged('Artifact metadata', value.records.artifacts.map(artifact => `${evidencePackageKeyText('artifact', artifact.key)} · ${artifact.kind} · ${countText(artifact.byte_size, 'byte')} · SHA-256 ${artifact.sha256} · navigation ${artifact.navigation_id}; frame ${artifact.frame_id}; execution context ${artifact.execution_context_id ?? 'unknown'}; capture origin ${artifact.capture_origin} · content omitted; ${model.origin === 'file' ? 'export-time verification is an untrusted claim' : 'bytes verified at this export'}`)),
      paged('References', value.relationships.map(row => `${evidencePackageKeyText(row.from_kind, row.from_key)} → ${row.relation.replaceAll('_', ' ')} → ${evidencePackageKeyText(row.to_kind, row.to_key)} · ${evidencePackageResolutions[row.resolution]}`)),
      paged('Gaps', value.gaps.map(gap => gap.kind === 'queue_drop_marker'
        ? `Native queue drop · session ${gap.session_id} / process ${gap.process_id} / anchor ${gap.anchor_sequence} · count ${gap.reported_dropped_count ?? 'unknown'} · occurrences ${gap.occurrences}`
        : gap.kind === 'sequence_discontinuity' ? `Sequence gap · session ${gap.session_id} / process ${gap.process_id} · ${gap.first_missing_sequence}–${gap.last_missing_sequence}`
          : gap.kind === 'creator_identity_incomplete' ? `Unknown creator identity · ${evidencePackageKeyText('artifact', gap.artifact_key)} · creator sequence ${gap.creator_event_id}`
            : `Missing retained reference · ${evidencePackageKeyText(gap.from_kind, gap.from_key)} → ${evidencePackageKeyText(gap.to_kind, gap.to_key)}`)));
  };
  const renderStatus = model => {
    const unavailable = evidencePackageUnavailable(protocol);
    const cancelOwnedFocus = document.activeElement === cancelButton;
    notice.textContent = unavailable || model.message || 'Select identities to export, or choose a file to validate locally.';
    notice.dataset.kind = model.status; cancelButton.hidden = model.status !== 'loading';
    exportButton.disabled = Boolean(unavailable) || model.status === 'loading' || (!selected.events.size && !selected.artifacts.size);
    validateButton.disabled = Boolean(unavailable) || model.status === 'loading' || !file.files?.length;
    file.disabled = Boolean(unavailable) || model.status === 'loading';
    downloadButton.disabled = !model.bytes || nativeShell;
    saveNote.textContent = nativeShell
      ? 'Download is unavailable in the native app. Copy validated metadata explicitly, or use the local browser development UI to download the original bytes. Clipboard availability depends on this web view.'
      : 'Download saves the exact validated bytes only when you click. Copy puts JSON text on the clipboard only when you click.';
    copyButton.disabled = !model.bytes || copying; renderReport(model);
    if (cancelOwnedFocus && model.status !== 'loading') (model.origin === 'file' ? validateButton : exportButton).focus({preventScroll: true});
  };
  const controller = createEvidencePackageController({getSelection, protocol, onChange: renderStatus});
  const renderSelection = () => {
    selectionSummary.textContent = `${selected.events.size} ${selected.events.size === 1 ? 'event' : 'events'} · ${selected.artifacts.size} ${selected.artifacts.size === 1 ? 'artifact' : 'artifacts'} selected`;
    exportButton.disabled = Boolean(evidencePackageUnavailable(protocol)) || controller.model.status === 'loading' || (!selected.events.size && !selected.artifacts.size);
    // Keep every selected identity inspectable even when its original row leaves
    // the retained window or another candidate page/view is visible.
    const labels = ['events', 'artifacts'].flatMap(kind => [...selected[kind].values()].map(key => evidencePackageKeyText(kind.slice(0, -1), key)));
    const nextSignature = JSON.stringify(labels);
    if (selectionSignature !== nextSignature) {
      selectionSignature = nextSignature; selectionList.replaceChildren(paged('Selected identities', labels));
    }
  };
  const renderCandidates = () => {
    page = Math.min(page, Math.max(0, Math.ceil(rows.length / evidencePackagePageSize) - 1));
    const start = page * evidencePackagePageSize;
    const focused = candidates.contains(document.activeElement) ? document.activeElement.dataset.packageKey : null;
    const scrollTop = candidates.scrollTop;
    candidates.replaceChildren(...rows.slice(start, start + evidencePackagePageSize).map(row => {
      const label = node('label', '', 'package-candidate');
      const input = document.createElement('input'); input.type = 'checkbox'; input.checked = selected[row.kind].has(row.id); input.dataset.packageKey = row.id;
      input.addEventListener('change', () => {
        const map = selected[row.kind];
        controller.clear();
        if (input.checked) map.set(row.id, row.key); else map.delete(row.id);
        renderSelection();
      });
      label.append(input, node('span', row.label)); return label;
    }));
    if (focused) {
      const input = [...candidates.querySelectorAll('input')].find(value => value.dataset.packageKey === focused);
      (input ?? candidates).focus({preventScroll: true});
    }
    candidates.scrollTop = scrollTop;
    host.querySelector('[data-package-page]').textContent = rows.length ? `${start + 1}–${Math.min(start + evidencePackagePageSize, rows.length)} of ${rows.length}` : 'No selectable identities in this view';
    host.querySelector('[data-package-previous]').disabled = page === 0;
    host.querySelector('[data-package-next]').disabled = start + evidencePackagePageSize >= rows.length;
    renderSelection();
  };
  const sync = () => {
    const context = getContext();
    if (contextKey !== context.requestId) {
      contextKey = context.requestId; selected.events.clear(); selected.artifacts.clear(); page = 0; signature = null; listed = null; controller.clear();
    }
    if (!visible) return;
    const source = scope.value === 'artifacts' ? context.artifacts
      : scope.value === 'retained' ? rangeEvents ?? context.events : context.requestEvents ?? [];
    const describe = () => {
      host.querySelector('[data-package-context]').textContent = `${countText(rows.length, 'selectable key')} in this view. ${scope.value === 'artifacts' ? 'Every descriptor of the loaded artifact catalog.'
        : scope.value === 'request' ? 'The native records of the selected request.' : rangeEvents ? 'The stored range the investigation view shows.'
          : context.eventsLimited ? 'The newest stored records; Earlier and Oldest in the investigation view list older ones.' : 'Every stored record.'}`;
    };
    if (listed?.source === source && listed.length === source.length && listed.scope === scope.value) { describe(); return; }
    listed = {source, length: source.length, scope: scope.value};
    const next = new Map();
    for (const value of source) {
      const kind = scope.value === 'artifacts' ? 'artifact' : 'event';
      if (kind === 'event' && (![2, 3].includes(value.protocol_version) || value.type === 'gap')) continue;
      const key = evidencePackageKey(kind, value); if (!key) continue;
      const id = `${kind}:${JSON.stringify(key)}`;
      next.set(id, {id, key, kind: `${kind}s`, label: `${evidencePackageKeyText(kind, key)} · ${kind === 'event' ? `${value.category}/${value.type}${value.type === 'api_call' ? ' · API marker seen; outcome unrecorded' : ''}` : `${value.kind} · ${countText(value.byte_size, 'byte')}`}`});
    }
    const newSignature = JSON.stringify([scope.value, [...next.values()].map(row => [row.id, row.label])]);
    if (signature !== newSignature) { signature = newSignature; rows = [...next.values()]; renderCandidates(); }
    describe();
  };
  scope.addEventListener('change', () => { page = 0; signature = null; listed = null; sync(); });
  host.querySelector('[data-package-previous]').addEventListener('click', () => { page -= 1; renderCandidates(); });
  host.querySelector('[data-package-next]').addEventListener('click', () => { page += 1; renderCandidates(); });
  host.querySelector('[data-package-clear]').addEventListener('click', () => { controller.clear(); selected.events.clear(); selected.artifacts.clear(); renderCandidates(); });
  const start = operation => {
    const pending = operation();
    if (controller.model.status === 'loading') cancelButton.focus({preventScroll: true});
    return pending;
  };
  exportButton.addEventListener('click', () => start(() => controller.export()));
  validateButton.addEventListener('click', () => start(() => controller.validate(file.files?.[0])));
  file.addEventListener('change', () => { controller.clear(); renderStatus(controller.model); });
  cancelButton.addEventListener('click', () => controller.cancel());
  downloadButton.addEventListener('click', () => {
    if (!controller.model.bytes || downloadButton.disabled) return;
    const url = URL.createObjectURL(new Blob([controller.model.bytes], {type: 'application/json'}));
    const link = document.createElement('a'); link.href = url; link.download = 'selected.reb-evidence.json'; link.hidden = true;
    document.body.append(link); link.click(); link.remove(); setTimeout(() => URL.revokeObjectURL(url), 1000);
    notice.textContent = 'Download requested for the exact validated metadata bytes. Check your browser downloads for completion.';
  });
  copyButton.addEventListener('click', async () => {
    const bytes = controller.model.bytes; if (!bytes || copying || copyButton.disabled) return;
    const revision = controller.model.revision, view = viewRevision;
    copying = true; copyButton.disabled = true;
    try {
      await navigator.clipboard.writeText(new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(bytes));
      if (visible && view === viewRevision && revision === controller.model.revision) notice.textContent = 'Validated metadata copied to the clipboard.';
    } catch {
      if (visible && view === viewRevision && revision === controller.model.revision) notice.textContent = 'Clipboard access was unavailable. The validated package remains visible.';
    } finally { copying = false; copyButton.disabled = !controller.model.bytes; }
  });
  host.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || controller.model.status !== 'loading') return;
    event.preventDefault(); event.stopPropagation(); controller.cancel(); (controller.model.origin === 'file' ? validateButton : exportButton).focus({preventScroll: true});
  });
  renderStatus(controller.model); renderSelection();
  return {sync, controller, setVisible(value) { if (visible !== value) viewRevision += 1; visible = value; if (!value) controller.cancel(); sync(); },
    setRange(events) { if (rangeEvents === events) return; rangeEvents = events; if (scope.value === 'retained') page = 0; listed = null; sync(); }};
}

function createEvidenceWorkspace({getContext, packagePanel, onTrace, onRequest, onSource, canOpenSource, comparisonApi = globalThis.RebEvidenceComparison, protocol = location.protocol, fetcher = (input, init) => fetch(input, init)}) {
  const find = id => document.querySelector(`#${id}`);
  const host = find('evidence-investigation'), list = find('evidence-rows'), inspector = find('evidence-inspector');
  const search = find('evidence-search'), scope = find('evidence-scope'), notice = find('evidence-workspace-notice');
  const layout = host.querySelector('.evidence-investigation-layout');
  const toggle = find('evidence-package-toggle'), packageHost = find('evidence-package-mode');
  const paneTabs = [...host.querySelectorAll('button[data-evidence-pane]')];
  const rangeBar = find('evidence-range'), rangeLabel = find('evidence-range-label');
  const rangeButtons = {oldest: find('evidence-range-oldest'), earlier: find('evidence-range-earlier'), later: find('evidence-range-later'), newest: find('evidence-range-newest')};
  // null shows the newest window, which each poll replaces. Otherwise one page
  // of older stored records, read by cursor and held until the researcher moves.
  let range = null, rangeRead = null, rangeNotice = '';
  let visible = false, packages = false, requestKey = undefined, selectedKey = null, page = 0, model = null;
  let listSignature = '', detailSignature = '', filtered = [], pane = 'observations';
  let selectionNotice = '', refreshNotice = '', outsideFilterNotice = false;
  const coverageDetails = find('evidence-coverage-details');
  const comparisonToggle = find('evidence-compare-toggle'), comparisonSection = find('evidence-comparison-section');
  const comparisonHost = find('evidence-comparison-panel'), comparisonClose = find('evidence-comparison-close');
  let comparison = null, comparing = false;
  const comparisonUnavailable = !['http:', 'https:'].includes(protocol)
    ? protocol === 'reb:' ? 'Package comparison is unavailable in stored-evidence native mode. Open a live workspace or the local browser development UI.' : 'Open the local browser development UI for package comparison.'
    : !comparisonApi?.mount ? 'Package comparison is unavailable in this application build.' : '';
  find('evidence-comparison-unavailable').textContent = comparisonUnavailable;
  find('evidence-comparison-unavailable').hidden = !comparisonUnavailable;
  function showComparison(value, focus = true) {
    value = Boolean(value && visible && packages);
    if (value && !comparison && !comparisonUnavailable) comparison = comparisonApi.mount(comparisonHost);
    if (!value) comparison?.close();
    comparing = value; comparisonSection.hidden = !value; find('evidence-package-panel').hidden = value;
    comparisonToggle.setAttribute('aria-expanded', String(value));
    packagePanel.setVisible(visible && packages && !value);
    if (focus) {
      packageHost.scrollTop = 0;
      (value ? comparisonHost.querySelector('[data-comparison-side="0"]') ?? comparisonClose : comparisonToggle).focus({preventScroll: true});
    }
  }
  function disposeComparison() {
    showComparison(false, false); comparison?.dispose(); comparison = null;
  }
  comparisonToggle.addEventListener('click', () => showComparison(!comparing));
  comparisonClose.addEventListener('click', () => showComparison(false));
  comparisonSection.addEventListener('keydown', event => {
    if (event.key !== 'Escape') return;
    event.preventDefault(); event.stopPropagation();
    if (comparison?.controller.model.busy) {
      comparison.close(); comparisonHost.querySelector('[data-comparison-action="compare"]').focus({preventScroll: true});
    } else showComparison(false);
  });
  const node = (tag, text = '', className = '') => {const result = document.createElement(tag); result.textContent = String(text); result.className = className; return result;};
  const button = (label, action, key) => {const result = node('button', label, 'secondary-button'); result.type = 'button'; if (key) result.dataset.evidenceAction = key; result.addEventListener('click', action); return result;};
  const renderNotice = () => {notice.textContent = [refreshNotice, rangeNotice, selectionNotice].filter(Boolean).join(' '); notice.hidden = !notice.textContent;};
  // The records in view: the poll's newest window, or the range read by cursor.
  // What a request's records name but the view lacks comes from its own read, and
  // from the newest window while an older range is shown.
  const requestReader = createEvidenceRequestReader({fetcher, onChange: () => { if (visible) sync(); }});
  let requestRead = null;
  const viewContext = () => {
    const context = getContext();
    const outsideEvents = [...(requestRead?.events ?? []), ...(range ? context.events ?? [] : [])];
    return range ? {...context, events: range.events, eventsLimited: true, outsideEvents} : {...context, outsideEvents};
  };
  function renderRange(context) {
    const end = context.storeEnd ?? null;
    rangeBar.hidden = !range && !context.nextBefore;
    const reading = rangeRead !== null;
    rangeBar.setAttribute('aria-busy', String(reading));
    if (reading) rangeLabel.textContent = rangeRead.record ? `Finding ${rangeRead.record} in the stored session…` : `Reading ${rangeRead.label} records…`;
    else if (range) rangeLabel.textContent = `${range.start === 0n ? 'Oldest records' : 'Earlier records'} · ${evidenceStoreShare(range.start, range.storeEnd)}–${evidenceStoreShare(range.end, range.storeEnd)} of the stored session`;
    // Only a running capture grows the store; a stored session stays as it is.
    else rangeLabel.textContent = `${context.nextBefore && end ? `Newest records · ${evidenceStoreShare(BigInt(context.nextBefore), BigInt(end))}–100% of the stored session` : 'Every stored record'}${context.mode === 'live' ? ' · updates live' : ''}`;
    // Read before disabling: WebKit moves focus off a disabled button at once.
    const focused = Object.values(rangeButtons).find(item => document.activeElement === item);
    // A move made while another reads supersedes it, so reading disables nothing.
    rangeButtons.oldest.disabled = range ? range.start === 0n : !context.nextBefore;
    rangeButtons.earlier.disabled = range ? range.nextBefore === null : !context.nextBefore;
    rangeButtons.later.disabled = !range;
    rangeButtons.newest.disabled = !range;
    // A button that a move disabled must not leave focus on the page body.
    if (focused?.disabled) (Object.values(rangeButtons).find(item => !item.disabled) ?? list).focus({preventScroll: true});
  }
  // One read at a time; a newer move or a return to the newest window supersedes it.
  async function moveRange(direction) {
    rangeRead?.controller.abort();
    rangeNotice = '';
    if (direction === 'newest') {rangeRead = null; showRange(null); return;}
    const context = getContext();
    const cursor = direction === 'oldest' ? {after: '0'} : direction === 'later' ? {after: String(range.end)}
      : {before: range ? range.nextBefore : context.nextBefore};
    const read = {controller: new AbortController(), label: direction === 'later' ? 'later' : direction === 'oldest' ? 'the oldest' : 'earlier'};
    rangeRead = read; renderRange(context);
    try {
      const next = evidenceRangeOf(await evidenceEventPage({...cursor, limit: String(EVIDENCE_RANGE_LIMIT)}, {fetcher, signal: read.controller.signal}));
      if (rangeRead !== read) return;
      rangeRead = null;
      // A read that reaches the end of the store holds what the newest window shows, live.
      showRange(next.end >= BigInt(getContext().storeEnd ?? next.storeEnd) ? null : next);
    } catch (error) {
      if (rangeRead !== read) return;
      rangeRead = null;
      rangeNotice = `The ${read.label} records could not be read: ${error?.message ?? error}. The view is unchanged.`;
      renderNotice(); renderRange(getContext());
    }
  }
  function showRange(next) {
    range = next; page = 0; listSignature = '';
    // The package view lists the same records, so an older range can be exported.
    packagePanel.setRange(next?.events ?? null);
    const kept = selectedKey;
    sync();
    // Moving through the store is not an eviction, so no notice says so.
    if (kept && selectedKey !== kept) message('');
    list.scrollTop = 0;
  }
  for (const [direction, item] of Object.entries(rangeButtons)) item.addEventListener('click', () => moveRange(direction));
  const message = (text, outside = false) => {selectionNotice = text; outsideFilterNotice = outside; renderNotice();};
  const facts = entries => {
    const dl = node('dl', '', 'evidence-record-facts');
    for (const [label, value] of entries) {
      const dd = value instanceof Node ? node('dd') : node('dd', value);
      if (value instanceof Node) dd.append(value);
      dl.append(node('dt', label), dd);
    }
    return dl;
  };
  // When it was recorded: session-relative, and from the selected request's
  // start for that request's own records. The exact ns is in Provenance.
  const recordedTime = (event, row) => {
    const time = node('span', '', 'evidence-recorded-time');
    time.append(RebEvidenceChips.timeButton(event.monotonic_time_ns));
    const start = row.group === 'request' ? evidenceRequestStart(model.request) : null;
    if (start !== null && String(start) !== event.monotonic_time_ns) {
      time.append(node('span', ' · ', 'evidence-time-separator'), RebEvidenceChips.timeButton(event.monotonic_time_ns, {relativeTo: {ns: start, label: 'request start'}}), node('span', ' after request start', 'evidence-time-relation'));
    }
    return time;
  };
  const setPane = (value, focus = false) => {
    pane = value; layout.dataset.evidencePane = value;
    for (const tab of paneTabs) {const active = tab.dataset.evidencePane === value; tab.setAttribute('aria-selected', String(active)); tab.tabIndex = active ? 0 : -1;}
    if (focus) (value === 'detail' ? inspector : list.querySelector('[aria-current="true"]') ?? list).focus({preventScroll: true});
  };
  // One stored record by exact identity, wherever in the session it is: the view
  // that already holds it, else the range read around it. Nothing on screen
  // changes until the record is found, accepted and still wanted.
  async function openRecord(identity, {accept = () => true, still = () => true, reveal = null, saved = false, around = false} = {}) {
    const key = evidenceEventKey(identity);
    if (!key) return {status: 'unavailable', message: 'This record has no exact identity.'};
    const name = `event ${identity.sequence_number} of process ${identity.process_id}`;
    const ambiguous = {status: 'ambiguous', message: `More than one stored record is ${name}. Nothing was chosen.`};
    rangeRead?.controller.abort(); rangeRead = null;
    let next = range, event = null;
    const current = evidenceObservationModel(viewContext()), row = current.rows.find(candidate => candidate.key === key);
    if (row?.duplicate) return ambiguous;
    if (row && (row.inRange || !around)) event = current.sources.get(key);
    else if (range) {
      const newest = (getContext().events ?? []).filter(value => value?.type !== 'gap' && evidenceEventKey(value) === key);
      if (newest.length > 1) return ambiguous;
      if (newest.length) {event = newest[0]; next = null;}
    }
    if (!event) {
      const read = {controller: new AbortController(), record: name};
      rangeRead = read; renderRange(getContext());
      try {
        const options = {fetcher, signal: read.controller.signal};
        const {found, unreadable} = await readEvidenceRecord(identity, options);
        if (rangeRead !== read) return {status: 'superseded', message: ''};
        if (!found.length) {
          return {status: 'missing', message: `${name[0].toUpperCase()}${name.slice(1)} is not in the stored session${unreadable ? `, and ${countText(unreadable, 'damaged line')} could not be read` : ''}.`};
        }
        next = await readEvidenceRangeAt(found[0].end, options);
        if (rangeRead !== read) return {status: 'superseded', message: ''};
        const held = next.events.filter(value => value?.type !== 'gap' && evidenceEventKey(value) === key);
        if (held.length !== 1) return held.length ? ambiguous : {status: 'changed', message: `The stored session changed while ${name} was read.`};
        event = held[0];
        // The newest window shows the same records live, once it is known to hold this one.
        if (next.end >= BigInt(getContext().storeEnd ?? next.storeEnd) && (getContext().events ?? []).some(value => evidenceEventKey(value) === key)) next = null;
      } catch (error) {
        if (rangeRead !== read) return {status: 'superseded', message: ''};
        return {status: 'unavailable', message: `${name[0].toUpperCase()}${name.slice(1)} could not be read: ${error?.message ?? error}.`};
      } finally {
        if (rangeRead === read) {rangeRead = null; renderRange(getContext());}
      }
    }
    if (!still()) return {status: 'superseded', message: ''};
    if (!accept(event)) return {status: 'changed', message: `${name[0].toUpperCase()}${name.slice(1)} no longer matches what was saved.`};
    reveal?.();
    if (packages) showPackages(false, false);
    rangeNotice = '';
    if (next !== range) showRange(next); else sync();
    // A link shows its record in the list. A saved pin keeps the filter and says when the record is outside it.
    if (!saved && !filtered.some(candidate => candidate.key === key)) {
      if (model.rows.some(candidate => candidate.key === key && candidate.group === 'unlinked')) {scope.value = 'all'; rebuild();}
    }
    setPane('detail'); select(key, true);
    if (saved) {
      const outside = !filtered.some(candidate => candidate.key === key);
      message(outside ? 'The saved observation is outside the current filter. The pin preserves no request association.'
        : 'Opened an exact saved observation. Request relationships describe the current retained context.', outside);
    }
    // A screen change focuses its Back button on the next frame; the record is what was asked for.
    if (reveal) requestAnimationFrame(() => {if (visible && !packages && selectedKey === key) focusSelected();});
    return {status: 'opened', message: ''};
  }
  // Links inside this screen: a record's parent, or the range around a request
  // record that was read by its IDs.
  async function openLinked(identity, options) {
    const opened = await openRecord(identity, options);
    if (opened.message) message(`${opened.message} The view is unchanged.`);
  }
  function openAround(key) {
    const [session_id, process_id, sequence_number] = key.split(':');
    return openLinked({session_id, process_id: Number(process_id), sequence_number}, {around: true});
  }
  // The filter covers the records in view, so an artifact ID it does not match is looked up in the whole session.
  async function findArtifact(id) {
    rangeRead?.controller.abort();
    const read = rangeRead = {controller: new AbortController(), record: `artifact ${id}`};
    rangeNotice = ''; renderRange(getContext());
    let record = null, failure = '';
    try {record = await readArtifactRecord(id, {fetcher, signal: read.controller.signal});}
    catch (error) {failure = String(error?.message ?? error);}
    if (rangeRead !== read) return;
    rangeRead = null; renderRange(getContext());
    if (record) await openLinked(record);
    else message(failure ? `Artifact ${id} could not be looked up: ${failure}. The view is unchanged.` : `No stored record names artifact ${id}.`);
  }
  const relation = row => row.duplicate ? 'Ambiguous identity' : row.group === 'request' ? 'Native request record'
    : row.group === 'parent' ? 'Recorded parent relationship'
      : row.group === 'context' ? 'Same context · correlation only' : 'No recorded request relationship';
  // Operation markers are titled by their captured text; other titles are labels.
  const titleClass = row => ['api_call', 'property_read'].includes(row.event.type) && row.payload.encoding === 'UTF-8' && row.payload.text ? 'evidence-captured-title' : '';
  function renderDetail() {
    const row = model.rows.find(candidate => candidate.key === selectedKey);
    const signature = JSON.stringify([row, model.requestKey, canOpenSource()]);
    if (signature === detailSignature) return;
    detailSignature = signature;
    const sameRecord = inspector.dataset.evidenceKey === row?.key;
    const open = sameRecord && inspector.querySelector('details')?.open;
    const focused = inspector.contains(document.activeElement) ? document.activeElement.dataset.evidenceAction : null;
    const top = sameRecord ? inspector.scrollTop : 0;
    inspector.dataset.evidenceKey = row?.key ?? '';
    if (!row) {
      inspector.replaceChildren(node('div', 'Select a recorded observation', 'evidence-detail-empty'), node('p', 'Inspect its operation, captured payload, request relationship and exact artifact reference here.', 'evidence-detail-hint'));
      return;
    }
    const event = row.event;
    const head = node('div', '', 'evidence-detail-head');
    head.append(node('div', `${event.category.replaceAll('_', ' ')} · ${event.type.replaceAll('_', ' ')}`, 'evidence-eyebrow'), node('h2', row.title, titleClass(row)), node('p', relation(row), `evidence-relation evidence-relation-${row.group}`));
    const observation = node('section', '', 'evidence-detail-section');
    observation.append(node('h3', 'What was recorded'));
    const marker = ['api_call', 'property_read'].includes(event.type);
    const decoded = evidenceDecodedFields(model.sources.get(row.key));
    if (decoded.length) observation.append(facts(decoded), node('h4', `Raw ${row.payload.encoding} payload`));
    observation.append(node('div', row.payload.text || 'No inline payload was recorded.', 'evidence-value'));
    observation.append(node('p', marker ? 'An operation marker was seen. Arguments, returned values, exceptions and Promise settlement are not recorded by this marker.'
      : `Bounded ${row.payload.encoding} payload${event.payload_truncated ? ' · truncated at capture' : ''}. This is retained evidence, not reconstructed content.`, 'evidence-detail-hint'));
    if (marker && event.payload_truncated) observation.append(node('p', 'The operation payload was truncated at capture.', 'evidence-detail-hint'));
    observation.append(facts([['Outcome', row.outcome], ['Recorded time', recordedTime(event, row)], ['Observer / placement', 'Unknown']]));
    const source = node('section', '', 'evidence-detail-section'); source.append(node('h3', 'Referenced artifact'));
    if (row.artifact.artifact) {
      const artifact = row.artifact.artifact, card = node('div', '', 'evidence-artifact-card');
      card.append(node('span', artifact.kind.replaceAll('_', ' '), 'evidence-eyebrow'), node('strong', artifact.url || 'Captured artifact'), node('p', `${countText(artifact.byte_size, 'original byte')} · ${artifact.capture_origin?.replaceAll('_', ' ') || 'capture origin unknown'}`));
      const sourceButton = button('Open captured source ↗', () => {
        const current = evidenceObservationModel(viewContext()).rows.find(candidate => candidate.key === selectedKey);
        if (!current || current.key !== row.key || current.duplicate || current.artifact.status !== 'ready' || JSON.stringify(current.artifact.identity) !== JSON.stringify(row.artifact.identity)) {message('The selected event or its exact artifact is no longer unambiguous. No source was opened.'); sync(); return;}
        if (!onSource(current.artifact.identity)) message('The exact source could not be opened. No other artifact or URL was substituted.');
      }, 'source');
      sourceButton.id = 'evidence-open-source';
      const supported = ['javascript', 'wasm', 'source_map', 'response_body', 'wasm_guest_adapter', 'bytecode_buffer'].includes(artifact.kind);
      sourceButton.disabled = row.artifact.status !== 'ready' || row.duplicate || !supported || !canOpenSource();
      card.append(sourceButton); source.append(card);
      if (decoded.some(([name, value]) => name === 'Shared' || name === 'State' && value.endsWith('shared'))) source.append(node('p', 'Identical bytes are stored once: the URL above is the one they were first captured for.', 'evidence-detail-hint'));
      if (artifact.urlTruncated) source.append(node('p', 'Artifact URL display is limited to 2,048 characters. Navigation uses exact identity, never this text.', 'evidence-detail-hint'));
      if (!supported) source.append(node('p', 'This artifact kind has no Sources view.', 'evidence-detail-hint'));
      else if (!canOpenSource()) source.append(node('p', 'Safe source navigation is unavailable in this build. The exact reference is preserved below.', 'evidence-detail-hint'));
    }
    source.append(node('p', row.artifact.message, 'evidence-detail-hint'));
    const connection = node('section', '', 'evidence-detail-section'); connection.append(node('h3', 'Relationship to this request'));
    connection.append(node('p', row.group === 'parent' ? `${row.child ? 'This event names a record linked to this request as its parent.' : 'A retained record names this event as a parent.'} That records a link between native observations; it does not establish how a value was computed.`
      : row.group === 'request' ? networkLifecycleTypes.has(event.type) ? 'This event is part of the selected native request’s recorded lifecycle.' : 'This event describes the selected native request: it names one of the request’s records as its parent.'
        : row.group === 'context' ? 'Session, renderer process, navigation and frame match. No parent or request link was recorded for this observation.' : 'No link to the selected request is established in the records in view.', 'evidence-detail-hint'));
    const actions = node('div', '', 'evidence-record-actions');
    if (model.request) actions.append(button('View request', onRequest, 'request'));
    if (row.parentKey) {
      const parent = model.rows.find(candidate => candidate.key === row.parentKey);
      const [session_id, process_id, sequence_number] = row.parentKey.split(':');
      if (parent?.duplicate) connection.append(node('p', 'More than one record in view has the recorded parent’s identity, so none is chosen.', 'evidence-detail-hint'));
      else {
        if (!parent) connection.append(node('p', `The recorded parent, event ${sequence_number} of process ${process_id}, is not in the records in view. Inspecting it reads the part of the session that holds it.`, 'evidence-detail-hint'));
        actions.append(button('Inspect recorded parent', () => parent ? select(parent.key, true, 'parent') : openLinked({session_id, process_id: Number(process_id), sequence_number}), 'parent'));
      }
    }
    // Read by the request's IDs, not with the range: its neighbors are elsewhere in the session.
    if (!row.inRange) actions.append(button('Show the records around it', () => openAround(row.key), 'around'));
    connection.append(actions);
    const provenance = node('details', '', 'evidence-provenance'); provenance.open = Boolean(open);
    const summary = node('summary', 'Provenance & exact identifiers'); summary.dataset.evidenceAction = 'provenance'; provenance.append(summary);
    provenance.append(facts([['Native event', evidencePackageKeyText('event', evidencePackageKey('event', event))], ['Protocol', event.protocol_version], ['Monotonic (ns)', event.monotonic_time_ns], ['Parent event', event.parent_event_id === '0' ? 'Not recorded' : event.parent_event_id], ['Request', event.request_id === '0' ? 'Not recorded' : event.request_id], ['Navigation / frame', `${event.navigation_id} / ${event.frame_id} (zero means unknown)`], ['Thread', event.thread_id], ['Tab', event.tab_id || 'Unknown'], ['Browser context', browserContextToken(event) || 'Unknown'], ['Artifact', event.artifact_id === '0' ? 'Not recorded' : `${event.session_id} / ${event.artifact_id}`], ['Artifact SHA-256', row.artifact.artifact?.sha256 || 'Unknown'], ['Producer / historical build', 'Unknown']]));
    inspector.replaceChildren(head, observation, source, connection, provenance);
    if (focused) (inspector.querySelector(`[data-evidence-action="${focused}"]`) ?? inspector).focus({preventScroll: true});
    inspector.scrollTop = top;
  }
  function select(key, focus = false, kind = 'observation') {
    if (!model.rows.some(row => row.key === key)) return;
    selectedKey = key;
    const index = filtered.findIndex(row => row.key === key);
    if (index >= 0) page = Math.floor(index / evidenceObservationPage);
    message(index < 0 ? `The selected ${kind} is outside the current filter. Its details remain visible; your filter is unchanged.` : '', index < 0);
    listSignature = ''; renderList(); renderDetail();
    if (focus) focusSelected();
  }
  function focusSelected() {
    const narrowDetail = window.matchMedia('(max-width: 760px)').matches && pane === 'detail';
    const row = !narrowDetail && [...list.querySelectorAll('[data-evidence-key]')].find(candidate => candidate.dataset.evidenceKey === selectedKey);
    (row || inspector).focus({preventScroll: true});
    if (row) row.scrollIntoView({block: 'nearest'});
  }
  function renderList() {
    page = Math.min(page, Math.max(0, Math.ceil(filtered.length / evidenceObservationPage) - 1));
    const start = page * evidenceObservationPage, rows = filtered.slice(start, start + evidenceObservationPage);
    const signature = JSON.stringify([rows, selectedKey, page, rows.length ? null : [search.value, model.limited]]);
    if (signature !== listSignature) {
      listSignature = signature;
      const focused = list.contains(document.activeElement) ? document.activeElement.dataset.evidenceKey : null;
      const top = list.scrollTop, nodes = [];
      for (const [group, name, description] of evidenceRelationshipGroups) {
        const members = rows.filter(row => row.group === group); if (!members.length) continue;
        const section = node('section', '', 'evidence-observation-group');
        const heading = node('h3', `${name} · ${filtered.filter(row => row.group === group).length}`);
        section.append(heading, node('p', description, 'evidence-group-note'));
        for (const row of members) {
          const element = node('button', '', 'evidence-observation'); element.type = 'button'; element.dataset.evidenceKey = row.key; element.dataset.relationship = row.group;
          element.dataset.category = row.event.category;
          element.setAttribute('aria-current', String(row.key === selectedKey));
          const line = node('span', '', 'evidence-observation-meta'); line.append(node('span', row.event.category.replaceAll('_', ' ')), RebEvidenceChips.timeElement(row.event.monotonic_time_ns));
          element.append(line, node('strong', row.title, titleClass(row)), node('span', row.duplicate ? 'Duplicate event identity · relationship unknown' : evidenceDecodedSummary(row, model.sources.get(row.key)) || row.artifact.artifact?.url || (row.payload.text === row.title ? row.outcome : row.payload.text) || row.outcome, 'evidence-observation-preview'));
          element.addEventListener('click', () => {select(row.key); if (window.matchMedia('(max-width: 760px)').matches) setPane('detail', true);});
          element.addEventListener('keydown', event => {
            if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault(); const index = filtered.findIndex(candidate => candidate.key === row.key);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? filtered.length - 1 : Math.max(0, Math.min(filtered.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
            select(filtered[next].key, true);
          });
          section.append(element);
        }
        nodes.push(section);
      }
      const artifactId = nodes.length || !model.limited ? null : /^(?:artifact\s+)?([1-9]\d{0,19})$/i.exec(search.value.trim())?.[1];
      if (!nodes.length) nodes.push(node('div', search.value ? 'No observations in view match this filter.' : model.rows.length ? 'No linked observations are in view for this request. Choose All records in view to inspect unlinked records.' : 'No native observations are in this range.', 'evidence-list-empty'));
      if (artifactId) nodes.push(button(`Find artifact ${artifactId} in the stored session`, () => findArtifact(artifactId), 'find-artifact'));
      list.replaceChildren(...nodes);
      if (focused) ([...list.querySelectorAll('[data-evidence-key]')].find(candidate => candidate.dataset.evidenceKey === focused) ?? list).focus({preventScroll: true});
      list.scrollTop = top;
    }
    find('evidence-window-count').textContent = filtered.length ? `${start + 1}–${Math.min(start + evidenceObservationPage, filtered.length)} of ${filtered.length}` : '0 records';
    find('evidence-previous').disabled = page === 0; find('evidence-next').disabled = start + evidenceObservationPage >= filtered.length;
  }
  function rebuild() {
    const needle = search.value.trim().toLowerCase().slice(0, 256);
    filtered = evidenceRelationshipGroups.flatMap(([group]) => model.rows.filter(row => row.group === group && (scope.value === 'all' || !model.request || group !== 'unlinked') && (!needle || evidenceSearchText(row, model.sources.get(row.key)).includes(needle))));
    if (outsideFilterNotice && selectedKey && filtered.some(row => row.key === selectedKey)) message('');
  }
  function sync() {
    packagePanel.sync();
    if (!visible) return;
    const live = getContext();
    // Cursors do not survive a clear or another store, so neither does the range.
    if (range && (live.storeEnd == null || BigInt(live.storeEnd) < range.storeEnd)) {
      range = null; rangeRead?.controller.abort(); rangeRead = null; packagePanel.setRange(null);
      rangeNotice = 'The stored session was cleared or replaced. Showing its newest records.';
    }
    requestRead = requestReader.want(live.request, live.events);
    const context = viewContext(); model = evidenceObservationModel(context);
    renderRange(live);
    if (requestKey !== model.requestKey) {
      const changed = requestKey !== undefined;
      if (changed && comparison?.controller.model.busy) comparison.close();
      requestKey = model.requestKey; selectedKey = null; page = 0; listSignature = ''; detailSignature = ''; search.value = ''; scope.value = model.request ? 'related' : 'all';
      setPane('observations'); if (changed) message(model.request ? 'Request context changed. Observation selection was reset.' : 'The selected request is no longer available. Showing all records in view.');
    }
    if (selectedKey && !model.rows.some(row => row.key === selectedKey)) {selectedKey = null; message('The selected observation is not in this range of records. No neighboring record was substituted.');}
    if (!selectedKey && !detailSignature) selectedKey = model.related[0]?.key ?? model.rows[0]?.key ?? null;
    find('evidence-context-kind').textContent = model.request ? model.related.length ? model.request.origin === 'demo' ? 'Demo native request' : 'Selected native request' : 'Selected request · native identity unavailable' : 'Stored evidence';
    find('evidence-context-title').textContent = model.request ? `${model.request.method} ${model.request.path}` : 'Explore recorded observations';
    find('evidence-context-title').title = find('evidence-context-title').textContent;
    find('evidence-context-note').textContent = model.request ? `${model.request.hostOnly ? 'Host-only metadata · ' : ''}${evidenceLinkedCounts(model)}${{reading: ' · reading its other stored records…', failed: ` · its other stored records could not be read: ${requestRead?.error}`}[requestRead?.status] ?? ''}${requestRead?.unreadable ? ` · ${countText(requestRead.unreadable, 'damaged stored line was', 'damaged stored lines were')} skipped` : ''}` : 'Choose a request in Traffic to separate recorded links from context-only correlations.';
    find('evidence-count').textContent = `${countText(model.rows.length, 'observation')} in view`;
    find('evidence-coverage-summary').textContent = `${model.missingParents} missing parent${model.missingParents === 1 ? '' : 's'} · coverage unknown`;
    // Coverage is always unknown; the warning color is kept for retained loss observations.
    find('evidence-coverage-summary').dataset.kind = model.missingParents || model.queueMarkers || model.namedMarkers || model.refusalRecords || model.sequence.holes !== '0' || model.duplicates ? 'gap' : 'unknown';
    find('evidence-gap-details').textContent = `${model.limited ? 'These counts cover the records in view; Oldest, Earlier and Later read the rest of the stored session. ' : 'Every stored record is in view; complete capture is not established. '}${countText(model.queueMarkers, 'native queue-drop marker')}; ${countText(model.namedMarkers, 'named capture-limit marker')} (sampling budgets, sample-policy exclusions, or reported losses in their own category); ${countText(model.refusalRecords, 'broker refusal record')} (each stands in for a record the broker refused at validation); ${countText(model.sequence.holes, 'absent sequence ID')} between retained stream endpoints (not proof of capture loss); ${countText(model.sequence.arrivalDiscontinuities, 'forward-jump observation')} in arrival order; ${countText(model.sequence.outOfOrderArrivals, 'later arrival')} below a prior high-water ID; ${countText(model.missingParents, 'missing or ambiguous parent reference')} in view; ${countText(model.duplicates, 'duplicate identity', 'duplicate identities')}; ${countText(model.omitted, 'unsupported or unaddressable record')} omitted.${model.parentCycle ? ' A repeated parent identity stopped lookup.' : ''} Queue markers, refusals, sequence holes and missing references can overlap and are not added into a loss total.`;
    find('evidence-trace').disabled = model.request?.origin !== 'live' || !model.related.length;
    find('evidence-trace').title = 'Inspect the selected request’s recorded predecessor chain.';
    refreshNotice = context.error ? `Evidence refresh ${context.error === 'malformed' ? 'returned malformed records' : 'is unavailable'}. Retained observations remain visible.` : '';
    renderNotice();
    rebuild(); renderList(); renderDetail();
  }
  function showPackages(value, focus = true) {
    packages = value; host.hidden = value; packageHost.hidden = !value; toggle.setAttribute('aria-expanded', String(value));
    if (!value) showComparison(false, false);
    packagePanel.setVisible(visible && value && !comparing);
    if (focus) (value ? find('evidence-return') : toggle).focus({preventScroll: true});
    if (!value) sync();
  }
  coverageDetails.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || !coverageDetails.open) return;
    event.preventDefault(); event.stopPropagation(); coverageDetails.open = false; coverageDetails.querySelector('summary').focus({preventScroll: true});
  });
  host.addEventListener('pointerdown', event => {if (coverageDetails.open && !coverageDetails.contains(event.target)) coverageDetails.open = false;});
  toggle.addEventListener('click', () => showPackages(!packages));
  find('evidence-return').addEventListener('click', () => showPackages(false));
  find('evidence-trace').addEventListener('click', onTrace);
  for (const tab of paneTabs) {
    tab.addEventListener('click', () => setPane(tab.dataset.evidencePane));
    tab.addEventListener('keydown', event => {if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return; event.preventDefault(); const value = event.key === 'Home' ? 'observations' : event.key === 'End' ? 'detail' : pane === 'detail' ? 'observations' : 'detail'; setPane(value); paneTabs.find(candidate => candidate.dataset.evidencePane === value).focus();});
  }
  search.maxLength = 256;
  search.addEventListener('input', () => {page = 0; rebuild(); renderList();});
  scope.addEventListener('change', () => {page = 0; rebuild(); renderList();});
  find('evidence-previous').addEventListener('click', () => {page -= 1; renderList(); list.scrollTop = 0;});
  find('evidence-next').addEventListener('click', () => {page += 1; renderList(); list.scrollTop = 0;});
  return {sync, setVisible(value) {
      visible = value;
      if (!value) {showComparison(false, false); requestReader.stop();}
      packagePanel.setVisible(value && packages && !comparing); sync();
    }, showPackages, showComparison, disposeComparison,
    // Redraws times after the session's time origin moved.
    refreshTimes() { listSignature = ''; detailSignature = ''; if (visible && !packages) sync(); },
    // Opens Coverage & gaps over the records in view, for the shell's gap chips.
    showCoverage() {
      if (packages) showPackages(false, false);
      coverageDetails.open = true;
      coverageDetails.querySelector('summary').focus({preventScroll: true});
    },
    // Bounded view state only. Shared navigation may restore this without
    // retaining payloads, source text, reports or package bytes in history.
    selectedEvent: () => model?.rows.some(row => row.key === selectedKey && !row.duplicate) ? model.sources.get(selectedKey) ?? null : null,
    // A saved event pin has no historical request association. It keeps the
    // current context and filter, and says when the record is outside the filter.
    openRecord,
    snapshot: () => ({requestKey, selectedKey, page, pane, packages}),
    canRestore(value, request = getContext().request) {const current = evidenceObservationModel({...viewContext(), request}); return Boolean(value && value.requestKey === current.requestKey && (!value.selectedKey || current.rows.some(row => row.key === value.selectedKey && !row.duplicate)));},
    restore(value) {
      if (!this.canRestore(value)) return false;
      // Shared return may run while hidden. Adopt the verified context before
      // ordinary visibility reconciliation, preserving the current filter draft.
      model = evidenceObservationModel(viewContext()); requestKey = model.requestKey;
      selectedKey = value.selectedKey; page = Number.isSafeInteger(value.page) ? Math.max(0, Math.min(99, value.page)) : 0;
      listSignature = ''; rebuild();
      detailSignature = 'restoring'; setPane(value.pane === 'detail' ? 'detail' : 'observations'); showPackages(Boolean(value.packages), false); sync();
      const outside = Boolean(selectedKey && !filtered.some(row => row.key === selectedKey));
      message(outside ? 'The restored observation is outside the current filter. Its details remain visible.' : '', outside);
      return true;
    }};
}
