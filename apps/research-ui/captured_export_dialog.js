/* The Export dialog: the backend's HAR of Traffic rows, and a local GraphQL
 * introspection file as SDL, saved or copied on one explicit local action.
 * Client projects and the HAR of one saved capture are offline commands
 * (tools/export-captured-client.mjs, tools/export-captured-har.mjs). Nothing here sends a
 * target request. */

// The backend's HAR of Traffic rows (export_requests_har): one exact row, or
// the list's query pinned to the index position the list was read at.
function capturedTrafficHarQuery(traffic, scope, mode) {
  if (!['raw','credentials_withheld'].includes(mode)) throw new TypeError('Choose raw or credential values withheld.');
  let parameters;
  if (scope === 'selected') {
    if (!traffic?.selected?.id) throw new TypeError('Select a request to export it.');
    parameters = new URLSearchParams({rows: traffic.selected.id});
  } else if (scope === 'list') {
    if (!traffic?.list) throw new TypeError('The request index has not answered for this list yet.');
    parameters = new URLSearchParams(traffic.list.query);
    if (traffic.list.through !== null) parameters.set('through', traffic.list.through);
  } else throw new TypeError('Choose the selected request or the list.');
  if (mode === 'raw') parameters.set('credential_values','1');
  return parameters.toString();
}

