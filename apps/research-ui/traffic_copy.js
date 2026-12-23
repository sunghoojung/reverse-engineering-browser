'use strict';

// Copy as cURL and Copy as fetch for one Traffic row, from the first hop of
// its HAR entry (export_requests_har with rows=<id>): the request the page
// made, with the headers it sent and the body the capture retained. Values
// are copied as captured, credentials included; nothing is sent.

// Pseudo-headers and the ones a client computes from the URL and body.
const TRAFFIC_COPY_SKIPPED = new Set(['host', 'content-length', 'connection', 'transfer-encoding']);

function trafficCopyHeaders(entry) {
  return (entry?.request?.headers ?? []).filter(header => typeof header?.name === 'string' && !header.name.startsWith(':') &&
    !TRAFFIC_COPY_SKIPPED.has(header.name.toLowerCase()) && header._reb_withheld !== true);
}

// What a copy cannot carry, from the hop's own account of what it misses
// (_reb.missing): withheld values, a body the capture did not keep whole or
// can no longer verify, and headers or a target it did not record.
const TRAFFIC_COPY_BODY_GAPS = {
  artifact_missing: 'its bytes are not in this session',
  artifact_mismatch: 'its stored bytes fail their SHA-256 check',
  artifact_unreadable: 'its stored bytes could not be read',
  malformed: 'its record is malformed or from a newer version',
  no_record: 'none was recorded',
  metadata_only: 'a Metadata only session keeps none',
  captured_truncated: 'only part of it was captured'
};
function trafficCopyGaps(entry) {
  const gaps = [];
  for (const {part, reason} of entry?._reb?.missing ?? []) {
    if (reason === 'credential_values_withheld') { if (part === 'request_headers') gaps.push('credential values were withheld'); }
    else if (part === 'request_body') gaps.push(`it sends no body (${TRAFFIC_COPY_BODY_GAPS[reason] ?? String(reason).replace(/^not_captured_/, 'not captured: ').replaceAll('_', ' ')})`);
    else if (part === 'request_headers') gaps.push(String(reason).startsWith('network_block_')
      ? 'its headers are the browser\'s, not the ones the network sent'
      : `it lacks request headers (${String(reason).replaceAll('_', ' ')})`);
    else if (part === 'url') gaps.push('its URL is not whole');
  }
  return gaps;
}

function trafficShellQuote(text) {
  return `'${String(text).replaceAll("'", "'\\''")}'`;
}

// The captured body: text, or the base64 of bytes that are not text.
function trafficCopyBody(entry) {
  const data = entry?.request?.postData;
  if (typeof data?._reb_base64 === 'string') return {base64: data._reb_base64};
  return data && data.text !== '' ? {text: data.text} : null;
}

// A shell argument cannot hold a NUL, a pasted CR or other control character
// may not arrive as itself, and Linux refuses an argument past 128 KiB.
const TRAFFIC_COPY_ARGUMENT_BYTES = 96 * 1024;
function trafficCopyShellText(text) {
  return !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/.test(text) && new TextEncoder().encode(text).length <= TRAFFIC_COPY_ARGUMENT_BYTES;
}
function trafficCopyBase64(text) {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let at = 0; at < bytes.length; at += 16384) binary += String.fromCharCode(...bytes.subarray(at, at + 16384));
  return btoa(binary);
}
const trafficCopyTyped = entry => trafficCopyHeaders(entry).some(header => header.name.toLowerCase() === 'content-type');

function trafficCurl(entry) {
  const request = entry.request, body = trafficCopyBody(entry);
  // curl reads [], {} in a URL as ranges and lists of URLs.
  const parts = [`curl ${/[[\]{}]/.test(request.url) ? '--globoff ' : ''}${trafficShellQuote(request.url)}`];
  if (request.method !== (body ? 'POST' : 'GET')) parts.push(`-X ${trafficShellQuote(request.method)}`);
  // `Name;` sends an empty header; `Name:` would leave it out.
  for (const {name, value} of trafficCopyHeaders(entry)) parts.push(`-H ${trafficShellQuote(value === '' ? `${name};` : `${name}: ${value}`)}`);
  // Without this curl would call an untyped body a form.
  if (body && !trafficCopyTyped(entry)) parts.push("-H 'Content-Type:'");
  let prefix = '';
  if (body && (body.base64 !== undefined || !trafficCopyShellText(body.text))) {
    // These bytes cannot ride in an argument; the shell decodes them into stdin.
    prefix = `printf %s ${trafficShellQuote(body.base64 ?? trafficCopyBase64(body.text))} | base64 --decode | `;
    parts.push('--data-binary @-');
  } else if (body) parts.push(`--data-raw ${trafficShellQuote(body.text)}`);
  return prefix + parts.join(' \\\n  ');
}

function trafficFetch(entry) {
  const request = entry.request, body = trafficCopyBody(entry), quote = value => JSON.stringify(value);
  // Pairs, one line for each header sent: an object holds one value for a name,
  // and a request may repeat one.
  const headers = trafficCopyHeaders(entry).map(({name, value}) => `\n    [${quote(name)}, ${quote(value)}]`);
  const init = [`"method": ${quote(request.method)}`, `"headers": [${headers.join(',')}${headers.length ? '\n  ' : ''}]`];
  if (body) {
    // fetch would type a string body as text/plain; bytes stay untyped as captured.
    init.push(`"body": ${body.text === undefined ? `Uint8Array.from(atob(${quote(body.base64)}), c => c.charCodeAt(0))`
      : trafficCopyTyped(entry) ? quote(body.text) : `new TextEncoder().encode(${quote(body.text)})`}`);
  }
  return `fetch(${quote(request.url)}, {\n${init.map(line => `  ${line}`).join(',\n')}\n});`;
}

