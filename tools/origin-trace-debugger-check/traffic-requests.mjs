// Traffic workspace: rows and lifecycle focus, request signal profiles,
// related VM linkage, Analyst and JWT result validators, Evidence refresh,
// the request inspector, request body loading and Fingerprinting pivots.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {checkVmRequestLinkageUI} from '../check-vm-request-linkage-ui.mjs';
import {evidenceModelsSource} from '../evidence-models-source.mjs';
import {appSection, root, sourceFactsUI, trafficDocument, TrafficFixtureNode, uiRequest} from './harness.mjs';
import {packageGolden} from './evidence-package.mjs';
import {retainedTraffic, trafficSource, trafficUI} from './traffic-table-comparison.mjs';

const ledger = new TrafficFixtureNode();
const rowOptions = {selectedId: "3", newIds: new Set(["3"]), onSelect() {}, onKey() {}};
trafficUI.renderTrafficRows(ledger, retainedTraffic.slice(0, 500), rowOptions);
assert.equal(ledger.children[0].children[1].textContent, "Pending");
assert.equal(ledger.children[0].children[2].textContent, "XHR/F");
assert.equal(ledger.children[0].children[2].title, "Fetch/XHR");
const selectedRow = ledger.children[3];
selectedRow.focus(); ledger.scrollTop = 84;
assert(selectedRow.classList.contains("is-new"));
for (const callback of selectedRow.listeners.get("animationend")) callback();
const pendingName = selectedRow.children[0];
trafficUI.renderTrafficRows(ledger, retainedTraffic.slice(0, 500), rowOptions);
assert.equal(ledger.children[3], selectedRow);
assert.equal(selectedRow.children[0], pendingName);
assert(!selectedRow.classList.contains("is-new"));
for (const patch of [{status: 200, time: 4}, {status: 503, failed: true, time: 6}]) {
  const changed = retainedTraffic.slice(0, 500); changed[3] = {...changed[3], ...patch};
  trafficUI.renderTrafficRows(ledger, changed, rowOptions);
  assert.equal(ledger.children[3], selectedRow);
  assert.equal(trafficDocument.activeElement, selectedRow);
  assert.equal(ledger.scrollTop, 84);
  assert(!selectedRow.classList.contains("is-new"));
}
assert.equal(selectedRow.children[1].textContent, "Failed");
trafficUI.renderTrafficRows(ledger, retainedTraffic.slice(1, 501), rowOptions);
assert.equal(ledger.children[2], selectedRow);
assert.equal(ledger.scrollTop, 56, "Retained-window eviction preserves the first visible row anchor");
assert.equal(trafficDocument.activeElement, selectedRow);
trafficUI.renderTrafficRows(ledger, retainedTraffic.slice(4, 504), rowOptions);
// A focused row that leaves the mounted rows leaves focus on the list, never on a row it did not select.
assert.equal(trafficDocument.activeElement, ledger);
assert.equal(ledger.children.length, 2 + 40 + 8 + 1, "Only the rows near the view mount, with a spacer for the rest");
assert.equal(ledger.children[0].getAttribute("aria-setsize"), "500");
const details = new TrafficFixtureNode();
// Native rows carry no headers or response bodies: General shows coverage and
// the URL, the body is on Payload (check-traffic-payload-ui.mjs), and search
// never reads beyond URL, method and status.
let selectedTraffic = uiRequest("inspect", {status: 200, hostOnly: true, path: "fixture.invalid"});
trafficUI.renderTrafficDetails(details, selectedTraffic);
const generalSection = details.querySelector(".traffic-general");
assert.match(details.textContent, /The request body is on the Payload tab\. Response bodies are on the Response tab\./);
assert.match(details.textContent, /headers and body bytes are recorded only in content capture sessions/);
assert.match(details.textContent, /host only; path and query not captured/);
{
  const bodyDetails = new TrafficFixtureNode();
  const live = (requestBody, extra = {}) => ({...uiRequest("body", {status: 200, origin: "live",
    path: "https://api.hcaptcha.test/checksiteconfig?v=1", hostOnly: false, targetKind: "url"}), body: requestBody, ...extra});
  trafficUI.renderTrafficDetails(bodyDetails, live({state: "captured", artifactId: "901"}));
  assert.equal(bodyDetails.querySelector(".traffic-body"), null, "General has no request body section");
  trafficUI.renderTrafficDetails(bodyDetails, live(null, {urlTruncated: true, targetLength: 412}));
  assert.match(bodyDetails.textContent, /truncated; the original path and query are 412 bytes\)/);
  trafficUI.renderTrafficDetails(bodyDetails, live(null, {urlTruncated: true, targetLength: 412,
    fullTarget: {retention: "not_retained_session_budget"}}));
  assert.match(bodyDetails.textContent, /412 bytes; the full target was not retained: the request content budget was used, a limit of the browser that recorded this session\. Current capture keeps every body and target whole\)/);
  trafficUI.renderTrafficDetails(bodyDetails, live(null, {urlTruncated: true, targetLength: 412, fullTarget: {retention: "retained"}}),
    "", {status: "ready", complete: true, url: "https://api.hcaptcha.test", text: "/checksiteconfig?v=1&full"});
  assert.match(bodyDetails.textContent, /https:\/\/api\.hcaptcha\.test\/checksiteconfig\?v=1&full/);
  assert.doesNotMatch(bodyDetails.textContent, /Request URL truncated/);
  // The net error names are the list of the Chromium version the browser is
  // built from: a new pin needs that version's net/base/net_error_list.h.
  const pinned = (await readFile(join(root, "browser/config/chromium.rev"), "utf8")).trim();
  const listed = /net_error_list\.h of\n\/\/ Chromium ([0-9.]+),/.exec(await readFile(join(root, "apps/research-ui/traffic_view.js"), "utf8"))?.[1];
  assert.equal(listed, pinned, "traffic_view.js names the Chromium version its net errors come from: take the pinned version's list");
  assert.equal(trafficUI.trafficNetError(-10004), "ens offchain lookup not selected · net::ERR_ENS_OFFCHAIN_LOOKUP_NOT_SELECTED (-10004)");
  // Why a request failed is in words with its net error, not a bare code, and
  // a stored native row does not call itself live.
  for (const [errorCode, reason] of [
    [-122, "Failed: the connection negotiated no protocol this request can use, such as HTTP/2 · net::ERR_ALPN_NEGOTIATION_FAILED (-122)"],
    [-126, "Failed: ssl bad record mac alert · net::ERR_SSL_BAD_RECORD_MAC_ALERT (-126)"],
    [-99999, "Failed: net error -99999"], [0, "Failed · no error code was recorded"]]) {
    const failed = live(null, {status: "failed", failed: true, errorCode});
    trafficUI.renderTrafficDetails(bodyDetails, failed);
    const values = bodyDetails.querySelectorAll(".traffic-general-value").map(node => node.textContent);
    assert.equal(values[3], reason); assert.equal(values[4], "Native capture");
    const row = new TrafficFixtureNode();
    trafficUI.renderTrafficRows(row, [failed], {newIds: new Set(), onSelect() {}, onKey() {}});
    assert.equal(row.children[0].children[1].title, reason);
  }
  // A request stopped after its response began has no transferred length, and as its resource what arrived.
  for (const [extra, size, title] of [
    [{resourceSize: 899}, /^\D899 B$/, "Transferred: not recorded, because the request ended early.\nResource: 899 bytes arrived before it did."],
    [{failed: false, interrupted: true, resourceSize: 1}, /^\D1 B$/, /1 byte arrived/], [{}, /^\D$/, /ended early\.\nResource: not recorded\./],
    [{transferSize: 0, resourceSize: 0}, /^0 B0 B$/, /Transferred: 0 bytes\./],
    [{failed: false}, /^\D$/, /Transferred: no completion record\./]]) {
    const row = new TrafficFixtureNode();
    trafficUI.renderTrafficRows(row, [live(null, {status: "failed", failed: true, errorCode: -3, transferSize: null, resourceSize: null, ...extra})],
      {newIds: new Set(), onSelect() {}, onKey() {}});
    const cell = row.querySelector(".request-size");
    assert.match(cell.textContent, size);
    if (typeof title === "string") assert.equal(cell.title, title); else assert.match(cell.title, title);
  }
  // Spread copies the other realm's object so prototypes compare equal.
  assert.deepEqual({...trafficUI.trafficTargetParts(live(null, {urlTruncated: true}))},
    {name: "checksiteconfig?v=1…", host: "api.hcaptcha.test"});
  assert.deepEqual({...trafficUI.trafficTargetParts({path: "api.test/opaque", targetKind: "path", hostOnly: false})},
    {name: "opaque", host: "api.test"});
  // The name is the last segment plus the query; a root path is named by its host.
  for (const [target, name, host] of [["/a/b/", "b/", "api.test"], ["/", "api.test", ""], ["/?q=1", "?q=1", "api.test"]]) {
    assert.deepEqual({...trafficUI.trafficTargetParts({path: `https://api.test${target}`, target, host: "api.test", targetKind: "url"})}, {name, host});
  }
  assert.deepEqual({...trafficUI.trafficTargetParts({path: "fixture.invalid", hostOnly: true})}, {name: "fixture.invalid", host: ""},
    "a host-only row has no host sublabel");
}
assert.equal(details.querySelector(".exchange-pane"), null, "No request/response panes for native rows");
selectedTraffic = {...selectedTraffic, status: 404};
trafficUI.renderTrafficDetails(details, selectedTraffic);
assert.equal(details.querySelector(".traffic-general"), generalSection, "Status updates reuse the General view");
assert.match(details.textContent, /404/);
{
  // Before a request index answer holds the row, the window's Pending says so;
  // End lost, once the index names it, needs no qualifier.
  const status = () => details.querySelector(".traffic-general").querySelectorAll(".traffic-general-value")[3].textContent;
  const waiting = {...selectedTraffic, status: "pending", origin: "live"};
  trafficUI.renderTrafficDetails(details, waiting, "", null, true);
  assert.equal(status(), "Pending · not yet checked against the request index");
  trafficUI.renderTrafficDetails(details, {...waiting, provisionalStatus: 200}, "", null, true);
  assert.equal(status(), "Pending · provisional HTTP 200 · not yet checked against the request index");
  trafficUI.renderTrafficDetails(details, waiting, "", null, false);
  assert.equal(status(), "Pending", "A row the index answered for reads Pending alone");
  trafficUI.renderTrafficDetails(details, {...waiting, endLost: true, status: "incomplete"}, "", null, true);
  assert.equal(status(), "End lost");
  trafficUI.renderTrafficDetails(details, selectedTraffic);
}
const legacy = uiRequest("legacy", {exchange: {response: {state: "available", text: "legacy-body-needle", headers: [["x-legacy", "needle"]]}}});
assert.equal(trafficUI.trafficSearchRequests([legacy], "legacy-body-needle").matches.size, 0, "Search ignores CDP-era exchange bodies");
assert.equal(trafficUI.trafficSearchRequests([legacy], "/legacy").matches.size, 1);
trafficUI.renderTrafficDetails(details, legacy);
assert.doesNotMatch(details.textContent, /legacy-body-needle|x-legacy/, "General view never renders a CDP-era exchange");
trafficUI.renderTrafficDetails(details, null, "Selected request left the retained window.");
assert.match(details.textContent, /left the retained window/);
console.log("PASS Traffic 500-row paging, sorting, anchored eviction, stable lifecycle focus, one-shot arrivals, General-only native coverage and URL/method/status search (DOM fixture; not rendered QA)");


