// The captured values, hosts, counts and artifact IDs of the rendered UI
// fixture that its builders share. evidence-fixture.mjs re-exports the ones
// the rendered tests check.

// Captured values that would execute if any renderer inserted them as HTML.
export const HOSTILE_URL = 'inert.test<svg/onload=window.__rebInjected=1>';
export const HOSTILE_URL_MARKER = 'onload=window.__rebInjected=1';
export const HOSTILE_SOURCE_URL = 'https://inert.test/<b id=reb-injected-markup>source</b>.js';
export const HOSTILE_SOURCE_MARKER = '<img src=x onerror="window.__rebInjected=2">';
// Guest bytecode is binary. Markup inside it must reach the hex view as inert
// printable text, and invalid UTF-8 must not become decoded text.
export const HOSTILE_BYTECODE_MARKUP = '<img src=x onerror="window.__rebInjected=3">';
export const SYNTHETIC_REQUEST_COUNT = 72;
// The reasons a live page produced when its Wasm br_table and call_indirect
// interpreters exhausted their 16-observation budgets. Sampling limits in the
// vm category, never queue drops or Traffic and Fingerprinting loss.
export const NAMED_GAP_REASONS = ['native_wasm_dispatch_budget_incomplete', 'native_wasm_indirect_budget_incomplete'];
export const SOURCE_LINE_COUNT = 400;
// A content-capture POST whose target and retained body carry markup that would
// execute if rendered as HTML, and a metadata-only POST (native-network-v2.md).
export const REQUEST_BODY_HOST = 'api.body.test';
export const REQUEST_BODY_TARGET = '/getcaptcha/site-key?s=<svg/onload=window.__rebInjected=5>';
export const REQUEST_BODY_MARKER = '<img src=x onerror="window.__rebInjected=4">';
export const METADATA_BODY_HOST = 'api.metadata.test';
// A content-session response body (native-network-v3.md) whose JSON carries markup.
export const RESPONSE_BODY_HOST = 'api.response.test';
// A content-session POST from an older browser, recorded as it recorded it:
// its target's first 116 bytes, the rest refused by that browser's request
// content budget, and its body and response refused by their budgets
// (native-network-v2.md target retention 4 and version 1 body state 10, v3
// version 1 response state 12). Current capture emits none of these.
export const BUDGET_HOST = 'api.budget.test';
export const BUDGET_TARGET = `/collect/batch?session=fixture&events=${'e'.repeat(160)}`;
// A current content-session POST whose body and response the artifact
// receiver refused to keep its free-disk reserve (native-network-v3.md request
// body version 2 and response body version 3, state 13).
export const DISK_RESERVE_HOST = 'api.disk-reserve.test';
// Rows only the renderer finishes (protocol/native-network-v3.md).
export const MEMORY_CACHE_HOST = 'cdn.memory.test';
export const MEMORY_CACHE_TARGET = '/sprite.png?v=3';
export const SERVICE_WORKER_FAILED_HOST = 'api.worker.test';
// A service worker's end the renderer could not join to its start: End lost.
export const SERVICE_WORKER_LOST_HOST = 'api.lost.test';
const FIXTURE_TAB_ID = 1;
// A service worker's install-time fetch, linked to the tab that registered it.
export const REGISTRANT_HOST = 'sw.install.test';
// Body cases (protocol/native-network-v3.md "Bodies the proxy never sees"): a
// retained response and the memory-cache reuse naming it, a service worker's
// answer and its own fetch of the same URL, a partial stream and a binary body
// past one hex window, in renderer stream BODY_CASE_PROCESS.
export const BODY_CASE_PROCESS = 4949;
export const REUSED_HOST = 'cdn.reused.test';
export const REUSED_MARKER = '<img src=x onerror="window.__rebInjected=10">';
export const REUSED_TARGET = '/sprite.json?v=1';
export const WORKER_ANSWER_HOST = 'feed.worker.test';
export const PARTIAL_HOST = 'events.partial.test';
export const HEX_BODY_HOST = 'blob.hex.test';
export const HEX_BODY_BYTES = 600 * 1024;
export const RESPONSE_BODY_MARKER = '<img src=x onerror="window.__rebInjected=9">';
export const HEADER_VALUE_MARKER = '<img src=x onerror="window.__rebInjected=7">';
// A content-session request the HTTP cache answered: provisional headers
// only, with the reason ("Missing final blocks" in native-network-v3.md).
export const CACHED_HEADERS_HOST = 'cdn.cached.test';
export const COOKIE_VALUE_MARKER = '<img src=x onerror="window.__rebInjected=8">';
// A retained glue script for Track calls: the real window.hsw binder, decoys
// in a string and a comment that must never match, and two definitions of
// o.dup that must be refused as ambiguous. Context lines carry markup as text.
export const INVOCATION_ARTIFACT_ID = '330';
export const INVOCATION_SOURCE = "var s='window.hsw=function(a){}';/* window.hsw=function(b){} <img src=x onerror=\"window.__rebInjected=6\"> */\n" +
  '(function(){window.hsw=function(aGh,jR,qN){if(0===aGh)return Mk().then(function(){return awb(jR)});return qN}})();\n' +
  "o.dup=function(d){return '<img src=x onerror=\"window.__rebInjected=7\">'};if(z){o.dup=function(e){return e}}\n";

// A one-line source map over 16 KiB, which Sources opens pretty-printed (#433).
export const MINIFIED_ARTIFACT_ID = '332';
const MINIFIED_SOURCE_MAP = JSON.stringify({version: 3, file: 'vendor.min.js',
  sources: Array.from({length: 400}, (_, index) => `src/module-${index}.js`),
  names: Array.from({length: 6000}, (_, index) => `n${index.toString(36)}`), mappings: 'AAAA,SAASA,CAAC;'.repeat(12000)});

export {FIXTURE_TAB_ID, MINIFIED_SOURCE_MAP};
