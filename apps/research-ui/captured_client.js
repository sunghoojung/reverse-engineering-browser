/* One observed operation, explicit local copies, no automatic target requests.
 * Capture evidence and runnable inputs remain separate representations. */
// The offline command uses the same exporter, without loading the UI or a browser.
const capturedClientTrafficDocument = typeof module === 'object' && module?.exports && typeof require === 'function'
  ? require('./traffic_view.js').trafficCaptureDocument : (...args) => trafficCaptureDocument(...args);
// The project's fixed Go sources and README live in captured_client_templates.js.
const capturedClientTemplates = typeof module === 'object' && module?.exports && typeof require === 'function'
  ? require('./captured_client_templates.js') : {capturedClientGoFiles: () => capturedClientGoFiles(), capturedClientReadme: mode => capturedClientReadme(mode)};

function capturedClientIssues(request) {
  const problems = [], bytes = value => typeof value === 'string' ? new TextEncoder().encode(value).length : Infinity;
  const wellFormed = value => typeof value === 'string' && !Array.from(value).some(character => {
    const code = character.codePointAt(0); return code >= 0xd800 && code <= 0xdfff;
  });
  if (!request || typeof request !== 'object') return ['Request input is unavailable.'];
  if (typeof request.method !== 'string' || !/^[A-Z][A-Z0-9!#$%&'*+.^_`|~-]{0,31}$/.test(request.method)) problems.push('Method is not an exact supported uppercase HTTP token.');
  if (['CONNECT','TRACE','TRACK'].includes(request.method)) problems.push('This method is forbidden by the Fetch HTTP client.');
  try {
    const url = new URL(request.url);
    if (typeof request.url !== 'string' || bytes(request.url) > 8192 || !wellFormed(request.url) || request.url.trim() !== request.url || /[\u0000-\u0020\u007f]/.test(request.url) ||
        !['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password || url.hash) throw new Error();
  } catch { problems.push('URL must be complete HTTP(S), at most 8 KiB, without credentials, fragments or controls.'); }
  // The HTTP client computes framing and connection headers itself. Every other
  // captured header, credentials, cookies and browser headers included, is sent
  // as captured.
  const framing = new Set(['host','content-length','connection','transfer-encoding','keep-alive','proxy-connection','te','trailer','upgrade']);
  const seen = new Set();
  if (!Array.isArray(request.headers) || request.headers.length > 64) problems.push('At most 64 complete header pairs are supported.');
  else for (const pair of request.headers) {
    if (!Array.isArray(pair) || pair.length !== 2 || pair.some(value => !wellFormed(value))) { problems.push('A header pair is malformed.'); continue; }
    const [name,value] = pair, lower = name.toLowerCase();
    if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(name) || bytes(name) > 128 || bytes(value) > 65536 || /[\u0000-\u001f\u007f\u0100-\uffff]/.test(value) || value.trim() !== value) problems.push('A header exceeds supported token, value or control-character limits.');
    if (seen.has(lower)) problems.push('Duplicate header names cannot be represented faithfully by Repeater.');
    seen.add(lower);
    if (framing.has(lower)) problems.push('A framing or connection header (Host, Content-Length, Connection, Transfer-Encoding or a hop-by-hop header) is computed by the HTTP client; remove it from the reviewed request. It is not silently removed.');
    if (['x-http-method','x-http-method-override','x-method-override'].includes(lower) && value.split(',').some(method => ['CONNECT','TRACE','TRACK'].includes(method.trim().toUpperCase()))) problems.push('This method-override header is forbidden by browser Fetch.');
    if (lower === 'content-encoding') problems.push('Encoded request bodies require manual reconstruction from original bytes.');
    if (lower === 'content-type') {
      const type = value.split(';')[0].trim().toLowerCase();
      if (!/^(?:text\/[a-z0-9.+-]+|application\/(?:json|[a-z0-9.-]+\+json|xml|[a-z0-9.-]+\+xml|x-www-form-urlencoded|graphql|x-ndjson|ndjson))$/.test(type)) problems.push('Multipart, binary and unrecognized media types are unsupported in this text-only client.');
      // Consume every parameter; a first-match charset regex misses conflicts
      // and treats malformed declarations as if no charset were supplied.
      const parameter = /\s*;\s*([!#$%&'*+.^_`|~0-9A-Za-z-]+)\s*=\s*(?:([!#$%&'*+.^_`|~0-9A-Za-z-]+)|"((?:[^"\\]|\\.)*)")\s*(?=;|$)/y;
      let position = value.split(';',1)[0].length, charsetSeen = false;
      while (position < value.length) {
        parameter.lastIndex = position;
        const match = parameter.exec(value);
        if (!match) { problems.push('Malformed Content-Type parameters are unsupported.'); break; }
        position = parameter.lastIndex;
        const name = match[1].toLowerCase();
        if (name === 'charset') {
          const charset = match[2] ?? match[3].replace(/\\(.)/g,'$1');
          if (charsetSeen || !/^utf-?8$/i.test(charset)) problems.push('Exactly one UTF-8 charset declaration is supported.');
          charsetSeen = true;
        } else if (name.startsWith('charset*')) problems.push('Extended or segmented charset declarations are unsupported.');
      }
    }
  }
  if (!wellFormed(request.body) || bytes(request.body) > 65536) problems.push('A complete UTF-8 text body of at most 64 KiB is required.');
  if (['GET','HEAD'].includes(request.method) && request.body !== '') problems.push('GET and HEAD bodies cannot be replayed by this HTTP client.');
  if (!Number.isInteger(request.timeout_ms) || request.timeout_ms < 100 || request.timeout_ms > 30000) problems.push('Timeout must be between 100 and 30000 ms.');
  return [...new Set(problems)];
}

/* Exact identity of a saved Traffic capture wrapper ({captureRecord, captureOwner}).
 * Never derive identity from a displayed URL, rounded timestamps or a reusable
 * protocol request ID. Live native Traffic rows carry no captureRecord. */
function capturedRequestIdentity(request) {
  const record = request?.captureRecord, owner = request?.captureOwner;
  const bounded = (value, max) => typeof value === 'string' && value.length > 0 && new TextEncoder().encode(value).length <= max;
  if (!record || !Array.isArray(owner) || owner.length !== 2 || request.id !== record.id || request.tabId !== record.target_id ||
      !bounded(owner[0], 128) || !Number.isSafeInteger(owner[1]) || owner[1] < 0 ||
      !bounded(record.id, 8192) || !bounded(record.target_id, 4096) ||
      typeof record.started_monotonic_ms !== 'number' || !Number.isFinite(record.started_monotonic_ms) || record.started_monotonic_ms < 0) return null;
  return {instance: owner[0], epoch: owner[1], request: record.id, target: record.target_id, started: record.started_monotonic_ms};
}

function capturedClientCapture(request) {
  const identity = capturedRequestIdentity(request);
  if (!identity) throw new TypeError('A saved capture with an exact identity is required.');
  return capturedClientSource(identity, capturedClientTrafficDocument(request, 'raw'));
}

function capturedClientSource(identity, evidence) {
  const record = evidence.record;
  if (new TextEncoder().encode(JSON.stringify(evidence)).length > 786432) throw new TypeError('This capture exceeds the 768 KiB project evidence limit. Use the existing raw capture export.');
  const body = record.request.body;
  const input = {method:record.method,url:record.url,headers:record.request.headers.map(pair => [...pair]),
    body:body.state === 'empty' ? '' : body.state === 'available' && !body.base64 ? body.text : null,timeout_ms:15000};
  const problems = capturedClientIssues(input);
  if (record.method_truncated || record.url_truncated || record.request.headers_truncated) problems.push('Method, URL or request headers are truncated.');
  if (body.state === 'empty' && (body.text || body.base64)) problems.push('An empty-body marker conflicts with retained body content.');
  if (body.truncated || !['available','empty'].includes(body.state) || body.base64) problems.push('Request body is missing, incomplete, binary or unavailable. Original evidence is retained separately.');
  const templateProblems = Object.values(input).filter(value => typeof value === 'string').concat(input.headers.flat())
    .some(value => value.includes('{{')) ? ['Literal template delimiters require manual editing before Repeater import; raw project export preserves them.'] : [];
  return {kind:'capture',identity,input,evidence,problems:[...new Set(problems)],templateProblems};
}

function capturedClientRun(entry, context, capture = null) {
  if (!entry?.resolved_request || !Number.isSafeInteger(entry.id) || entry.id < 1 || typeof context !== 'string' || !context) throw new TypeError('Choose a retained Repeater run.');
  const resolved = entry.resolved_request;
  const input = {method:resolved.method,url:resolved.url,headers:resolved.headers.map(({name,value}) => [name,value]),body:resolved.body,timeout_ms:resolved.timeout_ms};
  const evidence = JSON.parse(JSON.stringify(entry));
  if (new TextEncoder().encode(JSON.stringify(evidence)).length > 786432) throw new TypeError('This run exceeds the project evidence limit.');
  return {kind:'repeater',identity:{context,execution_id:entry.id,started_at_ms:entry.started_at_ms},input,evidence,
    capture:capture ? JSON.parse(JSON.stringify(capture)) : null,problems:capturedClientIssues(input),templateProblems:[]};
}

function capturedClientRedactUrl(value) {
  try { const url = new URL(value); if (!['http:','https:','ws:','wss:'].includes(url.protocol)) return '<redacted>';
    url.username = ''; url.password = ''; url.search = ''; url.hash = ''; return url.href; } catch { return '<redacted>'; }
}
function capturedClientRedactInput(input) {
  return {...input,url:capturedClientRedactUrl(input.url),headers:input.headers.map(([name]) => [name,'<redacted>']),body:'<redacted>'};
}
function capturedClientCaptureCopy(document, mode) {
  const copy = capturedClientTrafficDocument({captureRecord:document.record},mode);
  // Preserve explicitly unknown window coverage and saved-snapshot provenance.
  copy.coverage = JSON.parse(JSON.stringify(document.coverage));
  return copy;
}

// Stored ZIP records, CRC-32 and UTF-8 names; no compression/encryption/ZIP64.
// Format reference: https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT
function capturedClientZip(files) {
  if (!Array.isArray(files) || !files.length || files.length > 16) throw new TypeError('Project file count exceeds its bound.');
  const encoder = new TextEncoder(), names = new Set(), locals = [], central = []; let offset = 0, directorySize = 0;
  const crc = bytes => { let value = 0xffffffff; for (const byte of bytes) { value ^= byte; for (let bit = 0; bit < 8; bit++) value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0); } return (value ^ 0xffffffff) >>> 0; };
  for (const file of files) {
    if (typeof file.path !== 'string' || !file.path.startsWith('reb-client-project/') || file.path.split('/').some(part => !/^[A-Za-z0-9_.-]+$/.test(part) || part === '.' || part === '..' || part.endsWith('.')) || names.has(file.path)) throw new TypeError('Unsafe or repeated project path.');
    names.add(file.path); const name = encoder.encode(file.path), body = encoder.encode(file.text);
    if (typeof file.text !== 'string' || body.length > 1048576 || offset + body.length + name.length + 30 > 2097152) throw new TypeError('Project exceeds its 2 MiB bound.');
    const checksum = crc(body), local = new Uint8Array(30 + name.length + body.length), l = new DataView(local.buffer);
    l.setUint32(0,0x04034b50,true); l.setUint16(4,20,true); l.setUint16(6,0x800,true); l.setUint16(12,33,true);
    l.setUint32(14,checksum,true); l.setUint32(18,body.length,true); l.setUint32(22,body.length,true); l.setUint16(26,name.length,true);
    local.set(name,30); local.set(body,30+name.length); locals.push(local);
    const record = new Uint8Array(46+name.length), c = new DataView(record.buffer);
    c.setUint32(0,0x02014b50,true); c.setUint16(4,20,true); c.setUint16(6,20,true); c.setUint16(8,0x800,true); c.setUint16(14,33,true);
    c.setUint32(16,checksum,true); c.setUint32(20,body.length,true); c.setUint32(24,body.length,true); c.setUint16(28,name.length,true); c.setUint32(42,offset,true);
    record.set(name,46); central.push(record); offset += local.length; directorySize += record.length;
  }
  const end = new Uint8Array(22), e = new DataView(end.buffer);
  e.setUint32(0,0x06054b50,true); e.setUint16(8,files.length,true); e.setUint16(10,files.length,true); e.setUint32(12,directorySize,true); e.setUint32(16,offset,true);
  const output = new Uint8Array(offset+directorySize+end.length); let cursor=0;
  for (const part of [...locals,...central,end]) { output.set(part,cursor); cursor += part.length; }
  if (output.length > 2097152) throw new TypeError('Project exceeds its 2 MiB bound.');
  return output;
}

function capturedClientFailure(code, message, result = null) {
  const error = new Error(message); error.name = 'ClientError'; error.code = code; error.result = result; return error;
}

// Shared configuration describes supported policies, never captured browser state.
function capturedClientConfig(config, request) {
  const fail = message => { throw capturedClientFailure('invalid_config',message); };
  const object = (value, keys) => value && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).every(key => keys.includes(key));
  if (!object(config,['configVersion','allowedOrigin','request','transport','timeoutMs','redirectPolicy','cookiePolicy','responseChecks'])) fail('Unknown or malformed client configuration.');
  if (config.configVersion !== undefined && config.configVersion !== 'reb-client-config-v1') fail('Unsupported configVersion.');
  const transport = config.transport ?? {mode:'standard',browserProfile:null};
  if (!object(transport,['mode','browserProfile']) || typeof transport.mode !== 'string') fail('transport requires a supported mode.');
  if (transport.mode !== 'standard') throw capturedClientFailure('unsupported_transport','JavaScript supports standard HTTP only; browser-profile transport requires the optional Go Mimic build. No fallback was attempted.');
  if (transport.browserProfile != null) throw capturedClientFailure('unsupported_profile','Standard HTTP does not accept a browser profile.');
  const timeoutMs = config.timeoutMs ?? request?.timeout_ms;
  if (!Number.isInteger(timeoutMs) || timeoutMs < 100 || timeoutMs > 30000) fail('timeoutMs must be 100–30000 ms.');
  const redirectPolicy = config.redirectPolicy ?? 'manual', cookiePolicy = config.cookiePolicy ?? 'omit';
  if (!['manual','error'].includes(redirectPolicy)) fail('redirectPolicy must be manual or error; redirects are never followed.');
  if (cookiePolicy !== 'omit') fail('cookiePolicy must be omit; browser cookies are never acquired.');
  const checks = config.responseChecks ?? {statuses:[],contentType:null,jsonFields:[]};
  if (!object(checks,['statuses','contentType','jsonFields'])) fail('Malformed responseChecks.');
  const statuses = checks.statuses ?? [], contentType = checks.contentType ?? null, jsonFields = checks.jsonFields ?? [];
  if (!Array.isArray(statuses) || statuses.length > 32 || statuses.some(value => !Number.isInteger(value) || value < 100 || value > 599) || new Set(statuses).size !== statuses.length) fail('statuses must be at most 32 distinct HTTP status integers.');
  if (contentType !== null && (typeof contentType !== 'string' || contentType.length > 128 || !/^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/.test(contentType))) fail('contentType must be a lowercase media type without parameters.');
  if (!Array.isArray(jsonFields) || jsonFields.length > 32) fail('At most 32 JSON field checks are supported.');
  for (const field of jsonFields) {
    if (!object(field,['pointer','type','equals']) || typeof field.pointer !== 'string' || new TextEncoder().encode(field.pointer).length > 1024 || (field.pointer !== '' && !field.pointer.startsWith('/')) || /~(?![01])/.test(field.pointer) || field.pointer.split('/').length > 33) fail('Each JSON field requires a bounded RFC 6901 pointer.');
    if (!['null','boolean','number','string','array','object'].includes(field.type)) fail('Each JSON field requires an explicit supported type.');
    if (Object.hasOwn(field,'equals') && !(field.equals === null && field.type === 'null' || typeof field.equals === 'string' && field.type === 'string' && new TextEncoder().encode(field.equals).length <= 2048 || typeof field.equals === 'boolean' && field.type === 'boolean' || Number.isSafeInteger(field.equals) && field.type === 'number')) fail('equals supports matching scalar types and safe integer numbers only.');
  }
  return {transport,timeoutMs,redirectPolicy,cookiePolicy,responseChecks:{statuses,contentType,jsonFields}};
}

// JSON.parse alone silently accepts duplicate keys. Scan the JSON first, then
// use its ordinary parser; this scanner never evaluates input and its work is
// linear in the text. Responses and configs keep the 1 MiB bound; a caller
// that owns its own input, such as a static VM image, passes Infinity.
function capturedClientJSON(text, numberLexemes = null, maxBytes = 1048576) {
  if (typeof text !== 'string' || maxBytes !== Infinity && new TextEncoder().encode(text).length > maxBytes) throw new SyntaxError(`JSON exceeds ${maxBytes === 1048576 ? '1 MiB' : `${maxBytes} bytes`}.`);
  const scalar = /true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;
  let index = 0;
  const fail = () => { throw new SyntaxError('Malformed, duplicate-key or excessively nested JSON.'); };
  const space = () => { while (/[\x20\t\r\n]/.test(text[index] ?? '\0')) index++; };
  const string = () => {
    const start = index++; let escaped = false;
    while (index < text.length) {
      const character = text[index++];
      if (!escaped && character === '"') { const decoded = JSON.parse(text.slice(start,index)); if (Array.from(decoded).some(part => part.codePointAt(0) >= 0xd800 && part.codePointAt(0) <= 0xdfff)) fail(); return decoded; }
      if (!escaped && character === '\\') escaped = true; else escaped = false;
    }
    fail();
  };
  const value = (depth,path = '') => {
    if (depth > 64) fail(); space();
    if (text[index] === '"') { string(); return; }
    const opening = text[index];
    if (opening === '{' || opening === '[') {
      index++; space(); const end = opening === '{' ? '}' : ']', keys = new Set();
      if (text[index] === end) { index++; return; }
      let element = 0;
      for (;;) {
        let key = String(element++);
        if (opening === '{') { if (text[index] !== '"') fail(); key = string(); if (keys.has(key)) fail(); keys.add(key); space(); if (text[index++] !== ':') fail(); }
        value(depth+1,path+'/'+key.replace(/~/g,'~0').replace(/\//g,'~1')); space(); if (text[index] === end) { index++; return; }
        if (text[index++] !== ',') fail(); space();
      }
    }
    scalar.lastIndex = index; const token = scalar.exec(text);
    if (!token) fail(); if (numberLexemes && /^-?[0-9]/.test(token[0])) numberLexemes.set(path,token[0]); index += token[0].length;
  };
  value(0); space(); if (index !== text.length) fail(); return JSON.parse(text);
}

function capturedClientInputJSON(text) {
  const numbers = new Map(), value = capturedClientJSON(text,numbers);
  for (const token of numbers.values()) if (!/^-?(0|[1-9][0-9]*)$/.test(token) || !Number.isSafeInteger(Number(token))) throw new SyntaxError('Request/config numbers must be exact safe integer tokens.');
  return value;
}

function capturedClientValidateResponse(result, policy) {
  const fail = (code,message) => { throw capturedClientFailure(code,message,result); };
  const checks = policy.responseChecks;
  result.validation = {configured:!!(checks.statuses.length || checks.contentType || checks.jsonFields.length),passed:false};
  if (policy.redirectPolicy === 'error' && result.status >= 300 && result.status <= 399) fail('redirect_refused','Redirect response refused; no redirect was followed.');
  if (checks.statuses.length && !checks.statuses.includes(result.status)) fail('response_status','Response status does not match the configured accepted statuses.');
  const contentTypes = result.headers.filter(([name]) => name.toLowerCase() === 'content-type');
  const contentType = contentTypes[0]?.[1].split(';')[0].trim().toLowerCase();
  if (checks.contentType && (contentTypes.length !== 1 || contentType !== checks.contentType)) fail('response_content_type','Response Content-Type does not match the configured media type.');
  if (result.validation.configured && result.body_truncated) fail('response_truncated','A bounded or incomplete response cannot pass configured response checks.');
  if (checks.jsonFields.length) {
    const numberLexemes = new Map();
    let body; try { if (result.body_invalid_utf8) throw new SyntaxError(); body = capturedClientJSON(result.body,numberLexemes); } catch { fail('response_json','Response is not complete valid JSON with unique keys.'); }
    for (const field of checks.jsonFields) {
      let value = body;
      const parts = field.pointer === '' ? [] : field.pointer.slice(1).split('/').map(part => part.replace(/~1/g,'/').replace(/~0/g,'~'));
      for (const part of parts) {
        if (value === null || typeof value !== 'object' || Array.isArray(value) && !/^(0|[1-9][0-9]*)$/.test(part) || !Object.hasOwn(value,part)) fail('response_field_missing','A configured JSON pointer is absent from the response.');
        value = value[part];
      }
      const type = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value;
      if (type !== field.type || type === 'number' && !Number.isFinite(value)) fail('response_field_type','A configured JSON field has the wrong type.');
      if (Object.hasOwn(field,'equals') && field.type === 'number' && (!/^-?(0|[1-9][0-9]*)$/.test(numberLexemes.get(field.pointer) ?? '') || BigInt(numberLexemes.get(field.pointer)) !== BigInt(field.equals))) fail('response_field_value','Numeric equals requires an exact safe integer JSON token, without fractions or exponent notation.');
      if (Object.hasOwn(field,'equals') && value !== field.equals) fail('response_field_value','A configured JSON field has an unexpected value.');
    }
  }
  result.validation.passed = result.validation.configured;
  return result;
}

async function capturedClientSend(input, {config = {},send = false,provenance = {}} = {}) {
  const request = config?.request ?? input;
  const issues = capturedClientIssues(request); let policy, configurationError;
  if (request && Object.keys(request).some(key => !['method','url','headers','body','timeout_ms'].includes(key))) issues.push('Unknown or incorrectly cased request key.');
  try { policy = capturedClientConfig(config,request); } catch (error) { configurationError = error; issues.push(error.message); }
  if (!config?.request && (provenance.format !== 'reb-client-project-v1' || provenance.mode !== 'raw' || provenance.problems?.length)) issues.push('Provide a complete reviewed config.request; the exported evidence is redacted or unsupported.');
  if (!send) return {dry_run:true,network_requests:0,ready:issues.length === 0,problems:issues,method:request?.method,policy,
    instruction:'Review evidence and config.json, set allowedOrigin, then explicitly run the example with --send.'};
  if (configurationError) throw configurationError;
  if (issues.length) throw capturedClientFailure('invalid_input',issues.join(' '));
  if (typeof config.allowedOrigin !== 'string' || new URL(request.url).origin !== config.allowedOrigin) throw capturedClientFailure('wrong_origin','config.allowedOrigin must exactly match the reviewed request origin.');
  const controller = new AbortController(), timer = setTimeout(() => controller.abort(),policy.timeoutMs);
  let result = {network_attempted:true,network_requests:null,instruction:'The server may have processed this request; check its state before deciding whether another send is safe. No automatic retry occurred.'};
  try {
    // Generated projects use Node's built-in direct transport, independent of
    // ambient Fetch dispatchers, HTTP_PROXY and NODE_USE_ENV_PROXY.
    const {request:sendRequest} = await import(new URL(request.url).protocol === 'https:' ? 'node:https' : 'node:http');
    result = await new Promise((resolve,reject) => {
      const outbound = sendRequest(request.url,{method:request.method,headers:Object.fromEntries(request.headers),agent:false,rejectUnauthorized:true,signal:controller.signal},response => {
        const chunks = []; let count = 0;
        const headers = []; for (let index=0;index<response.rawHeaders.length;index+=2) headers.push([response.rawHeaders[index],response.rawHeaders[index+1]]);
        const snapshot = truncated => {
          const bytes = new Uint8Array(count); let offset = 0; for (const chunk of chunks) { bytes.set(chunk,offset); offset+=chunk.length; }
          let body, invalidUTF8 = false; try { body = new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes); } catch { body = new TextDecoder('utf-8',{ignoreBOM:true}).decode(bytes); invalidUTF8 = true; }
          return {...result,network_requests:1,status:response.statusCode,url:request.url,redirect_followed:false,headers,body,body_invalid_utf8:invalidUTF8,body_truncated:truncated};
        };
        result = snapshot(false);
        response.on('data',chunk => { const remaining = 65536-count; chunks.push(chunk.subarray(0,remaining)); count += Math.min(remaining,chunk.length); result = snapshot(false); if (chunk.length > remaining) { resolve(snapshot(true)); response.destroy(); } });
        response.on('end',() => resolve(snapshot(false)));
        response.on('error',error => reject(capturedClientFailure(controller.signal.aborted ? 'timeout' : 'response_read',controller.signal.aborted ? 'Request deadline expired; no automatic retry occurred.' : 'Response body could not be read completely.',snapshot(true))));
      });
      outbound.on('error',error => reject(error));
      outbound.end(request.body);
    });
    return capturedClientValidateResponse(result,policy);
  } catch (error) {
    if (error.name === 'ClientError') throw error;
    if (result.status) result.body_truncated = true;
    throw capturedClientFailure(controller.signal.aborted ? 'timeout' : result.status ? 'response_read' : 'network',controller.signal.aborted ? 'Request deadline expired; no automatic retry occurred.' : 'Transport failed; the server outcome may be unknown.',result);
  } finally { clearTimeout(timer); }
}

function capturedClientProject(source, mode) {
  if (!['raw','redacted_copy'].includes(mode)) throw new TypeError('Choose raw or explicitly redacted project export.');
  const raw = mode === 'raw', input = raw ? source.input : capturedClientRedactInput(source.input);
  let origin = null; try { origin = new URL(input.url).origin; } catch { /* Explicit unknown. */ }
  const provenance = {format:'reb-client-project-v1',mode,operation:'request-001',service:'service-001',observed_origin:origin,
    source_kind:source.kind,source_identity:source.identity,problems:source.problems,
    capture_identity:source.kind === 'capture' ? source.identity : source.capture?.identity ?? null,
    capture_relation:source.kind === 'capture' ? 'Exact selected retained capture snapshot.' : source.capture ? source.capture.relation : 'No exact source-capture linkage is retained for this run; none was guessed.',
    limitations:['One observed operation only; no endpoint discovery or generated service schema.',
      'Retained CDP representations are not original HTTP wire bytes; duplicate wire headers, original casing/order and extra-info headers may be absent.',
      'HTTP clients normalize URLs and headers. TLS, compression, CORS, storage and cookies differ from the original browser.',
      'Default Go uses standard HTTP/1.1; an optional pinned Mimic build has one explicit Chrome133/Linux profile, with unverified browser equivalence. No ambient proxy, cookie jar, certificate bypass or automatic decompression.',
      'Both clients send only the reviewed headers, credentials and cookies included, keep no cookie jar and stop redirects; optional response checks must be configured explicitly. Repeater follows redirects.',
      'Missing, binary, multipart or truncated request representations require explicit configuration; no prefix is claimed complete.',
      'Raw files can contain credentials or personal data. Redacted names, paths and provenance can still be sensitive. Review before sharing.']};
  const files = [], add = (path,text) => files.push({path:'reb-client-project/'+path,text}), json = value => JSON.stringify(value,null,2)+'\n';
  add('provenance.json',json(provenance));
  if (source.kind === 'capture') add('evidence/capture.json',json(capturedClientCaptureCopy(source.evidence,mode)));
  else {
    const evidence = JSON.parse(JSON.stringify(source.evidence));
    if (!raw) {
      for (const request of [evidence.request,evidence.resolved_request]) if (request) {
        request.url = capturedClientRedactUrl(request.url); request.body = '<redacted>';
        request.headers = request.headers.map(header => ({...header,value:'<redacted>'}));
      }
      if (evidence.response) { evidence.response.url = capturedClientRedactUrl(evidence.response.url); evidence.response.body = '<redacted>'; evidence.response.body_sha256 = null;
        evidence.response.headers = evidence.response.headers.map(header => ({...header,value:'<redacted>'})); if (evidence.response.error) evidence.response.error = '<redacted>'; }
    }
    add('evidence/repeater-run.json',json({format:'reb-client-run-evidence-v1',mode,run:evidence}));
    if (source.capture) add('evidence/capture.json',json(capturedClientCaptureCopy(source.capture.evidence,mode)));
  }
  add('requests/request-001.json',json(input));
  add('config.example.json',json({configVersion:'reb-client-config-v1',allowedOrigin:'',request:null,transport:{mode:'standard',browserProfile:null},timeoutMs:null,redirectPolicy:'manual',cookiePolicy:'omit',responseChecks:{statuses:[],contentType:null,jsonFields:[]}}));
  for (const [path,text] of Object.entries(capturedClientTemplates.capturedClientGoFiles())) add(path,text);
  add('.gitignore','config.json\n.env*\nrequests/*.json\nevidence/\nprovenance.json\n');
  add('package.json',json({name:'reb-observed-client',private:true,type:'module',engines:{node:'>=22'},scripts:{example:'node examples/request-001.mjs',send:'node examples/request-001.mjs --send'}}));
  add('src/client.mjs',`// Generated local client. Inputs are data, never evaluated code.\n${capturedClientIssues.toString()}\n${capturedClientFailure.toString()}\n${capturedClientConfig.toString()}\n${capturedClientJSON.toString()}\n${capturedClientInputJSON.toString()}\n${capturedClientValidateResponse.toString()}\n${capturedClientSend.toString()}\nexport {capturedClientSend as sendRequest,capturedClientJSON as parseClientJSON,capturedClientInputJSON as parseInputJSON};\n`);
  add('src/services/service-001.mjs',"import {readFile} from 'node:fs/promises';\nimport {sendRequest,parseClientJSON,parseInputJSON} from '../client.mjs';\nconst read = async (path,strict=false) => (strict?parseInputJSON:parseClientJSON)(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(await readFile(new URL(path,import.meta.url))));\nexport async function request001(options = {}) {\n  const [input,provenance] = await Promise.all([read('../../requests/request-001.json',true),read('../../provenance.json')]);\n  return sendRequest(input,{...options,provenance});\n}\n");
  add('examples/request-001.mjs',"import {readFile} from 'node:fs/promises';\nimport {request001} from '../src/services/service-001.mjs';\nimport {parseInputJSON} from '../src/client.mjs';\nconst args = process.argv.slice(2);\nif(args.some(arg=>arg!=='--send') || args.length>1) throw new Error('Usage: node examples/request-001.mjs [--send]');\nlet config = {};\ntry {config=parseInputJSON(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(await readFile(new URL('../config.json',import.meta.url))));} catch(error) {if(error.code!=='ENOENT')throw error;}\ntry { console.log(JSON.stringify(await request001({config,send:args.includes('--send')}),null,2)); } catch(error) { console.error((error.code ?? 'client_error')+': '+error.message); if(error.result?.network_attempted) console.error(error.result.instruction); process.exitCode=1; }\n");
  add('README.md',capturedClientTemplates.capturedClientReadme(mode));
  return {files,provenance,bytes:capturedClientZip(files)};
}

// CommonJS entry point for the offline exporter; browser script behavior is unchanged.
if (typeof module === 'object' && module?.exports && typeof require === 'function') module.exports = {capturedClientSource,capturedClientProject,capturedClientJSON,capturedClientZip};