// Request profiles belong to an exact retained request, even while headers or
// JSON bodies are pending. Exercise production selection, validation and commit.
const signalProfileSource = evidenceModelsSource(root) +
  appSection('      function requestSignalRoot(', '      function signalEventKey(') +
  appSection('      function requestSignalProfileSelection(', '      function renderFields(') +
  ';({refresh:refreshRequestSignalProfile,selection:requestSignalProfileSelection,validate:isRequestSignalProfile})';
function signalProfileFixture() {
  const requests = [1, 2].map(id => ({id:`r${id}`, origin:'live', events:[{
    session_id:'11', request_id:String(id), process_id:17, sequence_number:String(id), type:'request_started'
  }]}));
  const state = {requests, selectedRequestId:'r1', signalProfileGeneration:0, inspectorTab:'signals',
    signalProfile:null, signalProfileKey:null, signalProfileEtag:null, signalProfileStatus:'idle', signalProfileError:null};
  const calls = [], renders = [], location = {protocol:'http:'};
  const fixture = {state, calls, renders, location, reply:() => signalProfileResponse(signalProfileBody(1))};
  Object.assign(fixture, runInNewContext(signalProfileSource, {
    state, location, URLSearchParams, TextDecoder,
    document:{querySelector:() => ({hidden:false})},
    renderInspector:() => renders.push('inspector'), renderFingerprintActivity:() => renders.push('fingerprinting'),
    fetch:(url, options) => {calls.push({url, options}); return fixture.reply();}
  }));
  return fixture;
}
function signalProfileBody(id, category = id === 1 ? 'canvas' : 'webgl') {
  return {protocol_version:1, document_kind:'request-signal-profile', session_id:'11', request_id:String(id),
    root_event:{process_id:17, sequence_number:String(id)}, initiator_event:null, navigation_id:'1', frame_id:'1',
    signals:[{category, relation:'parent_chain', confidence:'observed', event_count:'1',
      first_event:{process_id:17, sequence_number:'7'}, last_event:{process_id:17, sequence_number:'7'}}],
    coverage:{parent_depth:1, parent_depth_limit:32, copied_from_initiator:false, retention_truncated:false,
      parent_depth_limited:false, count_saturated:false}};
}
function signalProfileResponse(body, status = 200, etag = 'profile-etag') {
  return {status, ok:status === 200, headers:{get:() => etag}, json:async () => body};
}
function signalProfileDeferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => {resolve = yes; reject = no;});
  return {promise, resolve, reject};
}
for (const sameRequest of [false, true]) {
  for (const outcome of ['valid', 'malformed', 'rejected']) {
    const fixture = signalProfileFixture(), held = signalProfileDeferred(), reading = signalProfileDeferred();
    fixture.reply = () => ({...signalProfileResponse(null), json:() => {reading.resolve(); return held.promise;}});
    const pending = fixture.refresh(); await reading.promise;
    const next = signalProfileBody(sameRequest ? 1 : 2, 'webgl');
    fixture.state.selectedRequestId = sameRequest ? 'r1' : 'r2';
    fixture.reply = () => signalProfileResponse(next, 200, 'new-etag');
    await fixture.refresh();
    const renders = fixture.renders.length, key = fixture.state.signalProfileKey;
    if (outcome === 'rejected') held.reject(new Error('Old JSON read failed'));
    else held.resolve(outcome === 'valid' ? signalProfileBody(1) : {});
    await pending;
    assert.equal(fixture.state.signalProfile, next, 'A superseded JSON body cannot replace current request evidence');
    assert.equal(fixture.state.signalProfileStatus, 'ready');
    assert.equal(fixture.state.signalProfileError, null);
    assert.equal(fixture.state.signalProfileEtag, 'new-etag');
    assert.equal(fixture.state.signalProfileKey, key);
    assert.equal(fixture.renders.length, renders, 'Superseded completion does not render');
  }
}
for (const status of [200, 304, 404, 500, 'rejected']) {
  const fixture = signalProfileFixture(), held = signalProfileDeferred();
  fixture.reply = () => held.promise;
  const pending = fixture.refresh(); fixture.state.selectedRequestId = 'r2';
  const next = signalProfileBody(2); fixture.reply = () => signalProfileResponse(next);
  await fixture.refresh(); const renders = fixture.renders.length;
  if (status === 'rejected') held.reject(new Error('Old fetch failed'));
  else held.resolve(signalProfileResponse(signalProfileBody(1), status));
  await pending;
  assert.equal(fixture.state.signalProfile, next); assert.equal(fixture.state.signalProfileStatus, 'ready');
  assert.equal(fixture.renders.length, renders);
}
for (const phase of ['headers', 'body', 'failure']) {
  for (const change of ['selection', 'session_id', 'request_id', 'process_id', 'sequence_number', 'evicted', 'ambiguous']) {
    const fixture = signalProfileFixture(), held = signalProfileDeferred(), reading = signalProfileDeferred();
    await fixture.refresh();
    fixture.reply = () => phase === 'headers' ? held.promise
      : {...signalProfileResponse(null), json:() => {reading.resolve(); return held.promise;}};
    const pending = fixture.refresh(); if (phase !== 'headers') await reading.promise;
    if (change === 'selection') fixture.state.selectedRequestId = 'r2';
    else if (change === 'evicted') fixture.state.requests = [];
    else if (change === 'ambiguous') fixture.state.requests.push(structuredClone(fixture.state.requests[0]));
    else fixture.state.requests[0].events[0][change] = change === 'process_id' ? 18 : '99';
    if (phase === 'failure') held.reject(new Error('Old body failed'));
    else held.resolve(phase === 'headers' ? signalProfileResponse(signalProfileBody(1)) : signalProfileBody(1));
    await pending;
    assert.equal(fixture.state.signalProfile, null, `${phase}/${change} retires evidence owned by the prior tuple`);
    assert.equal(fixture.state.signalProfileKey, null); assert.equal(fixture.state.signalProfileEtag, null);
    assert.equal(fixture.state.signalProfileStatus, 'error');
    assert.match(fixture.state.signalProfileError, /selected request.*changed/i);
  }
}
for (const field of ['session_id', 'request_id', 'process_id', 'sequence_number']) {
  const fixture = signalProfileFixture(); await fixture.refresh(); const previous = fixture.state.signalProfile;
  const foreign = signalProfileBody(1); foreign.signals = [];
  if (field === 'process_id' || field === 'sequence_number') foreign.root_event[field] = field === 'process_id' ? 18 : '99';
  else foreign[field] = '99';
  assert(fixture.validate(foreign), 'Foreign profile is structurally valid');
  fixture.reply = () => signalProfileResponse(foreign); await fixture.refresh();
  assert.equal(fixture.state.signalProfile, previous); assert.equal(fixture.state.signalProfileStatus, 'error');
  assert.match(fixture.state.signalProfileError, /different.*request|different.*event/i);
  assert.equal(fixture.state.signalProfileEtag, null);
}
for (const outcome of ['malformed', 'json', 'fetch', 'http']) {
  const fixture = signalProfileFixture(); await fixture.refresh(); const previous = fixture.state.signalProfile;
  fixture.reply = () => outcome === 'fetch' ? Promise.reject(new Error('Disconnected'))
    : outcome === 'json' ? {...signalProfileResponse(null), json:async () => {throw new SyntaxError('Invalid JSON');}}
      : signalProfileResponse({}, outcome === 'http' ? 500 : 200);
  await fixture.refresh();
  assert.equal(fixture.state.signalProfile, previous); assert.equal(fixture.state.signalProfileStatus, 'error');
  assert.equal(fixture.state.signalProfileEtag, null, 'A failed refresh requires a full validated retry');
  fixture.reply = () => signalProfileResponse(signalProfileBody(1)); await fixture.refresh();
  assert.equal(fixture.calls.at(-1).options.headers['If-None-Match'], undefined);
  assert.equal(fixture.state.signalProfileStatus, 'ready'); assert.equal(fixture.state.signalProfileError, null);
}
for (const status of [500, 503]) {
  const error = 'The store of request signal profiles (request-signals.jsonl) is not in this session';
  const fixture = signalProfileFixture(); fixture.reply = () => signalProfileResponse({error}, status); await fixture.refresh();
  assert.equal(fixture.state.signalProfileStatus, 'error'); assert.equal(fixture.state.signalProfileError, error);
}
{
  const fixture = signalProfileFixture(); await fixture.refresh(); const previous = fixture.state.signalProfile;
  fixture.reply = () => signalProfileResponse(null, 304); await fixture.refresh();
  assert.equal(fixture.state.signalProfile, previous); assert.equal(fixture.state.signalProfileStatus, 'ready');
  assert.equal(fixture.calls.at(-1).options.headers['If-None-Match'], 'profile-etag');
  fixture.state.selectedRequestId = 'r2'; fixture.reply = () => signalProfileResponse(null, 404); await fixture.refresh();
  assert.equal(fixture.state.signalProfile, null); assert.equal(fixture.state.signalProfileStatus, 'empty');
  assert.equal(fixture.calls.at(-1).options.headers['If-None-Match'], undefined);
  fixture.reply = () => signalProfileResponse(null, 304); await fixture.refresh();
  assert.equal(fixture.state.signalProfileStatus, 'empty');
  fixture.state.selectedRequestId = 'r1'; await fixture.refresh();
  assert.equal(fixture.state.signalProfile, null); assert.equal(fixture.state.signalProfileStatus, 'error');
  assert.equal(fixture.state.signalProfileEtag, null, 'An unsolicited 304 cannot authenticate a cache entry');
}
for (const unavailable of ['missing', 'sample', 'file']) {
  const fixture = signalProfileFixture(); await fixture.refresh(); const calls = fixture.calls.length;
  if (unavailable === 'missing') fixture.state.selectedRequestId = null;
  else if (unavailable === 'sample') fixture.state.requests[0].origin = 'sample';
  else fixture.location.protocol = 'file:';
  await fixture.refresh();
  assert.equal(fixture.state.signalProfile, null); assert.equal(fixture.state.signalProfileStatus, 'empty');
  assert.equal(fixture.state.signalProfileKey, null); assert.equal(fixture.state.signalProfileEtag, null);
  assert.equal(fixture.calls.length, calls);
}
{
  const fixture = signalProfileFixture(), held = signalProfileDeferred(), reading = signalProfileDeferred();
  fixture.reply = () => ({...signalProfileResponse(null), json:() => {reading.resolve(); return held.promise;}});
  const pending = fixture.refresh(); await reading.promise;
  fixture.state.requests = structuredClone(fixture.state.requests);
  held.resolve(signalProfileBody(1)); await pending;
  assert.equal(fixture.state.signalProfileStatus, 'ready', 'Unchanged exact tuples survive catalog object replacement');
}
console.log('PASS request signal profile late headers/bodies/errors, exact owner and response identity, cache recovery and unavailable states (production functions; not rendered QA)');
// Related VM uses an exact native request start; rows without one stay in Traffic.
await checkVmRequestLinkageUI(root);
console.log('PASS unlinked rows cannot become exact VM queries; native pivot preserved');