// A single deliberate local export. The dialog never sends a target request.
function installCapturedExportDialog(options) {
  const dialog = document.querySelector('#captured-export-dialog');
  if (!dialog) return {sync() {},close() {},openTraffic() {}};
  const query = name => dialog.querySelector('[data-export-'+name+']');
  const fields = Object.fromEntries(['format','file','scope','policy','destination','submit','close','cancel','note','status'].map(name=>[name,query(name)]));
  const native = document.documentElement.classList.contains('native-shell');
  const harBridge = globalThis.webkit?.messageHandlers?.rebRequestExport;
  const trigger = document.querySelector('#open-captured-export');
  // Traffic rows are named by ID and index position at open, so they cannot go stale.
  let traffic = null, opener = null, revision = 0, busy = false, outputStarted = false, fileRevision = 0, preparedFile = null;
  const status = (message,failed=false) => { fields.status.textContent = message; fields.status.hidden = !message; fields.status.dataset.kind = failed ? 'error' : 'result'; };
  function sync() {
    trigger.disabled = busy;
    if (!dialog.open) return;
    // Without a request index only the local SDL file works: show no choice at all.
    const har = fields.format.value === 'traffic_har';
    for (const option of fields.format.options) option.hidden = option.disabled = option.value === 'traffic_har' && traffic === null;
    query('format-field').hidden = traffic === null;
    query('scope-field').hidden = query('policy-field').hidden = !har;
    query('file-field').hidden = har;
    const one = fields.scope.querySelector('[value="selected"]'), all = fields.scope.querySelector('[value="list"]');
    one.hidden = one.disabled = !traffic?.selected;
    all.hidden = all.disabled = !traffic?.list;
    if (har && fields.scope.querySelector('[value="'+fields.scope.value+'"]')?.disabled) fields.scope.value = one.disabled ? 'list' : 'selected';
    const save = fields.destination.querySelector('[value="save"]'), copy = fields.destination.querySelector('[value="copy"]');
    // A list's HAR streams to a file: it is not held whole to put on the clipboard.
    save.disabled = native && !har; copy.disabled = har && fields.scope.value !== 'selected';
    save.textContent = native ? 'macOS Save dialog' : 'Download file';
    if (save.disabled) fields.destination.value = 'copy';
    if (copy.disabled) fields.destination.value = 'save';
    for (const name of ['format','file','scope','policy','destination']) fields[name].disabled = busy;
    fields.close.disabled = fields.cancel.disabled = outputStarted;
    const unavailable = native && har && fields.destination.value === 'save' && !harBridge;
    const validFile = preparedFile && fields.file.files?.length === 1 && preparedFile.file === fields.file.files[0];
    fields.submit.disabled = busy || unavailable || !har && !validFile;
    fields.note.textContent = !har ? 'Schema descriptions and identifiers may be private. SDL is exported as raw text. Uses this local JSON file only; no introspection query is sent.'
      : (fields.policy.value === 'raw' ? 'Raw output includes captured credential values, cookies, URLs and bodies. Review before sharing.'
        : 'Credential header and cookie values are withheld. URLs, other headers and bodies stay as captured.')
        +' Each hop is one entry, redirects and failures included.'
        +(fields.scope.value === 'list' ? ' The list is the one shown at open; requests indexed after it are not added.' : '');
    if (unavailable) status('Update the native app to enable HAR saving.',true);
  }
  function close() {
    if (outputStarted) { status('Finish the active save or clipboard operation first.'); return; }
    revision++; fileRevision++; preparedFile = null; busy = false; traffic = null; fields.file.value = '';
    if (dialog.open) dialog.close();
    opener?.focus({preventScroll:true}); sync();
  }
  // Raw is the default: an export matches the evidence the researcher sees.
  function open(from, scope = 'list', id = null) {
    if (busy || dialog.open) return;
    try {
      traffic = options.getTrafficExport(id);
      opener = from; revision++; fileRevision++; preparedFile = null;
      fields.format.value = traffic === null ? 'sdl' : 'traffic_har'; fields.policy.value = 'raw';
      fields.scope.value = traffic?.selected && (scope === 'selected' || !traffic.list) ? 'selected' : 'list';
      fields.destination.value = native && traffic === null ? 'copy' : 'save';
      if (traffic?.list) fields.scope.querySelector('[value="list"]').textContent = `${traffic.list.filtered ? 'Filtered list' : 'All requests'} · ${traffic.list.matching.toLocaleString('en-US')} ${traffic.list.matching === 1 ? 'request' : 'requests'}`;
      fields.file.value = ''; status('');
      document.querySelector('#captured-export-title').textContent = traffic === null ? 'Export GraphQL schema' : 'Export Traffic';
      document.querySelector('#captured-export-context').textContent = traffic === null
        ? 'This Traffic list has no request index to export from. Convert a local GraphQL introspection JSON file to SDL.'
        : traffic.selected ? 'Selected: '+traffic.selected.label : 'No request is selected. The list exports every request it matches.';
      // Return focus to the exact action that opened it when dismissed.
      dialog.showModal(); sync(); (traffic === null ? fields.file : fields.format).focus({preventScroll:true});
    } catch (error) { options.notice(error.message); }
  }
  trigger.addEventListener('click',() => { if (!trigger.disabled) open(trigger); });
  for (const name of ['format','scope','policy','destination']) fields[name].addEventListener('change',() => { status(''); sync(); });
  fields.file.addEventListener('change',async () => {
    const owner = ++fileRevision, file = fields.file.files?.length === 1 ? fields.file.files[0] : null;
    preparedFile = null; status(''); sync();
    if (!file || !dialog.open) return;
    try {
      if (file.size > 1048576) throw new TypeError('Choose a JSON file up to 1 MiB.');
      status('Checking local JSON…');
      const buffer = await file.arrayBuffer();
      if (owner !== fileRevision || !dialog.open) return;
      if (buffer.byteLength > 1048576) throw new TypeError('Choose a JSON file up to 1 MiB.');
      const text = capturedExportFormats.introspectionSDL(capturedClientJSON(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(buffer),new Map())).text;
      preparedFile = {file,text};
      if (fields.format.value === 'sdl') status('Local schema ready. Choose Export to save or copy.');
    } catch (error) { if (owner === fileRevision && dialog.open && fields.format.value === 'sdl') status('Local file failed: '+error.message,true); }
    finally { if (owner === fileRevision) sync(); }
  });
  fields.close.addEventListener('click',close); fields.cancel.addEventListener('click',close);
  dialog.addEventListener('cancel',event => { event.preventDefault(); close(); });
  dialog.addEventListener('close',() => {
    // close() queues this event; a new opening may already own the dialog.
    if (dialog.open) return;
    revision++; fileRevision++; preparedFile = null; traffic = null; busy = false; fields.file.value = '';
  });
  document.addEventListener('keydown',event => {
    if (!dialog.open) return;
    if (event.key === 'F8' || event.altKey && ['ArrowLeft','ArrowRight'].includes(event.key) ||
        (event.ctrlKey || event.metaKey) && ['p','j'].includes(event.key.toLowerCase())) { event.preventDefault(); event.stopImmediatePropagation(); }
  },true);
  // What a whole archive still lacks, as log._reb counts it.
  function harShortfall(summary) {
    if (summary.complete === true) return '';
    const short = Number(summary.incomplete_entries ?? 0);
    return short > 0 ? short.toLocaleString('en-US')+(short === 1 ? ' entry lacks' : ' entries lack')+' something that was not kept, could not be verified or was withheld; log._reb.missing counts why. '
      : 'The request index had not read the whole session or could not read some of its records, so requests may be missing. ';
  }
  // The archive streams from the backend: to a download, to the native panel's
  // file without passing through the page, or, for one row, to the clipboard.
  async function exportTraffic(owner,mode,destination,scope) {
    if (!traffic) throw new TypeError('The Traffic list is unavailable. Reopen Export.');
    if (!['save','copy'].includes(destination) || destination === 'copy' && scope !== 'selected') throw new TypeError('This destination is unavailable for the selected requests.');
    const parameters = capturedTrafficHarQuery(traffic,scope,mode);
    const filename = (scope === 'selected' ? 'request' : 'requests')+'.'+(mode === 'raw' ? 'raw' : 'credentials-withheld')+'.har';
    if (destination === 'copy') {
      if (!navigator.clipboard) throw new TypeError('Clipboard access is unavailable.');
      outputStarted = true; sync();
      // The clipboard write starts now, inside the click, and takes the text when it arrives.
      let shortfall = '';
      await trafficClipboardWrite((async () => {
        const response = await fetch('/api/requests/har?'+parameters,{cache:'no-store'});
        const text = await response.text();
        let archive = null; try { archive = JSON.parse(text); } catch { /* Reported below. */ }
        if (!response.ok) throw new TypeError(archive?.error ?? 'the backend returned HTTP '+response.status);
        const summary = archive?.log?._reb;
        if (!summary || summary.error) throw new TypeError(summary?.error ?? 'the archive is incomplete');
        shortfall = harShortfall(summary);
        return text;
      })());
      status('Copied locally. '+shortfall+'Review before sharing.');
    } else if (native) {
      if (!harBridge) throw new TypeError('Native HAR saving is unavailable.');
      if (owner !== revision || !dialog.open) return;
      outputStarted = true; sync();
      const result = await harBridge.postMessage({format:'reb-request-har-save-v1',query:parameters,filename});
      if (!result || !['saved','canceled'].includes(result.status)) throw new TypeError('The native save result could not be confirmed.');
      if (result.status === 'canceled') status('Save canceled. No archive was written.');
      else if (result.error) status('The saved archive is incomplete: '+result.error+'. Its log._reb.complete is false.',true);
      else status('Saved '+Number(result.entries).toLocaleString('en-US')+' HAR '+(result.entries === 1 ? 'entry' : 'entries')+' locally. '+harShortfall(result)+'Review before sharing.');
    } else {
      if (owner !== revision || !dialog.open) return;
      outputStarted = true; sync();
      const link = document.createElement('a'); link.href = '/api/requests/har?'+parameters; link.download = filename; link.hidden = true; document.body.append(link);
      try { link.click(); } finally { link.remove(); }
      status('Download requested. The archive says whether it is complete in log._reb.complete and what it lacks in log._reb.missing.');
    }
  }
  // The file was read and converted when it was chosen; Export only writes it out.
  async function exportSchema(owner,destination) {
    if (!['save','copy'].includes(destination) || native && destination !== 'copy') throw new TypeError('This destination is unavailable for the schema.');
    if (!preparedFile || preparedFile.file !== fields.file.files[0]) throw new TypeError('Choose and validate a local schema first.');
    if (owner !== revision || !dialog.open) return;
    outputStarted = true; sync();
    if (destination === 'copy') {
      if (!navigator.clipboard?.writeText) throw new TypeError('Clipboard access is unavailable.');
      await navigator.clipboard.writeText(preparedFile.text); status('Copied locally. Review before sharing.');
      return;
    }
    const url = URL.createObjectURL(new Blob([preparedFile.text],{type:'text/plain'}));
    const link = document.createElement('a'); link.href = url; link.download = 'schema.graphql'; link.hidden = true; document.body.append(link);
    try { link.click(); } finally { link.remove(); setTimeout(()=>URL.revokeObjectURL(url),1000); }
    status('Download requested. Check your local downloads.');
  }
  fields.submit.addEventListener('click',async () => {
    sync(); if (fields.submit.disabled || busy) return;
    const owner = ++revision, destination = fields.destination.value;
    busy = true; sync(); status('Preparing local export…');
    try {
      if (fields.format.value === 'traffic_har') await exportTraffic(owner,fields.policy.value,destination,fields.scope.value);
      else await exportSchema(owner,destination);
    } catch (error) { if (owner === revision && dialog.open) status('Export failed: '+error.message,true); }
    finally { if (owner === revision) { busy = false; outputStarted = false; sync(); } }
  });
  sync();
  return {sync,close,
    // The Traffic row menu's Export HAR…, scoped to the selected request.
    openTraffic(from,id) { open(from,'selected',id); }};
}