// WebKit lets a page write the clipboard only inside the user's action. A
// ClipboardItem holding a promise starts the write there and fills it when the
// read answers; without one the text is written once it arrives. WebKit
// rejects a write whose text failed with the NotAllowedError it gives a write
// it refuses, so a text that failed is reported as itself.
function trafficClipboardWrite(textPromise) {
  if (typeof ClipboardItem === 'function' && navigator.clipboard?.write) {
    const failure = textPromise.then(() => null, error => error ?? null);
    return navigator.clipboard.write([new ClipboardItem({'text/plain': textPromise.then(text => new Blob([text], {type: 'text/plain'}))})])
      .catch(async refusal => { throw (await failure) ?? refusal; });
  }
  return textPromise.then(text => navigator.clipboard.writeText(text));
}

// The first hop of one row, read from the backend. Credential values are
// asked for: this is the researcher's own local copy.
async function trafficHarEntry(id, fetcher = (input, init) => fetch(input, init)) {
  const response = await fetcher(`/api/requests/har?${new URLSearchParams({rows: id, credential_values: '1'})}`,
    {cache: 'no-store', signal: AbortSignal.timeout(30000)});
  if (!response.ok) {
    const failure = await response.json().catch(() => null);
    throw new Error(failure?.error ?? `the backend returned ${response.status}`);
  }
  const archive = await response.json();
  // `complete` is also false when the entry misses something, which it names itself.
  if (!archive?.log?._reb || archive.log._reb.error) throw new Error(archive?.log?._reb?.error ?? 'the archive is incomplete');
  const entry = archive.log.entries.find(candidate => candidate?._reb?.hop === 0 || candidate?._reb?.outcome === 'unlinked');
  if (!entry) throw new Error('the request has no recorded hop');
  return entry;
}

// One menu for a row's right-click and the selection strip's Copy button.
// `select(id, opener)` runs first, so a right-clicked row is the selected one;
// `actions(id)` then lists {label, run, disabled, title, separated} for it.
function createTrafficRowMenu({rows, button, select = () => {}, actions}) {
  let menu = null;
  function close(focus = true) {
    const closing = menu;
    if (!closing) return;
    menu = null;
    closing.remove();
    button?.setAttribute('aria-expanded', 'false');
    if (focus) closing.opener?.focus({preventScroll: true});
  }
  function open(id, opener, x, y) {
    close(false);
    select(id, opener);
    const items = actions(id);
    if (!items.length) return;
    menu = document.createElement('div');
    menu.className = 'column-menu traffic-row-menu';
    menu.setAttribute('role', 'menu');
    menu.setAttribute('aria-label', 'Request actions');
    menu.opener = opener;
    for (const action of items) {
      const item = document.createElement('button');
      item.type = 'button';
      item.setAttribute('role', 'menuitem');
      item.textContent = action.label;
      item.disabled = Boolean(action.disabled);
      if (action.title) item.title = action.title;
      if (action.separated) item.dataset.separated = 'true';
      item.addEventListener('click', () => { close(); action.run(); });
      menu.append(item);
    }
    menu.addEventListener('keydown', event => {
      const enabled = [...menu.querySelectorAll('button:not(:disabled)')];
      const at = enabled.indexOf(document.activeElement);
      if (event.key === 'Escape' || event.key === 'Tab') {
        event.preventDefault();
        event.stopPropagation();
        close();
      } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key) && enabled.length) {
        event.preventDefault();
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? enabled.length - 1
          : (at + (event.key === 'ArrowDown' ? 1 : -1) + enabled.length) % enabled.length;
        enabled[next].focus();
      }
    });
    // WebKit does not focus a clicked button: the press would blur the focused
    // item with nowhere to go and close the menu before the click lands.
    menu.addEventListener('mousedown', event => event.preventDefault());
    menu.addEventListener('focusout', event => {
      if (menu && !menu.contains(event.relatedTarget)) close(false);
    });
    // Fixed to the viewport so the list's scroll box cannot clip it.
    document.body.append(menu);
    menu.style.left = `${Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 4))}px`;
    menu.style.top = `${Math.max(4, Math.min(y, innerHeight - menu.offsetHeight - 4))}px`;
    if (opener === button) button.setAttribute('aria-expanded', 'true');
    menu.querySelector('button:not(:disabled)')?.focus();
  }
  rows?.addEventListener('contextmenu', event => {
    const row = event.target.closest?.('.request-row');
    if (!row?.dataset.requestId) return;
    event.preventDefault();
    open(row.dataset.requestId, row, event.clientX, event.clientY);
  });
  rows?.addEventListener('keydown', event => {
    const row = event.target.closest?.('.request-row');
    if (!row?.dataset.requestId || !(event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) return;
    event.preventDefault();
    const box = row.getBoundingClientRect();
    open(row.dataset.requestId, row, box.left + 24, box.bottom);
  });
  // A press on Copy itself is left to its click, which closes the open menu.
  document.addEventListener('pointerdown', event => {
    if (menu && !menu.contains(event.target) && !button?.contains(event.target)) close(false);
  });
  return {open, close, isOpen: () => menu !== null};
}

if (typeof module === 'object' && module?.exports) module.exports = {trafficCurl, trafficFetch, trafficCopyHeaders, trafficCopyGaps, trafficHarEntry, trafficClipboardWrite};