// Additive machine-readable failure reasons must not make the bundled UI
// reject its existing application result envelope. Exercise the actual validators.
const applicationResults = runInNewContext(
  evidenceModelsSource(root) +
  appSection("      const analystExactKeys =", "      function isLocalAnalystWorkspace") +
  appSection("      function isLocalAnalystResult", "      function analystFolder(") +
  appSection("      function isJwtInspection", "      function decoderBytesToBase64") +
  ";({isLocalAnalystResult,isJwtInspection,isJwtCreation})", {TextEncoder},
);
const analystResult = {protocol_version: 1, run_id: 1, script_id: 1, library_generation: 1,
  ok: false, outcome: "failed", result_type: "error", result_text: "", result_truncated: false,
  logs: [], logs_truncated: false, duration_ms: 1, error: "Synthetic failure"};
for (const [outcome, code] of [["failed", "application_failed"], ["cancelled", "cancelled"]]) {
  const legacy = {...analystResult, outcome};
  const annotated = {...legacy, code, details: {phase: "worker"}};
  assert(applicationResults.isLocalAnalystResult(legacy, legacy));
  assert(applicationResults.isLocalAnalystResult(annotated, legacy));
  for (const patch of [{code: "invented"}, {details: {}}, {details: {phase: "worker", raw: "private"}}, {details: {phase: "command_exchange"}}]) {
    assert.equal(applicationResults.isLocalAnalystResult({...annotated, ...patch}, legacy), false);
  }
}
// Runs have no deadline, so nothing reports timed_out any more.
assert.equal(applicationResults.isLocalAnalystResult({...analystResult, outcome: "timed_out"}, analystResult), false);
const completedAnalyst = {...analystResult, ok: true, outcome: "completed", error: ""};
assert(applicationResults.isLocalAnalystResult(completedAnalyst, completedAnalyst));
// Results and logs are kept whole, and a run lasts as long as it needs.
const wholeAnalyst = {...completedAnalyst, result_text: "x".repeat(4 * 1024 * 1024), duration_ms: 3_600_000,
  logs: Array.from({length: 5000}, (_, index) => ({level: "log", text: `${index} ${"y".repeat(2048)}`}))};
