#!/usr/bin/env node
// Copy as cURL and Copy as fetch, run for real: each generated command is
// executed by curl in a shell, or evaluated as fetch, against a loopback
// server that records exactly what arrives.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {createServer} from 'node:http';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {runInNewContext} from 'node:vm';

const require = createRequire(import.meta.url);
const {trafficCurl, trafficFetch, trafficCopyGaps, trafficHarEntry, trafficClipboardWrite} = require('../apps/research-ui/traffic_copy.js');

const received = [];
const server = createServer((request, response) => {
  const chunks = [];
  request.on('data', chunk => chunks.push(chunk));
  request.on('end', () => {
    received.push({method: request.method, url: request.url, headers: request.headers, raw: request.rawHeaders, body: Buffer.concat(chunks)});
    response.end('ok');
  });
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

// The shell reads the command from its input, as it does when one is pasted:
// Linux refuses a single argument over 128 KiB, and a copied body can be longer.
function shell(command) {
  return new Promise((resolve, reject) => {
    const child = execFile('/bin/sh', ['-s'], {timeout: 30000},
      (error, stdout, stderr) => error ? reject(new Error(`${error.message}\n${stderr}`)) : resolve(stdout));
    child.stdin.end(`${command} --silent --show-error --output /dev/null\n`);
  });
}
async function run(entry) {
  received.length = 0;
  await shell(trafficCurl(entry));
  const viaCurl = received.pop();
  // The copied text is a complete statement: evaluated as written, it sends the request.
  const response = await new Function(`return ${trafficFetch(entry).replace(/;$/, '')}`)();
  await response.text();
  const viaFetch = received.pop();
  return [viaCurl, viaFetch];
}
const header = (name, value, extra = {}) => ({name, value, ...extra});

// Quotes, a newline and a captured cookie travel as captured; pseudo and
// framing headers are left for the client to compute.
const tricky = `it's "quoted" $HOME \`date\` \\ done`;
// WHATWG URLs percent-encode ' in a query, so the target is written that way.
const query = encodeURIComponent(tricky).replaceAll("'", '%27');
const put = {
  _reb: {hop: 0, outcome: 'complete', url_complete: true},
  request: {method: 'PUT', url: `${origin}/items/7?q=${query}&n=1`, headers: [
    header(':authority', '127.0.0.1'), header('Host', 'stale.example'), header('Content-Length', '999'), header('Connection', 'close'),
    header('X-Quote', tricky), header('Cookie', 'sid=s3cr3t; theme=dark'), header('Content-Type', 'application/json')],
  postData: {mimeType: 'application/json', text: `{"note":"${tricky.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}",\n"n":1}`, _reb_state: 'complete'}}
};
for (const sent of await run(put)) {
  assert.equal(sent.method, 'PUT');
  assert.equal(sent.url, `/items/7?q=${query}&n=1`);
  assert.equal(sent.headers['x-quote'], tricky, 'shell metacharacters reach the server as text');
  assert.equal(sent.headers.cookie, 'sid=s3cr3t; theme=dark');
  assert.equal(sent.headers.host, `127.0.0.1:${server.address().port}`, 'the client computes Host from the URL');
  assert.equal(sent.body.toString(), put.request.postData.text);
  assert.equal(sent.headers['content-length'], String(Buffer.byteLength(put.request.postData.text)));
}
assert.doesNotMatch(trafficCurl(put), /-X 'PUT'.*-X/s);
assert.match(trafficCurl(put), /^curl '/);

// A POST with a body needs no -X; a GET without one sends no body.
const post = {_reb: {hop: 0}, request: {method: 'POST', url: `${origin}/form`, headers: [header('Content-Type', 'text/plain')],
  postData: {mimeType: 'text/plain', text: 'a=1&b=2', _reb_state: 'complete'}}};
assert.doesNotMatch(trafficCurl(post), / -X /);
for (const sent of await run(post)) assert.deepEqual([sent.method, sent.body.toString()], ['POST', 'a=1&b=2']);
const get = {_reb: {hop: 0}, request: {method: 'GET', url: `${origin}/plain`, headers: [header('Accept', '*/*')]}};
assert.equal(trafficCurl(get), `curl '${origin}/plain' \\\n  -H 'Accept: */*'`);
for (const sent of await run(get)) assert.deepEqual([sent.method, sent.body.length], ['GET', 0]);

// Bodies pages really send: a JSON body with quotes and newlines, a multipart
// form with CRLF framing, a NUL inside otherwise plain text, a body past what
// one shell argument may hold, and one the page sent without a type.
const boundary = '----WebKitFormBoundaryabc123';
const bodies = [
  ['application/json', '{"a":"it\'s \\"q\\"","b":"l1\\nl2"}\n\n'],
  ['application/x-www-form-urlencoded', "q=it%27s&note='a'%0A&empty="],
  [`multipart/form-data; boundary=${boundary}`,
    `--${boundary}\r\nContent-Disposition: form-data; name="n"\r\n\r\nline 1\r\nit's "2"\r\n--${boundary}--\r\n`],
  ['text/plain;charset=UTF-8', 'before\u0000after\u001b[0m é 漢 🙂\u0000'],
  ['application/json', JSON.stringify(Array.from({length: 42000}, (_, index) => index))],
  ['text/plain', '@not-a-file'],
  [null, 'untyped & "quoted"\n']
];
for (const [type, text] of bodies) {
  const entry = {_reb: {hop: 0, missing: []}, request: {method: 'POST', url: `${origin}/body`,
    headers: type === null ? [] : [header('Content-Type', type)], postData: {mimeType: type ?? '', text, _reb_state: 'captured'}}};
  for (const [index, sent] of (await run(entry)).entries()) {
    const via = `${type} by ${index ? 'fetch' : 'curl'}`;
    assert.equal(Buffer.compare(sent.body, Buffer.from(text)), 0, `${via}: the body arrives byte for byte`);
    assert.equal(sent.headers['content-type'], type ?? undefined, `${via}: the type is the captured one`);
  }
}
// An empty header is sent empty, and brackets in a URL are not a curl range.
const literal = {_reb: {hop: 0}, request: {method: 'GET', url: `${origin}/list?ids[]=1&set={a,b}`, headers: [header('X-Empty', '')]}};
{
  received.length = 0;
  await shell(trafficCurl(literal));
  assert.deepEqual(received.map(sent => [sent.url, sent.headers['x-empty']]), [['/list?ids[]=1&set={a,b}', '']]);
}

// A request may send a header more than once, in any casing. curl sends each
// line again; fetch joins the values of one name, as its own Headers do.
const repeated = {_reb: {hop: 0}, request: {method: 'GET', url: `${origin}/repeated`, headers: [header('X-Tag', 'one'), header('Accept', '*/*'),
  header('x-tag', 'two, three'), header('X-Tag', 'one'), header('Cookie', 'a=1'), header('Cookie', 'b=2')]}};
{
  const [viaCurl, viaFetch] = await run(repeated);
  const lines = (sent, name) => sent.raw.flatMap((field, index) => index % 2 === 0 && field.toLowerCase() === name ? [sent.raw[index + 1]] : []);
  assert.deepEqual(lines(viaCurl, 'x-tag'), ['one', 'two, three', 'one'], 'curl sends every line of a repeated header');
  assert.deepEqual(lines(viaCurl, 'cookie'), ['a=1', 'b=2']);
  assert.equal(viaFetch.headers['x-tag'], 'one, two, three, one', 'fetch sends every value of a repeated header, in order');
  assert.equal(viaFetch.headers.cookie, 'a=1; b=2');
}
assert.equal(trafficFetch(get), `fetch("${origin}/plain", {\n  "method": "GET",\n  "headers": [\n    ["Accept", "*/*"]\n  ]\n});`);
assert.match(trafficFetch({request: {method: 'GET', url: origin, headers: []}}), /"headers": \[\]\n/);

// Bytes that are not text go through the shell's base64 decoder into stdin.
const bytes = Buffer.from([0, 1, 2, 255, 254, 10, 13, 39, 34]);
const binary = {_reb: {hop: 0}, request: {method: 'POST', url: `${origin}/upload`, headers: [header('Content-Type', 'application/octet-stream')],
  postData: {mimeType: 'application/octet-stream', text: '', _reb_base64: bytes.toString('base64'), _reb_state: 'complete'}}};
for (const sent of await run(binary)) assert.deepEqual(sent.body, bytes, 'binary bodies arrive byte for byte');

// What a copy cannot carry is said, not hidden: the hop names it in _reb.missing.
assert.deepEqual(trafficCopyGaps(put), []);
const missing = {_reb: {hop: 0, url_complete: false, request_body: 'not_captured_body_kind', missing: [
  {part: 'url', reason: 'target_cut'}, {part: 'request_headers', reason: 'credential_values_withheld'},
  {part: 'response_headers', reason: 'credential_values_withheld'}, {part: 'request_body', reason: 'not_captured_body_kind'},
  {part: 'response_body', reason: 'pending'}]}, request: {method: 'POST', url: `${origin}/cut`,
  headers: [header('Authorization', '', {_reb_withheld: true, _reb_value_bytes: 12})], postData: {mimeType: '', text: '', _reb_state: 'not_captured_body_kind'}}};
assert.deepEqual(trafficCopyGaps(missing), ['its URL is not whole', 'credential values were withheld',
  'it sends no body (not captured: body kind)'], 'only what the request lacks concerns a copy');
assert.doesNotMatch(trafficCurl(missing), /Authorization/, 'a withheld value is not copied as an empty header');
const gapsOf = (part, reason) => trafficCopyGaps({_reb: {hop: 0, missing: [{part, reason}]}, request: {method: 'POST', url: origin, headers: []}});
assert.deepEqual(gapsOf('request_body', 'artifact_mismatch'), ['it sends no body (its stored bytes fail their SHA-256 check)']);
// No postData at all: the case that used to copy an empty POST in silence.
assert.deepEqual(gapsOf('request_body', 'no_record'), ['it sends no body (none was recorded)']);
assert.deepEqual(gapsOf('request_headers', 'network_block_not_reported'), ['its headers are the browser\'s, not the ones the network sent']);

// The row's first hop, read from the backend with credential values asked for.
const answers = [];
const fetcher = (url, init) => { answers.push([url, init.cache]); return Promise.resolve(next); };
let next = {ok: true, status: 200, json: async () => ({log: {entries: [{_reb: {hop: 1}}, {_reb: {hop: 0}, request: get.request}], _reb: {complete: true}}})};
assert.equal((await trafficHarEntry('R 7', fetcher)).request.url, get.request.url);
assert.deepEqual(answers.at(-1), ['/api/requests/har?rows=R+7&credential_values=1', 'no-store']);
next = {ok: true, status: 200, json: async () => ({log: {entries: [{_reb: {outcome: 'unlinked'}, request: get.request}], _reb: {complete: true}}})};
assert.equal((await trafficHarEntry('R8', fetcher))._reb.outcome, 'unlinked', 'an unlinked row is its own single entry');
// An archive that misses something still has the row; the entry says what.
next = {ok: true, status: 200, json: async () => ({log: {entries: [missing], _reb: {complete: false, error: null}}})};
assert.equal((await trafficHarEntry('R8', fetcher)).request.url, missing.request.url);
next = {ok: true, status: 200, json: async () => ({log: {entries: [], _reb: {complete: false, error: 'the store was replaced'}}})};
await assert.rejects(trafficHarEntry('R9', fetcher), /the store was replaced/);
next = {ok: false, status: 404, json: async () => ({error: 'No request row has ID R9'})};
await assert.rejects(trafficHarEntry('R9', fetcher), /No request row has ID R9/);
next = {ok: false, status: 502, json: async () => { throw new SyntaxError('not JSON'); }};
await assert.rejects(trafficHarEntry('R9', fetcher), /the backend returned 502/);

// The clipboard write starts at once and takes the text when it arrives. Like
// WebKit, this clipboard rejects a write whose text failed as NotAllowedError;
// the copy reports the text's own failure, and a refused write as refused.
const written = [];
let refuse = false;
globalThis.ClipboardItem = class { constructor(items) { this.items = items; } };
Object.defineProperty(globalThis, 'navigator', {configurable: true, value: {clipboard: {write: async ([item]) => {
  const blob = await item.items['text/plain'].catch(() => null);
  if (!blob || refuse) throw new DOMException('The request is not allowed by the user agent or the platform in the current context.', 'NotAllowedError');
  written.push(await blob.text());
}}}});
await trafficClipboardWrite(Promise.resolve('curl https://copied.test'));
assert.deepEqual(written, ['curl https://copied.test']);
await assert.rejects(trafficClipboardWrite(Promise.reject(new TypeError('the archive is incomplete'))), /the archive is incomplete/);
refuse = true;
await assert.rejects(trafficClipboardWrite(Promise.resolve('curl https://refused.test')), {name: 'NotAllowedError'});
assert.deepEqual(written, ['curl https://copied.test'], 'a failed or refused write puts nothing on the clipboard');

// The row menu opens the notice for a copy that lacks something: closed, it
// would read as a whole copy. A whole one says nothing unless that notice is up.
const notices = [], button = {};
let copied = missing;
const rowActions = runInNewContext(readFileSync(new URL('../apps/research-ui/traffic_selection.js', import.meta.url), 'utf8') + '\n;trafficRowActions', {
  state: {requests: [{id: 'R8', method: 'POST', path: missing.request.url}], sessionMode: 'live'}, elements: {requestCopyUrl: button},
  trafficIndexActive: () => true, clearTimeout: () => {}, setTimeout: () => 0,
  trafficClipboardWrite: text => text, trafficHarEntry: async () => copied, trafficCurl, trafficFetch, trafficCopyGaps,
  investigationNotice: (...notice) => notices.push(notice)
});
const copyCurl = () => rowActions('R8').find(action => action.label === 'Copy as cURL').run();
await copyCurl();
assert.deepEqual(notices.splice(0), [['Copied the cURL command, but its URL is not whole, and credential values were withheld, and it sends no body (not captured: body kind).', 'unavailable']]);
copied = put;
await copyCurl();
assert.equal(button.textContent, 'Copied');
assert.deepEqual(notices.splice(0), [['Copied the cURL command.']], 'a whole copy replaces the notice about the last one');
await copyCurl();
assert.deepEqual(notices, []);

server.close();
console.log('PASS Copy as cURL and Copy as fetch send the captured method, URL, headers and text or binary body as captured, leave framing to the client, send JSON, form, multipart, NUL, large and untyped bodies byte for byte, report withheld values, unretained bodies and partial URLs, read the row\'s first hop, open a notice for a copy that lacks something, and report why a clipboard write failed');