assert(applicationResults.isLocalAnalystResult(wholeAnalyst, wholeAnalyst));
assert.equal(applicationResults.isLocalAnalystResult({...completedAnalyst, code: "application_failed", details: {phase: "worker"}}, completedAnalyst), false);
const jwtCommon = {protocol_version: 1, ok: false, error: "Synthetic failure", duration_us: 1};
for (const [validate, legacy] of [
  [applicationResults.isJwtInspection, {...jwtCommon, algorithm: "", signature_status: "invalid", header_json: "", payload_json: "", token_bytes: 0, signature_bytes: 0}],
  [applicationResults.isJwtCreation, {...jwtCommon, token: ""}],
]) {
  assert(validate(legacy));
  const annotated = {...legacy, code: "application_failed", details: {}};
  assert(validate(annotated));
  for (const patch of [{code: "invented"}, {details: {raw: "private"}}, {code: undefined}, {details: undefined}, {ok: true}]) {
    assert.equal(validate({...annotated, ...patch}), false);
  }
  assert(validate({...legacy, ok: true, error: ""}));
}
console.log("PASS legacy and annotated Analyst/JWT failures, unchanged successes and bounded reason rejection");

// An unchanged event ETag must not prevent artifact-only updates reaching Evidence.
const packageRefreshState = {artifactRefreshing:false,artifactEtag:null,artifactCatalogSignature:null,artifacts:[],openArtifactIds:[],selectedArtifactId:null,sessionMode:'live'};
let packageRefreshBody={artifacts:packageGolden.records.artifacts.map(row=>({...row,...row.key}))}, packageRefreshSyncs=0;
// refreshArtifacts ends source_loading.js.
const sourceLoading=await readFile(join(root,'apps/research-ui/source_loading.js'),'utf8');
const packageArtifactRefresh=runInNewContext(appSection('      function sourceIdentity(', '      function capturedSources(') + sourceLoading.slice(sourceLoading.indexOf('      async function refreshArtifacts()'))+';refreshArtifacts',{
  canvasGalleryVisible:()=>false, retireCanvasPreviews(){},
  syncFloat32Panel(){}, // Actual Float32 host integration is exercised in check-float32-ui.mjs.
  sourceFactsFields:sourceFactsUI.sourceFactsFields, sourceFactsIdentity:sourceFactsUI.sourceFactsIdentity, state:packageRefreshState,location:{protocol:'http:'},fetch:async()=>Response.json(packageRefreshBody),isArtifactResponse:()=>true,
  renderShellStatus(){},renderSourceHealth(){},renderSources(){},renderFingerprintActivity(){},loadArtifactContent(){},loadWasmInspection(){},
  nativeCanvasCaptureDisplayLimit:10,document:{querySelector:()=>({hidden:true})},evidenceWorkspace:{sync(){}},evidencePackagePanel:{sync(){packageRefreshSyncs++;}}
});
await packageArtifactRefresh();assert.equal(packageRefreshState.artifacts.length,2);assert.equal(packageRefreshSyncs,1);
packageRefreshBody={artifacts:[]};await packageArtifactRefresh();assert.equal(packageRefreshState.artifacts.length,0);assert.equal(packageRefreshSyncs,2);
console.log('PASS artifact-only and empty-catalog refresh synchronize the Evidence panel');

// Background request eviction also happens outside Traffic; it must retire an
// Evidence operation immediately rather than waiting for the next view render.
const packageResetState={selectedRequestId:'evicted',originTraceGeneration:0,signalProfileGeneration:0};let packageResetContext;
const packageReset=runInNewContext(appSection('      function resetRequestSelection()', '      function renderRequestCount(')+';resetRequestSelection',{
  state:packageResetState,passiveSecurityPanel:{sync(){}},evidencePackagePanel:{sync(){packageResetContext=packageResetState.selectedRequestId;}}
});packageReset();assert.equal(packageResetContext,null);

// Every inspector render must refresh the strip from the same current request;
// lifecycle callers must not be able to leave a stale pending/status badge.
const summaryState = {selectedRequestId: "current", requests: [uiRequest("current")], inspectorTab: "general",
  trafficDetailOpen: true, trafficSelectionNotice: null};
const summaryElements = {};
for (const name of ["selectedMethod", "selectedStatus", "selectedUrl", "requestCopyUrl", "requestCollectionPivot", "requestInspector", "requestFilter"]) summaryElements[name] = new TrafficFixtureNode();
const summaryNodes = new Map(["#exchange-inspector", "#response-inspector", "#headers-inspector", "#cookies-inspector", "#payload-inspector", "#messages-inspector", ".traffic-grid", ".detail-pane", "#request-evidence-toggle", "#request-package-entry"].map(key => [key, new TrafficFixtureNode()]));
let renderedSummaryRequest, renderedHeadersRequest, renderedCookiesRequest;
const summaryTabs = ["general", "headers", "payload", "cookies"].map(name => Object.assign(new TrafficFixtureNode("button"), {dataset: {inspectorTab: name}}));
const summaryInspector = runInNewContext(
  appSection("      function updateSelectionSummary(", "      function selectRequest(") +
  appSection("      function followInspectorTabs(", "      function renderEvidence()") + ";renderInspector", {
    state: summaryState, elements: summaryElements, evidencePackagePanel: {sync() {}}, trafficCaptureExport: {sync() {}}, passiveSecurityPanel: {sync() {}}, capturedClientWorkflow: {sync() {}},
    document: {querySelectorAll: selector => selector === ".inspector-tab" ? summaryTabs : [], querySelector: selector => summaryNodes.get(selector)},
    renderTrafficDetails: (_container, request) => {renderedSummaryRequest = request;}, renderTrafficPayload() {},
    renderTrafficHeaders: (container, request) => {assert.equal(container, summaryNodes.get("#headers-inspector")); renderedHeadersRequest = request;},
    renderTrafficCookies: (container, request, _rerender, context) => {assert.equal(container, summaryNodes.get("#cookies-inspector")); renderedCookiesRequest = [request, context];},
    openTrafficRow: () => {}, openResolvedFrame: () => {}, trafficMessages: {render() {}, renderFacts() {}},
    // Body loading is outside this slice; its states are checked with traffic_view.js and check-traffic-payload-ui.mjs.
    requestBodyView: () => null, requestTargetView: () => null, requestContentViewKey: () => '', requestFullUrl: () => null,
  });
for (const [status, failed] of [["pending", false], [200, false], ["failed", true]]) {
  summaryState.requests = [{...summaryState.requests[0], status, failed}];
  summaryInspector();
  assert.equal(summaryElements.selectedStatus.textContent, String(status));
  assert.equal(summaryElements.selectedStatus.classList.contains("status-error"), failed);
  assert.equal(renderedSummaryRequest, summaryState.requests[0]);
}
summaryState.requests = [{...summaryState.requests[0], method: "POST", path: "https://fixture.invalid/new-path"}];
summaryInspector();
assert.equal(summaryElements.selectedMethod.textContent, "POST");
assert.equal(summaryElements.selectedUrl.textContent, "https://fixture.invalid/new-path");
summaryState.inspectorTab = "headers";
summaryInspector();
assert.equal(renderedHeadersRequest, summaryState.requests[0]);
assert.equal(summaryNodes.get("#headers-inspector").hidden, false);
assert.equal(summaryNodes.get("#exchange-inspector").hidden, true);
assert.equal(summaryElements.requestInspector.hidden, true);
summaryState.inspectorTab = "cookies";
summaryInspector();
assert.equal(renderedCookiesRequest[0], summaryState.requests[0]);
assert.equal(renderedCookiesRequest[1].requests, summaryState.requests, "provenance reads the loaded requests");
assert.equal(summaryNodes.get("#cookies-inspector").hidden, false);
assert.equal(summaryNodes.get("#headers-inspector").hidden, true);
assert.equal(summaryElements.requestInspector.hidden, true);
summaryState.inspectorTab = "general";
summaryInspector();
assert.equal(summaryNodes.get("#headers-inspector").hidden, true);
assert.equal(summaryNodes.get("#cookies-inspector").hidden, true);
summaryState.requests = []; summaryState.selectedRequestId = null;
summaryInspector();
assert.equal(summaryElements.selectedStatus.textContent, "-");
assert.equal(summaryElements.requestCopyUrl.disabled, true);
console.log("PASS selected strip and inspector share current pending/response/failed/empty request metadata");

{
  // Production request body loading: one whole read of any size with its
  // progress and Cancel and no deadline. A transient failure stays visible and
  // is retried by a later refresh or selection; an integrity failure stays
  // cached with its reason. A failed retry with the same result does not re-render.
  const text = '{"sitekey":"s"}', bytes = new TextEncoder().encode(text);
  const sha256 = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), b => b.toString(16).padStart(2, "0")).join("");
  const artifact = {artifact_id: "901", kind: "request_body", session_id: "7", creator_event_id: "12", sha256,
    byte_size: bytes.length, url: "https://api.example/getcaptcha?s=1"};
  const request = {id: "r", body: {state: "captured", artifactId: "901", sessionId: "7", sequenceNumber: "12", processId: 42}};
  const bodyState = {artifacts: [artifact], events: [], requests: [request], selectedRequestId: "r", inspectorTab: "payload", requestBodyViewKey: ""};
  let clock = 1000, renders = 0;
  const fetches = [];
  const respond = [];
  // Reads the loader started and has not finished (trafficReadArtifact, wrapped below).
  const reads = {pending: 0};
  const context = {state: bodyState, location: {protocol: "http:"}, AbortController, TextDecoder, Uint8Array, crypto, URLSearchParams, AbortSignal,
    Date: {now: () => clock}, sourceFactsReadBytes: sourceFactsUI.sourceFactsReadBytes, decodePayload: () => "", isArtifactResponse: body => Array.isArray(body?.artifacts),
    fetch: (url, {signal}) => {fetches.push(url); return respond.shift()(signal);}, reads,
    renderInspector: () => {renders++; bodyState.requestBodyViewKey = body.requestContentViewKey(request);}};
  const body = runInNewContext(trafficSource + "\n" +
    "{const read = trafficReadArtifact; trafficReadArtifact = async (...args) => {reads.pending++; try {return await read(...args);} finally {reads.pending--;}};}\n" +
    appSection("      const REQUEST_CONTENT_CACHE_BYTES", "      function renderInspectorMessage(") +
    ";({requestBodyView,requestContentViewKey,refreshSelectedRequestBody,cancelRequestContent,readRequestContent,requestFullUrl})", context);
  // Settled once every queued reply was requested and every read it started
  // finished. A fixed delay saw a 3 MiB digest still running on a loaded machine.
  const settle = async () => {
    const deadline = Date.now() + 30000;
    do {
      assert(Date.now() < deadline, `${respond.length} replies unrequested and ${reads.pending} reads unfinished after 30 s`);
      await new Promise(resolve => setTimeout(resolve, 5));
    } while (respond.length || reads.pending);
    await new Promise(resolve => setTimeout(resolve, 0));
  };
  // The first read fails in transport.
  respond.push(async () => {throw new TypeError("Load failed");});
  assert.equal(body.requestBodyView(request).status, "loading");
  await settle();
  let view = body.requestBodyView(request);
  assert.equal(view.status, "error"); assert.match(view.error, /Load failed/); assert.equal(view.retryable, true);
  assert.equal(fetches.length, 1, "A failure is not refetched by the render that reports it");
  // A later refresh retries while the failure stays visible, then shows the bytes.
  clock += 2000;
  respond.push(async () => new Response(bytes));
  const beforeRetry = renders;
  body.refreshSelectedRequestBody();
  assert.equal(fetches.length, 2, "A transient failure is retried by the next refresh");
  assert.equal(body.requestBodyView(request).status, "error", "The last understandable view stays while the retry runs");
  await settle();
  view = body.requestBodyView(request);
  assert.equal(view.status, "ready"); assert.equal(view.text, text); assert.equal(view.verified, true);
  assert.deepEqual([...view.bytes], [...bytes], "the ready view keeps the verified bytes for hex");
  assert(renders > beforeRetry, "A successful retry re-renders the selected body");
  // A non-2xx status is transient too; the same failure again does not re-render.
  const failing = {...artifact, artifact_id: "902", sha256: "ab".repeat(32)};
  const failingRequest = {id: "f", body: {...request.body, artifactId: "902"}};
  bodyState.artifacts.push(failing); bodyState.requests.push(failingRequest); bodyState.selectedRequestId = "f";
  respond.push(async () => new Response("busy", {status: 503}));
  body.requestBodyView(failingRequest); await settle();
  assert.match(body.requestBodyView(failingRequest).error, /returned 503/);
  bodyState.requestBodyViewKey = body.requestContentViewKey(failingRequest);
  const quiet = renders;
  clock += 2000; respond.push(async () => new Response("busy", {status: 503}));
  body.requestBodyView(failingRequest); await settle();
  assert.equal(fetches.length, 4); assert.equal(renders, quiet, "An unchanged failure does not re-render the inspector");
  // A digest mismatch stays cached with its reason and is never refetched.
  clock += 2000; respond.push(async () => new Response(bytes));
  body.requestBodyView(failingRequest); await settle();
  view = body.requestBodyView(failingRequest);
  assert.match(view.error, /do not match the retained SHA-256/); assert.equal(view.retryable, false);
  clock += 60000; body.requestBodyView(failingRequest); body.refreshSelectedRequestBody(); await settle();
  assert.equal(fetches.length, 5, "An integrity failure is not retried");
  // The store names a blob that changed on disk: it is shown as a mismatch and not reread.
  const altered = {...artifact, artifact_id: "905"};
  const alteredRequest = {id: "a", body: {...request.body, artifactId: "905"}};
  bodyState.artifacts.push(altered); bodyState.requests.push(alteredRequest); bodyState.selectedRequestId = "a";
  respond.push(async () => new Response(JSON.stringify({error: "Artifact content integrity is invalid", code: "artifact_integrity"}), {status: 500}));
  body.requestBodyView(alteredRequest); await settle();
  view = body.requestBodyView(alteredRequest);
  assert.match(view.error, /do not match the retained SHA-256/); assert.equal(view.retryable, false);
  clock += 60000; body.requestBodyView(alteredRequest); body.refreshSelectedRequestBody(); await settle();
  assert.equal(fetches.length, 6, "A blob the store reports as changed is not retried");
  // A record digest that disagrees with the retained artifact is refused before any read.
  bodyState.artifacts.push({...artifact, artifact_id: "906"});
  const conflict = {id: "c", body: {...request.body, artifactId: "906", sha256: "cd".repeat(32)}};
  bodyState.requests.push(conflict); bodyState.selectedRequestId = "c";
  view = body.requestBodyView(conflict);
  assert.match(view.error, /request record's SHA-256 does not match/); assert.equal(view.retryable, false);
  assert.equal(fetches.length, 6, "A record digest mismatch reads nothing");
  // A cut body's record digests more than was kept, so it is not compared.
  bodyState.artifacts.push({...artifact, artifact_id: "907"});
  const cut = {id: "t", body: {...request.body, state: "captured_truncated", artifactId: "907", sha256: "cd".repeat(32)}};
  bodyState.requests.push(cut); bodyState.selectedRequestId = "t";
  respond.push(async () => new Response(bytes));
  assert.equal(body.requestBodyView(cut).status, "loading"); await settle();
  assert.equal(body.requestBodyView(cut).status, "ready");
  // A long body whose bytes fail the digest keeps none of them.
  const longBody = new Uint8Array(3 * 1024 * 1024).fill(97);
  bodyState.artifacts.push({...artifact, artifact_id: "908", sha256: "ef".repeat(32), byte_size: longBody.length});
  const long = {id: "g", body: {...request.body, artifactId: "908"}};
  bodyState.requests.push(long); bodyState.selectedRequestId = "g";
  respond.push(async () => new Response(longBody));
  body.requestBodyView(long); await settle();
  view = body.requestBodyView(long);
  assert.equal(view.status, "error"); assert.equal(view.bytes, undefined, "A mismatch keeps no bytes"); assert.equal(view.retryable, false);
  // A body of any size is read whole in one request, its progress shown as it
  // arrives, and verified.
  const large = new Uint8Array(3 * 1024 * 1024).map((_, index) => 97 + index % 26);
  const largeDigest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", large)), b => b.toString(16).padStart(2, "0")).join("");
  bodyState.artifacts.push({...artifact, artifact_id: "903", sha256: largeDigest, byte_size: large.length});
  const largeRequest = {id: "l", body: {...request.body, artifactId: "903"}};
  bodyState.requests.push(largeRequest); bodyState.selectedRequestId = "l";
  let release = null;
  respond.push(async () => new Response(new ReadableStream({async pull(controller) {
    if (release === null) {
      controller.enqueue(large.slice(0, 1024 * 1024));
      await new Promise(resolve => {release = resolve;});
      return;
    }
    controller.enqueue(large.slice(1024 * 1024));
    controller.close();
  }})));
  body.requestBodyView(largeRequest);
  const progressDeadline = Date.now() + 30000;
  while (body.requestBodyView(largeRequest).received !== 1024 * 1024) {
    assert(Date.now() < progressDeadline, "the bytes read so far are reported");
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  view = body.requestBodyView(largeRequest);
  assert.deepEqual([view.status, view.total], ["loading", large.length]);
  assert.match(view.key, /^7:903:/);
  release();
  await settle();
  view = body.requestBodyView(largeRequest);
  assert.match(fetches.at(-1), new RegExp(`offset=0&limit=${large.length}$`), "One read asks for every byte");
  assert.equal(view.complete, true); assert.equal(view.verified, true); assert.equal(view.text.length, large.length);
  // Cancel stops a read; a refresh does not read it again, Read the body does.
  bodyState.artifacts.push({...artifact, artifact_id: "909"});
  const held = {id: "h", body: {...request.body, artifactId: "909"}};
  bodyState.requests.push(held); bodyState.selectedRequestId = "h";
  let aborted = false;
  respond.push(signal => new Promise((_, reject) => signal.addEventListener("abort", () => {aborted = true; reject(new Error("aborted"));})));
  const heldKey = body.requestBodyView(held).key;
  body.cancelRequestContent(heldKey);
  await settle();
  assert(aborted, "Cancel aborts the read");
  assert.equal(body.requestBodyView(held).status, "cancelled");
  const afterCancel = fetches.length;
  clock += 60000; body.refreshSelectedRequestBody(); body.requestBodyView(held); await settle();
  assert.equal(fetches.length, afterCancel, "A cancelled body is read only on request");
  respond.push(async () => new Response(bytes));
  body.readRequestContent(heldKey); await settle();
  assert.equal(fetches.length, afterCancel + 1);
  assert.equal(body.requestBodyView(held).status, "ready");
  // A body past the catalog's cap is read by ID: one manifest read, then its bytes.
  const byIdRequest = {id: "byid", body: {...request.body, artifactId: "904"}};
  bodyState.requests.push(byIdRequest); bodyState.selectedRequestId = "byid";
  const manifestReply = {artifacts: [{...artifact, artifact_id: "904"}], query: {next_after: "5", budget_exhausted: false, limited: false}};
  const before = fetches.length;
  respond.push(async () => new Response(JSON.stringify(manifestReply)), async () => new Response(bytes));
  assert.equal(body.requestBodyView(byIdRequest).status, "loading");
  await settle();
  assert.match(fetches[before], /^\/api\/artifacts\?artifact_id=904&session_id=7&after=0&limit=1$/);
  await settle();
  view = body.requestBodyView(byIdRequest);
  assert.equal(view.status, "ready"); assert.equal(view.verified, true);
  assert.equal(fetches.length, before + 2, "One manifest read, then the bytes");
  // A long target's retained artifact completes the request URL.
  const full = "/graphql?variables=" + "v".repeat(8000);
  const fullBytes = new TextEncoder().encode(full);
  const fullDigest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", fullBytes)), b => b.toString(16).padStart(2, "0")).join("");
  bodyState.artifacts.push({artifact_id: "904", kind: "request_target", session_id: "7", creator_event_id: "13",
    sha256: fullDigest, byte_size: fullBytes.length, url: "https://api.example"});
  const targetRequest = {id: "t", body: null, urlTruncated: true,
    fullTarget: {retention: "retained", artifactId: "904", sessionId: "7", sequenceNumber: "13", processId: 42}};
  bodyState.requests.push(targetRequest); bodyState.selectedRequestId = "t";
  respond.push(async () => new Response(fullBytes));
  assert.equal(body.requestFullUrl(targetRequest), null, "Nothing is composed before the bytes load");
  await settle();
  assert.equal(body.requestFullUrl(targetRequest), `https://api.example${full}`);
  assert.match(fetches.at(-1), new RegExp(`/api/artifacts/904/content\\?offset=0&limit=${fullBytes.length}$`));
  console.log("PASS request content loading reads a body of any size whole with its progress and Cancel, retries transient failures after the visible error, keeps integrity failures with their reason, completes long URLs from their full target, and re-renders only on change (production app.js block)");
}

// Exercise the actual production listeners: selecting a tab is idempotent,
// whereas the shortcut deliberately toggles Evidence back to General.
const stickyInspectorState={inspectorTab:'evidence',fieldTab:'body',requests:[],selectedRequestId:null};
const explicitEvidenceTab=new TrafficFixtureNode('button');explicitEvidenceTab.dataset.inspectorTab='evidence';
const evidenceShortcut=new TrafficFixtureNode('button');
runInNewContext(appSection("      const showInspectorTab = tab => {", "      enableTabKeyboardNavigation('.inspector-tab');"), {
  state:stickyInspectorState,document:{querySelectorAll:()=>[explicitEvidenceTab],querySelector:()=>evidenceShortcut},
  renderInspector(){},renderEvidence(){},refreshRequestSignalProfile(){}
});
explicitEvidenceTab.click();assert.equal(stickyInspectorState.inspectorTab,'evidence');
evidenceShortcut.click();assert.equal(stickyInspectorState.inspectorTab,'general');
explicitEvidenceTab.click();assert.equal(stickyInspectorState.inspectorTab,'evidence');
explicitEvidenceTab.click();assert.equal(stickyInspectorState.inspectorTab,'evidence');
evidenceShortcut.click();assert.equal(stickyInspectorState.inspectorTab,'general');
console.log('PASS explicit Evidence tab selection preserves sticky selection while its shortcut deliberately toggles to General');

const pivotProfile = {signals: [{category: "canvas", event_count: "1", confidence: "observed", relation: "parent_chain"}]};
const pivotState = {requests: [uiRequest("selected", {operation:"request_started"})], selectedRequestId: "selected", signalProfile: pivotProfile,
  signalProfileStatus: "ready", trafficDetailOpen: false, inspectorTab: "general"};
const pivotElements = {signalRequestProfile: new TrafficFixtureNode(), signalDetail: new TrafficFixtureNode()};
const signalTab = new TrafficFixtureNode("button");
let pivotScreen;
let pivotInspectorOpen = false;
const signalPivots = runInNewContext((await readFile(join(root, "apps/research-ui/evidence_chips.js"), "utf8")) + "\n" + appSection("      function renderSignalRequestProfile()", "      function signalTabKey(") +
  ";({renderSignalRequestProfile,renderFingerprintDetail})", {
  state: pivotState, elements: pivotElements, document: {...trafficDocument, querySelector: () => signalTab},
  textElement: (tag, className, text) => {const node = new TrafficFixtureNode(tag); node.className = className; node.textContent = text; return node;},
  fingerprintSignalLabels: new Map([["canvas", "Canvas"]]), signalCoverageLabel: () => "Bounded",
  decodePayload: () => "getImageData", signalTypeLabel: value => value, signalTabKey: () => "tab",
  matchingSignalProfileFamily: () => pivotProfile.signals[0], signalEventKey: () => "event", signalTabLabel: id => `Tab ${id}`, integerText: () => "1",
  showScreen: screen => {pivotScreen = screen;}, renderInspector: () => {pivotInspectorOpen = pivotState.trafficDetailOpen;},
  refreshRequestSignalProfile() {}, requestAnimationFrame: callback => callback(),
  fingerprintEventsFromEvents: events => (events ?? []).filter(event => event.category === 'canvas'),
});
for (const render of [() => signalPivots.renderSignalRequestProfile(), () => signalPivots.renderFingerprintDetail({category: "canvas", type: "api_call", thread_id: 1})]) {
  pivotState.trafficDetailOpen = false; pivotInspectorOpen = false; render();
  const root = pivotElements.signalDetail.children.length ? pivotElements.signalDetail : pivotElements.signalRequestProfile;
  root.querySelector("button").click();
  assert.equal(pivotScreen, "traffic");
  assert.equal(pivotInspectorOpen, true, "Explicit fingerprint pivots reopen a previously dismissed inspector");
  assert.equal(pivotState.inspectorTab, "signals");
  assert.equal(pivotState.signalProfile, pivotProfile, "Pivots retain the already loaded signal profile");
}
console.log("PASS Fingerprinting native request-profile/event-detail pivots");
