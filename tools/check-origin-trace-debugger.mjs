import {checkSourceWindowModel} from './check-source-window.mjs';
import {canvasEvidenceFixture, checkCanvasFixture} from './check-canvas-ui.mjs';
import {checkConsoleDOM} from './check-console-workspace.mjs';
import {checkNativeConsoleLiveDocuments} from './check-native-console-live-documents.mjs';
import {checkFloat32Model} from './check-float32-ui.mjs';
import { runInNewContext } from "node:vm";
import {readFile} from "node:fs/promises";
import { join } from "node:path";

import assert from "node:assert/strict";
import {checkCollectionController} from "./check-origin-trace-collection.mjs";
import {checkInvestigationCore} from "./check-investigation-navigation.mjs";
import {checkAnalystController} from './check-analyst-editor.mjs';
import {checkNotebookCore} from './check-investigation-notebook.mjs';
import {checkCommandPalette} from './check-command-palette.mjs';
import {checkSourcesHistoryFixture} from "./check-sources-history.mjs";
import {checkSourcesTreeFixture} from "./check-sources-tree.mjs";
import {checkSourceTreeModel} from "./check-source-tree-model.mjs";
import {sourceFactsServer} from "./check-source-facts-ui.mjs";
import {appSection, root, TrafficFixtureNode} from './origin-trace-debugger-check/harness.mjs';
await checkSourceWindowModel(root);
await checkSourceTreeModel(root);
await checkConsoleDOM(root);
await checkNativeConsoleLiveDocuments(root);
await checkCollectionController(root);
await checkInvestigationCore(root);
await checkCommandPalette(root);
await checkNotebookCore(root);
await checkAnalystController(root);
await checkFloat32Model(root);
await import('./origin-trace-debugger-check/app-shell.mjs');

const {packageGolden, packageGoldenBytes, packageInvalid, packageValid} = await import('./origin-trace-debugger-check/evidence-package.mjs');

const {ui} = await import('./origin-trace-debugger-check/console-wasm-models.mjs');
const {packageSource} = await import('./origin-trace-debugger-check/package-panel.mjs');

const {comparisonChangedInput, comparisonChangedResult, comparisonFile, comparisonOriginal, comparisonResult, comparisonSource, comparisonUI} = await import('./origin-trace-debugger-check/traffic-table-comparison.mjs');

await import('./origin-trace-debugger-check/traffic-requests.mjs');

const {canvasProductionRules, ownedPayload, ownershipHash} = await import('./origin-trace-debugger-check/sources-ownership.mjs');
const {ownedDerivedPayload, sourceOwnershipOperationObserver} = await import('./origin-trace-debugger-check/sources-derived-history.mjs');
const {canvasArtifact, canvasPngChunk, canvasPngFixture, canvasPngUrl} = await import('./origin-trace-debugger-check/canvas-ownership.mjs');

// Decoder handoff roots keep exact UTF-8 bytes. Unpaired surrogates cannot be
// an exact chain root and are refused rather than replaced.
const navigationSource = await readFile(join(root, "apps/research-ui/investigation_navigation.js"), "utf8");
const decoderBytesStart = navigationSource.indexOf("function provenanceDecoderBytes(");
assert(decoderBytesStart >= 0, "Missing production provenanceDecoderBytes");
const fieldHandoff = runInNewContext(
  navigationSource.slice(decoderBytesStart, navigationSource.indexOf("\n}\n", decoderBytesStart) + 3) + ";({provenanceDecoderBytes})",
  {TextDecoder, TextEncoder},
);
const vmDispatchSample = {
  protocol_version: 2,
  session_id: "1", sequence_number: "1", monotonic_time_ns: "1",
  navigation_id: "1", frame_id: "1", artifact_id: "1", parent_event_id: "0",
  request_id: "0", browser_context_id_high: "0", browser_context_id_low: "0",
  process_id: 1, thread_id: 1, initiator_request_id: 0, initiator_process_id: 0,
  resource_type: 0, flags: 0, status_code: 0, error_code: 0,
  encoded_data_length: "0", decoded_body_length: "0",
  category: "vm", type: "vm_dispatch_sample",
  payload_size: 128, payload_encoding: "hex", payload: "0100800000000000500000000000000000000000000000000100000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
  payload_truncated: false,
};
assert.equal(ui.isBrokerEvent(vmDispatchSample), true);
assert.equal(fieldHandoff.provenanceDecoderBytes("\ud800"), null);
assert.equal(fieldHandoff.provenanceDecoderBytes("\udc00"), null);
assert.equal(new TextDecoder("utf-8", {ignoreBOM: true}).decode(
  fieldHandoff.provenanceDecoderBytes("\ufeff雪\r\n😀")), "\ufeff雪\r\n😀");
console.log('PASS decoder handoff keeps exact UTF-8 roots and refuses unpaired surrogates');
async function sourceFactsBrowserFixture() {
  const text = '\ufeffconst 雪 = "😀";\nfunction shadow(雪) { return 雪; }\n雪;';
  const bytes = Buffer.from(text);
  const hash = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)), byte=>byte.toString(16).padStart(2,'0')).join('');
  const artifact = id => ({protocol_version:1,artifact_id:id,session_id:'11',navigation_id:'13',frame_id:'17',parent_artifact_id:'0',creator_event_id:'19',execution_context_id:'23',capture_origin:'dynamic_javascript',kind:'javascript',url:`https://fixture.invalid/facts-${id}.js`,mime_type:'text/javascript',byte_size:bytes.length,sha256:hash,sensitive:false});
  const artifacts = [artifact('7'),artifact('8')];
  const snow = Buffer.byteLength('\ufeffconst ');
  const documents = new Map(artifacts.map(source=>[source.artifact_id,bytes]));
  const fixture = {mode:'partial',pending:[],requests:[],artifacts,bytes,snow,documents,
    previewMode:'ready',previewPending:[],deobMode:'ready',deobPending:[],analysisRequests:[],previewRequests:[],
    rejectedWrites:[],factsReports:new Map()};
  fixture.addSource = async (id,text) => {
    const content=Buffer.from(text),source={...artifact(id),byte_size:content.length,sha256:await ownershipHash(content)};
    artifacts.push(source);documents.set(id,content);return source;
  };
  // The whole report the backend would admit; it answers summary and row
  // queries the way the HTTP adapter does.
  const report = () => ({scopes:fixture.mode==='unavailable'?[]:[{id:0,parent_id:null,range:{start:0,end:bytes.length},kind:'program'}],
    regions:fixture.mode==='unavailable'?[]:[{id:0,parent_id:null,callable_id:null,range:{start:0,end:bytes.length},kind:'program',entry_order:0}],
    bindings:fixture.mode==='unavailable'?[]:[{id:0,scope_id:0,name:'雪',range:{start:snow,end:snow+3},kind:'const'}],callables:[],
    operations:fixture.mode==='unavailable'?[]:Array.from({length:205},(_,id)=>({id,region_id:0,order:id,range:{start:snow,end:snow+3},kind:'read',detail:{target:{kind:'binding',binding_ids:[0],resolution:'lexical-only',name:'雪'}}})),
    coverage:{status:fixture.mode==='unavailable'?'unavailable':fixture.mode==='complete'?'complete':'partial',diagnostics:fixture.mode==='unavailable'?['Synthetic parse rejection']:[],frontiers:['unavailable','complete'].includes(fixture.mode)?[]:[{range:{start:snow,end:snow+3},reason:'abrupt-completion'}],analyzed_range:{start:0,end:bytes.length}}});
  fixture.handle = async (request,response) => {
    const url = new URL(request.url,'http://127.0.0.1');
    const json = (status,value) => {if(!response.destroyed){response.writeHead(status,{'Content-Type':'application/json'});response.end(JSON.stringify(value));}};
    // Every route is read-only. Record attempted writes instead of serving them.
    if((request.method??'GET')!=='GET'){
      fixture.rejectedWrites.push({method:request.method,path:url.pathname});
      json(405,{error:'The Sources fixture is read-only'});return true;
    }
    if(url.pathname==='/api/events'){json(200,{count:0,events:[],capture_mode:'demo',broker_connected:false,capture_controls_available:false});return true;}
    if(url.pathname==='/api/artifacts'){json(200,{count:artifacts.length,artifacts});return true;}
    if(url.pathname==='/api/source-facts'||url.pathname==='/api/source-facts/rows'){
      fixture.requests.push(url.pathname+url.search);
      const source=artifacts.find(value=>value.artifact_id===url.searchParams.get('artifact_id') && value.session_id===url.searchParams.get('session_id'));
      if(!source){json(404,{error:'Synthetic exact source not found'});return true;}
      if(fixture.mode==='pending') await new Promise(resolve=>fixture.pending.push(resolve));
      if(fixture.mode==='error'){json(503,{error:fixture.errorMessage??'Synthetic worker unavailable',code:'dependency_unavailable',details:{}});return true;}
      const server=sourceFactsServer(fixture.factsReports.get(source.artifact_id)??report());
      const value=url.pathname.endsWith('/rows')?server.page(source,url.pathname+url.search):server.summary(source);
      if(fixture.mode==='malformed') value.source={...source,sha256:'b'.repeat(64)};
      json(200,value);return true;
    }
    if(url.pathname==='/api/deobfuscation'){
      fixture.analysisRequests.push(url.search);
      const source=artifacts.find(value=>value.artifact_id===url.searchParams.get('artifact_id'));
      if(!source){json(404,{error:'Synthetic source unavailable'});return true;}
      const text=documents.get(source.artifact_id).toString('utf8');
      if(fixture.deobMode==='error'){json(503,{error:'Authored analyzer retry failure'});return true;}
      const payload=fixture.changedSource&&source.artifact_id===fixture.changedSource?ownedDerivedPayload(source,text,Array.from({length:7},(_,i)=>[`1+${i}`,`(${i+1})`])):ownedPayload(source,text);
      if(fixture.changedSource&&source.artifact_id===fixture.changedSource){
        payload.analysis.omissions=['Unsupported runtime behavior remains unresolved.'];
        payload.analysis.string_tables=Array.from({length:5},(_,i)=>({kind:`table-${i+1}`,offset:0,entry_count:8,encodings:['literal'],decoded_preview:'<script>inert fixture</script>'}));
      }
      payload.analysis.source.sha256=await ownershipHash(text);
      payload.analysis.source.lines=text.split('\n').length;
      payload.analysis.assumptions=url.searchParams.get('assume_intrinsics')==='1'?['standard-intrinsics']:[];
      if(fixture.deobMode==='wrong-id')payload.artifact_id='999';
      if(fixture.deobMode==='wrong-hash')payload.analysis.source.sha256='b'.repeat(64);
      if(fixture.deobMode==='pending')await new Promise(resolve=>fixture.deobPending.push(resolve));
      json(200,payload);return true;
    }
    if(/^\/api\/artifacts\/[0-9]+\/content$/.test(url.pathname)){
      const id=url.pathname.split('/')[3], content=documents.get(id);
      if(!content){json(404,{error:'Synthetic artifact unavailable'});return true;}
      fixture.previewRequests.push(id);
      const offset=Number(url.searchParams.get('offset')||0),limit=Number(url.searchParams.get('limit')||2097152);
      const chunk=Buffer.from(content.subarray(offset,offset+limit)),mode=fixture.previewMode;
      if(mode==='wrong-bytes' && chunk.length)chunk[0]^=1;
      response.writeHead(200,{'Content-Type':'application/octet-stream','X-Artifact-Total-Bytes':String(content.length),'X-Artifact-Offset':String(offset),'X-Artifact-Truncated':String(offset+chunk.length<content.length)});
      if(mode==='pending-body'){response.flushHeaders?.();await new Promise(resolve=>fixture.previewPending.push(resolve));}
      if(!response.destroyed)response.end(chunk);return true;
    }
    return false;
  };
  fixture.releasePreview = () => {for(const resolve of fixture.previewPending.splice(0)) resolve();};
  fixture.release = () => {for(const resolve of [...fixture.pending.splice(0),...fixture.previewPending.splice(0),...fixture.deobPending.splice(0)]) resolve();};
  return fixture;
}

// Keep fixture routing admissible to the normal refresh path before launching
// Chrome; a blanket offline events response would prevent artifact discovery.
const sourcesFixtureControl = await sourceFactsBrowserFixture();
const sourcesFixtureModels = runInNewContext((await readFile(join(root,'apps/research-ui/evidence_models.js'),'utf8'))+';({isBrokerResponse,isArtifactResponse})',{TextEncoder});
async function sourcesFixtureResponse(url) {
  const response={destroyed:false,writeHead(status,headers){this.status=status;this.headers=headers;},end(body){this.body=body;}};
  assert(await sourcesFixtureControl.handle({url},response));return response;
}
const sourcesEventsControl=await sourcesFixtureResponse('/api/events?limit=5000');
assert.equal(sourcesEventsControl.status,200);assert(sourcesFixtureModels.isBrokerResponse(JSON.parse(sourcesEventsControl.body)));
const sourcesArtifactsControl=await sourcesFixtureResponse('/api/artifacts?limit=500');
assert.equal(sourcesArtifactsControl.status,200);assert(sourcesFixtureModels.isArtifactResponse(JSON.parse(sourcesArtifactsControl.body)));
const sourcesFactsControl=await sourcesFixtureResponse('/api/source-facts?session_id=11&artifact_id=7');
assert.equal(JSON.parse(sourcesFactsControl.body).source.artifact_id,'7');assert.equal(JSON.parse(sourcesFactsControl.body).counts.operations,205);
const sourcesFactRows=JSON.parse((await sourcesFixtureResponse('/api/source-facts/rows?session_id=11&artifact_id=7&table=operations&offset=200&limit=100')).body);
assert.equal(sourcesFactRows.total,205);assert.equal(sourcesFactRows.rows.length,5);assert.deepEqual(sourcesFactRows.bindings.map(row=>row.id),[0]);
assert.equal((await sourcesFixtureResponse('/api/source-facts?session_id=12&artifact_id=7')).status,404);
const sourcesBytesControl=await sourcesFixtureResponse('/api/artifacts/7/content?offset=0&limit=2097152');
assert.equal(sourcesBytesControl.headers['X-Artifact-Truncated'],'false');assert.deepEqual(sourcesBytesControl.body,sourcesFixtureControl.bytes);
const analysisControl=JSON.parse((await sourcesFixtureResponse('/api/deobfuscation?artifact_id=7&mode=derived')).body);
assert.equal(analysisControl.artifact_id,'7');assert.equal(analysisControl.script_id,null);
assert.equal(analysisControl.analysis.source.sha256,await ownershipHash(analysisControl.original_source));
const rejectedControl={destroyed:false,writeHead(status){this.status=status;},end(){}};
assert(await sourcesFixtureControl.handle({url:'/api/artifacts',method:'POST'},rejectedControl));assert.equal(rejectedControl.status,405);
assert.equal(sourcesFixtureControl.rejectedWrites.length,1);
console.log('PASS Sources browser fixture event/artifact admission, exact source text, inert analysis replies and read-only routes (not rendered QA)');
await checkSourcesHistoryFixture(await sourceFactsBrowserFixture(),root);
await checkSourcesTreeFixture(await sourceFactsBrowserFixture(),root);

async function waitForSourceOwnershipSettlement(read,expected,timeoutMs=5000) {
  const deadline=Date.now()+timeoutMs;
  do {
    const entry=await read(expected.id);
    assert(entry&&entry.id===expected.id&&entry.kind===expected.kind&&entry.identity===expected.identity,'Held source operation lost its exact receipt');
    if(entry.status!=='pending'){
      assert(['fulfilled','rejected','threw'].includes(entry.status)&&Number.isFinite(entry.settled_at),'Invalid source terminal receipt');
      return entry;
    }
    const remaining=deadline-Date.now();
    if(remaining<=0)break;
    await new Promise(resolve=>setTimeout(resolve,Math.min(25,remaining)));
  } while(Date.now()<=deadline);
  assert.fail(`Held ${expected.kind} source operation ${expected.id} did not settle within ${timeoutMs} ms`);
}

// A completion later than the old 50 ms sleep must be observed before accepting
// no-stale-commit assertions. Stalled work must fail closed, not pass on timeout.
const settlementReceiver={receiver:'unchanged'};
let releaseObserved,rejectObserved,observedCalls=0,lateObservedCommit=false;
const delayedObserved=new Promise(resolve=>{releaseObserved=resolve;});
const rejectedObserved=new Promise((resolve,reject)=>{rejectObserved=reject;});
const settlementObserver=sourceOwnershipOperationObserver({
  live:function(source,extra){assert.equal(this,settlementReceiver);assert.equal(source.identity,'exact-owner');assert.equal(extra,'unchanged');observedCalls++;return delayedObserved;},
  analysis:()=>rejectedObserved,stalled:()=>new Promise(()=>{}),
},source=>source.identity);
assert.equal(settlementObserver.wrappers.live.call(settlementReceiver,{identity:'exact-owner'},'unchanged'),delayedObserved);
assert.equal(observedCalls,1);
const observedPending=settlementObserver.pending('live','exact-owner');assert.equal(observedPending.length,1);
setTimeout(()=>{lateObservedCommit=true;releaseObserved();},180);
const observedTerminal=await waitForSourceOwnershipSettlement(settlementObserver.read,observedPending[0]);
assert.equal(observedTerminal.status,'fulfilled');assert(lateObservedCommit,'Settlement accepted before the obsolete completion');
assert.throws(()=>assert.equal(lateObservedCommit,false),'A late stale commit must fail the post-settlement acceptance');
assert.equal(settlementObserver.wrappers.analysis({identity:'exact-owner'}),rejectedObserved);
const rejectedPending=settlementObserver.pending('analysis','exact-owner')[0];rejectObserved(new Error('Synthetic cancellation'));
assert.equal((await waitForSourceOwnershipSettlement(settlementObserver.read,rejectedPending)).status,'rejected');
assert.equal(settlementObserver.failures().count,1);assert.equal(settlementObserver.failures().entries[0].error_message,'Synthetic cancellation');
settlementObserver.wrappers.stalled({identity:'exact-owner'});
await assert.rejects(waitForSourceOwnershipSettlement(settlementObserver.read,settlementObserver.pending('stalled','exact-owner')[0],60),/did not settle/);
await assert.rejects(waitForSourceOwnershipSettlement(settlementObserver.read,{...observedPending[0],identity:'other-owner'}),/exact receipt/);
console.log('PASS Sources held-operation terminal receipts: same promise/arguments/receiver, delayed stale-commit refusal, rejection, exact identity and bounded nonsettlement (not rendered QA)');

const observationSourceBytes = Buffer.from('// Synthetic capture fixture.\nfunction collect() { return "metadata"; }\n');
const observationSourceHash = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', observationSourceBytes)), byte => byte.toString(16).padStart(2, '0')).join('');
function observationEvent(sequence, category, type, text, extra = {}) {
  const payload = Buffer.from(text);
  return {protocol_version:3,session_id:'7',sequence_number:String(sequence),monotonic_time_ns:String(1320000000n + BigInt(sequence) * 100000n),
    navigation_id:'101',frame_id:'301',artifact_id:'0',parent_event_id:'0',request_id:'0',process_id:42,thread_id:44,
    browser_context_id_high:'0',browser_context_id_low:'0',tab_id:3,initiator_request_id:0,initiator_process_id:0,
    encoded_data_length:'0',decoded_body_length:'0',status_code:0,error_code:0,resource_type:13,flags:0,
    category,type,payload_encoding:'hex',payload_size:payload.length,payload:payload.toString('hex'),payload_truncated:false,...extra};
}
function observationFixtureContext() {
  const events = [
    observationEvent(100,'navigator','property_read','Navigator.hardwareConcurrency'),
    observationEvent(101,'canvas','api_call','CanvasRenderingContext2D.fillText',{parent_event_id:'99',artifact_id:'9'}),
    observationEvent(102,'canvas','api_call','HTMLCanvasElement.toDataURL',{parent_event_id:'101',artifact_id:'9'}),
    observationEvent(103,'network','request_initiated','POST telemetry.fixture.invalid',{parent_event_id:'102',request_id:'9'}),
    observationEvent(104,'webgl','api_call','WebGLRenderingContext.getParameter',{artifact_id:'12'}),
    observationEvent(105,'permissions','api_call','Permissions.query'),
    observationEvent(106,'network','request_completed','telemetry.fixture.invalid',{parent_event_id:'103',request_id:'9',status_code:204}),
    observationEvent(106,'runtime','gap','2'),
    observationEvent(1,'webrtc','api_call','RTCPeerConnection.getStats',{process_id:77,navigation_id:'202',frame_id:'404'})
  ];
  const artifacts = [{protocol_version:1,session_id:'7',artifact_id:'9',navigation_id:'101',frame_id:'301',parent_artifact_id:'0',creator_event_id:'95',execution_context_id:'23',capture_origin:'network_response',kind:'javascript',url:'https://fixture.invalid/assets/collector.js',mime_type:'text/javascript',byte_size:observationSourceBytes.length,sha256:observationSourceHash,sensitive:false}];
  return {events,artifacts,request:{id:'evidence-investigation-request',origin:'live',method:'POST',path:'telemetry.fixture.invalid',hostOnly:true,events:events.filter(event=>event.category==='network')},eventsLimited:false};
}
const observationCode = (await readFile(join(root,'apps/research-ui/evidence_chips.js'),'utf8')) + '\n' + (await readFile(join(root,'apps/research-ui/evidence_models.js'),'utf8')) + '\n' + packageSource;
const observationUI = runInNewContext(observationCode + ';({evidenceObservationModel,evidenceRequestKey,evidenceArtifactReference,isBrokerResponse,isArtifactResponse})', {TextDecoder, Uint8Array});
const nativeNetworkProjection = runInNewContext(observationCode + ';({requestsFromEvents,evidenceObservationOutcome,evidenceObservationLabel,evidencePayload})', {TextDecoder, Uint8Array});
for (const disposition of ['proxy_destroyed', 'redirect_handoff']) {
  const interrupted = observationEvent(109, 'network', 'request_failed', disposition, {request_id:'19', error_code:-3});
  const row = nativeNetworkProjection.requestsFromEvents([interrupted])[0];
  assert.equal(row.status, 'incomplete');
  assert.equal(Boolean(row.failed), false);
  assert.match(nativeNetworkProjection.evidenceObservationOutcome(interrupted), /final network outcome unavailable/);
  assert.equal(nativeNetworkProjection.evidenceObservationLabel(interrupted, nativeNetworkProjection.evidencePayload(interrupted)), 'Network observation ended');
  const actualError = {...interrupted, error_code:-7};
  assert.equal(nativeNetworkProjection.requestsFromEvents([actualError])[0].status, 'failed');
  assert.match(nativeNetworkProjection.evidenceObservationOutcome(actualError), /Failure recorded/);
}
console.log('PASS native proxy teardown/handoff is incomplete observation, real network failures preserved');
const observationContext = observationFixtureContext();
assert(observationUI.isBrokerResponse({count:observationContext.events.length,events:observationContext.events,capture_mode:'demo'}));
assert(observationUI.isArtifactResponse({count:observationContext.artifacts.length,artifacts:observationContext.artifacts}));
const observationModel = observationUI.evidenceObservationModel(observationContext);
assert.deepEqual(Array.from(observationModel.rows.filter(row=>row.group==='parent'),row=>row.key),['7:42:101','7:42:102']);
assert.deepEqual(Array.from(observationModel.rows.filter(row=>row.group==='request'),row=>row.key),['7:42:103','7:42:106']);
assert.equal(observationModel.rows.find(row=>row.key==='7:42:100').group,'context');
assert.equal(observationModel.rows.find(row=>row.key==='7:77:1').group,'unlinked');
assert.equal(observationModel.missingParents,1); assert.equal(observationModel.queueMarkers,1);
assert.equal(observationModel.namedMarkers,0);
const namedObservationModel = observationUI.evidenceObservationModel({...observationContext, events:[...observationContext.events, observationEvent(107,'vm','gap','native_wasm_dispatch_budget_incomplete')]});
assert.equal(namedObservationModel.queueMarkers,1,'a named vm budget is not a queue-drop marker'); assert.equal(namedObservationModel.namedMarkers,1);
assert.equal(observationModel.refusalRecords,0);
{
  // protocol/broker-refusal-v1.md: reason 5 (reserved) in the refused record's place.
  const refused = observationEvent(108,'canvas','broker_refusal','',{resource_type:0});
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1,0); payload.writeUInt16LE(128,2); payload.writeUInt16LE(5,4); payload.writeUInt16LE(1,6);
  payload.writeUInt16LE(3,8); payload.writeUInt16LE(144,10); payload.writeUInt16LE(1,12); payload.writeUInt16LE(1,14);
  payload.writeBigUInt64LE(1n,24); payload.writeBigUInt64LE(108n,32); payload.writeBigUInt64LE(BigInt(refused.monotonic_time_ns),40);
  payload.writeUInt32LE(42,48); payload.writeUInt32LE(44,52);
  Object.assign(refused,{payload:payload.toString('hex'),payload_size:128});
  const refusalModel = observationUI.evidenceObservationModel({...observationContext, events:[...observationContext.events, refused, refused]});
  assert.equal(refusalModel.refusalRecords,1,'a refusal record stays a row and is counted once');
  assert(refusalModel.rows.some(row=>row.key==='7:42:108'));
}
assert.equal(observationModel.rows.find(row=>row.key==='7:42:102').outcome,'Outcome not recorded');
assert.equal(observationModel.rows.find(row=>row.key==='7:42:104').artifact.status,'missing');
assert.equal(observationModel.linkedArtifacts,1);
const cachedObservationContext=observationFixtureContext();cachedObservationContext.artifacts[0].content='large cached source'.repeat(200000);cachedObservationContext.artifacts[0].deobfuscation={original_source:cachedObservationContext.artifacts[0].content};cachedObservationContext.events[0].unexpected_payload=cachedObservationContext.artifacts[0].content;
const cachedObservationModel=observationUI.evidenceObservationModel(cachedObservationContext);
assert(JSON.stringify(cachedObservationModel).length<16000,'Evidence render state must never retain or stringify cached source/analysis text or unknown event fields');
assert(!Object.hasOwn(cachedObservationModel.rows.find(row=>row.artifact.artifact)?.artifact.artifact,'content'));
const longURLContext=observationFixtureContext();longURLContext.artifacts[0].url='x'.repeat(1000000);
assert.equal(observationUI.evidenceObservationModel(longURLContext).rows.find(row=>row.artifact.artifact).artifact.artifact.url.length,2048);
const observationUnknown=structuredClone(observationContext);observationUnknown.events[0].frame_id='0';
assert.equal(observationUI.evidenceObservationModel(observationUnknown).rows[0].group,'unlinked');
const observationForeign=structuredClone(observationContext);observationForeign.events[0].session_id='8';
assert.equal(observationUI.evidenceObservationModel(observationForeign).rows[0].group,'unlinked');
const observationCollision=structuredClone(observationContext);observationCollision.events.push({...observationCollision.events[2]});
assert.equal(observationUI.evidenceObservationModel(observationCollision).rows.find(row=>row.key==='7:42:102').group,'unlinked');
observationCollision.artifacts.push({...observationCollision.artifacts[0],session_id:'8'});
assert.equal(observationUI.evidenceObservationModel(observationCollision).rows.find(row=>row.key==='7:42:101').artifact.status,'ambiguous');
const observationReused={...observationContext.request,events:observationContext.request.events.map(event=>({...event,session_id:'8'}))};
assert.notEqual(observationUI.evidenceRequestKey(observationContext.request),observationUI.evidenceRequestKey(observationReused));
const observationLarge={...observationContext,request:null,events:Array.from({length:6000},(_,index)=>observationEvent(index+1,'runtime','api_call','Date.now'))};
const largeObservationModel=observationUI.evidenceObservationModel(observationLarge);
assert.equal(largeObservationModel.rows.length,5000);assert.equal(largeObservationModel.limited,true);assert.equal(largeObservationModel.rows[0].key,'7:42:1001');
const observationCycle=structuredClone(observationContext);observationCycle.events[1].parent_event_id='102';
assert.equal(observationUI.evidenceObservationModel(observationCycle).parentCycle,true);
// A parent chain is read link by link to its root, however long: lookup stopped at 32 links.
const chainEvents=Array.from({length:100},(_,index)=>observationEvent(index+1,'runtime','api_call','Date.now',{parent_event_id:String(index)}));
const chainRequest=observationEvent(101,'network','request_initiated','GET chain.fixture.invalid',{parent_event_id:'100',request_id:'5'});
const chainModel=observationUI.evidenceObservationModel({events:[...chainEvents,chainRequest],artifacts:[],request:{id:'chain',origin:'live',method:'GET',path:'chain.fixture.invalid',hostOnly:true,events:[chainRequest]}});
assert.equal(chainModel.rows.filter(row=>row.group==='parent').length,100);assert.equal(chainModel.missingParents,0);assert.equal(chainModel.parentCycle,false);
const observationBinary=structuredClone(observationContext);observationBinary.events[0].payload='ff';observationBinary.events[0].payload_size=1;
assert.equal(observationUI.evidenceObservationModel(observationBinary).rows[0].payload.encoding,'hex');
console.log('PASS Evidence observation model: contract-valid records, scoped parents, nonzero context, unknown outcomes, exact artifact identity, ambiguity, eviction and bounds');

function observationPanelFixture(narrow = false, options = {}) {
  const document={activeElement:null};
  class ObservationNode extends TrafficFixtureNode {
    matches(selector) {
      const match=selector.match(/^(?:(\w+))?\[([\w-]+)(?:="([^"]*)")?\]$/);
      if(match){const [,tag,name,value]=match; const actual=name.startsWith('data-')?this.dataset[name.slice(5).replace(/-([a-z])/g,(_,letter)=>letter.toUpperCase())]:this.getAttribute(name);return (!tag||this.tagName.toLowerCase()===tag)&&actual!==null&&actual!==undefined&&(value===undefined||actual===value);}
      return super.matches(selector);
    }
    // Model the browser's disabled-focus fixup only for the native-key regression.
    set disabled(value){this._disabled=Boolean(value);if(options.nativeFocus&&this._disabled&&document.activeElement===this)document.activeElement=document.body;}
    get disabled(){return Boolean(this._disabled);}
    focus(){if(!options.nativeFocus||!this.disabled)document.activeElement=this;}
    scrollIntoView(){}
    removeEventListener(type,fn){this.listeners.set(type,(this.listeners.get(type)||[]).filter(listener=>listener!==fn));}
    replaceChildren(...nodes){if(this.contains(document.activeElement))document.activeElement=null;super.replaceChildren(...nodes);}
    emit(type,fields={}){for(const callback of this.listeners.get(type)??[])callback({target:this,currentTarget:this,preventDefault(){},stopPropagation(){},...fields});}
  }
  document.createElement=tag=>new ObservationNode(tag);document.body=new ObservationNode('body');document.documentElement=new ObservationNode('html');if(options.native)document.documentElement.classList.add('native-shell');
  const ids=['evidence-investigation','evidence-rows','evidence-inspector','evidence-search','evidence-scope','evidence-workspace-notice','evidence-package-toggle','evidence-package-mode','evidence-return','evidence-trace','evidence-window-count','evidence-previous','evidence-next','evidence-context-kind','evidence-context-title','evidence-context-note','evidence-count','evidence-coverage-summary','evidence-gap-details','evidence-coverage-details','evidence-coverage-popover','evidence-compare-toggle','evidence-comparison-section','evidence-comparison-panel','evidence-comparison-close','evidence-comparison-unavailable','evidence-package-panel','evidence-range','evidence-range-label','evidence-range-oldest','evidence-range-earlier','evidence-range-later','evidence-range-newest'];
  const nodes=Object.fromEntries(ids.map(id=>[id,new ObservationNode()]));
  document.querySelector=selector=>nodes[selector.slice(1)]??null;
  const layout=new ObservationNode();layout.className='evidence-investigation-layout';
  const tabs=['observations','detail'].map(value=>{const tab=new ObservationNode('button');tab.dataset.evidencePane=value;return tab;});
  nodes['evidence-coverage-details'].append(new ObservationNode('summary'),nodes['evidence-coverage-popover']);
  nodes['evidence-investigation'].append(nodes['evidence-coverage-details'],layout,...tabs);layout.append(nodes['evidence-rows'],nodes['evidence-inspector']);
  let context=observationFixtureContext(),packageVisible=false,packageCancels=0,sourceCalls=0;const packageRanges=[];
  let comparisonFetch=options.fetcher || (async()=>Response.json(comparisonResult));
  nodes['evidence-package-mode'].append(nodes['evidence-package-panel'],nodes['evidence-comparison-section']);
  nodes['evidence-comparison-section'].append(nodes['evidence-comparison-close'],nodes['evidence-comparison-unavailable'],nodes['evidence-comparison-panel']);
  const create=runInNewContext(observationCode+'\n'+comparisonSource+';createEvidenceWorkspace',{document,Node:ObservationNode,TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,fetch:(...args)=>comparisonFetch(...args),location:{protocol:options.protocol||'http:'},window:{matchMedia:()=>({matches:narrow})}});
  const panel=create({getContext:()=>context,packagePanel:{sync(){},setVisible(value){packageVisible=value;if(!value)packageCancels++;},setRange(events){packageRanges.push(events&&events.map(event=>event.sequence_number));}},onTrace(){},onRequest(){},onSource(){sourceCalls++;return true;},canOpenSource:()=>true,
    ...(options.rangeFetch?{fetcher:(...args)=>options.rangeFetch(...args)}:{})});
  panel.setVisible(true);
  return {panel,nodes,tabs,document,get context(){return context;},set context(value){context=value;},get packageVisible(){return packageVisible;},get packageCancels(){return packageCancels;},get sourceCalls(){return sourceCalls;},packageRanges};
}
const observations=observationPanelFixture();
const observationRows=()=>observations.nodes['evidence-rows'].querySelectorAll('[data-evidence-key]');
assert.equal(observationRows().length,7);
assert.equal(observations.nodes['evidence-coverage-summary'].textContent,'1 missing parent · coverage unknown');
assert.match(observations.nodes['evidence-gap-details'].textContent,/1 missing or ambiguous parent references/);
observationRows().find(row=>row.dataset.evidenceKey==='7:42:102').click();
const stableObservationInspector=observations.nodes['evidence-inspector'].children[0];
const provenanceSummary=observations.nodes['evidence-inspector'].querySelector('summary');
observations.nodes['evidence-inspector'].querySelector('details').open=true;provenanceSummary.focus();observations.nodes['evidence-inspector'].scrollTop=127;observations.panel.sync();
assert.equal(observations.nodes['evidence-inspector'].children[0],stableObservationInspector,'Unchanged refresh must preserve the inspector DOM');
assert.equal(observations.document.activeElement,provenanceSummary);assert.equal(observations.nodes['evidence-inspector'].scrollTop,127);
assert.match(observations.nodes['evidence-inspector'].textContent,/Outcome not recorded/);
assert.doesNotMatch(observationRows()[0].textContent,/session 7|process 42/,'First-view rows must not be dominated by identifiers');
observations.nodes['evidence-package-toggle'].click();assert.equal(observations.packageVisible,true);
observations.nodes['evidence-return'].click();assert.equal(observations.packageVisible,false);assert.equal(observations.panel.snapshot().selectedKey,'7:42:102');
assert.equal(observations.document.activeElement,observations.nodes['evidence-package-toggle']);
// A stale source button must not reinterpret the selected event's reference.
const staleSourceButton=observations.nodes['evidence-inspector'].querySelector('[data-evidence-action="source"]');
observations.context={...observations.context,artifacts:[]};staleSourceButton.click();assert.equal(observations.sourceCalls,0);
assert.match(observations.nodes['evidence-inspector'].textContent,/absent from the retained catalog/);
observations.context=observationFixtureContext();observations.panel.sync();
const retainedRow=observationRows().find(row=>row.dataset.evidenceKey==='7:42:102');retainedRow.focus();observations.nodes['evidence-rows'].scrollTop=89;
observations.context.events.push(observationEvent(108,'runtime','api_call','Date.now'));observations.panel.sync();
assert.equal(observations.document.activeElement.dataset.evidenceKey,'7:42:102');assert.equal(observations.nodes['evidence-rows'].scrollTop,89);
observations.context={...observations.context,events:observations.context.events.filter(event=>event.sequence_number!=='102')};observations.panel.sync();
assert.equal(observations.panel.snapshot().selectedKey,null);assert.match(observations.nodes['evidence-workspace-notice'].textContent,/is not in this range of records/);
observations.panel.sync();assert.equal(observations.panel.snapshot().selectedKey,null,'Eviction must not silently choose a neighboring record');
observations.context=observationLarge;observations.panel.sync();assert.equal(observationRows().length,50);observations.nodes['evidence-next'].click();assert.match(observations.nodes['evidence-window-count'].textContent,/51–100 of 5000/);
observationRows()[0].emit('keydown',{key:'End'});assert.match(observations.nodes['evidence-window-count'].textContent,/4951–5000 of 5000/);
assert.equal(observations.document.activeElement.dataset.evidenceKey,'7:42:6000');
observations.nodes['evidence-search'].value='not-present';observations.nodes['evidence-search'].emit('input');assert.match(observations.nodes['evidence-rows'].textContent,/No observations in view match/);
observations.context={events:[],artifacts:[],request:null,error:'disconnected'};observations.panel.sync();assert.match(observations.nodes['evidence-workspace-notice'].textContent,/refresh is unavailable/);
observations.context={events:[],artifacts:[],request:null};observations.panel.sync();assert.doesNotMatch(observations.nodes['evidence-workspace-notice'].textContent,/refresh/);
console.log('PASS Evidence production reconciliation: stable inspector/focus/scroll, secondary package mode, stale exact-source refusal, eviction, CDP disclosure, 5,000-record paging, keyboard and failed refresh');

// Older stored records are read by byte cursor, one page at a time, and held
// until the researcher moves; the selected request's own records stay in view.
{
  const reads=[];let answer=null;
  const pageOf=(events,{start,next_before,next_after,store_end='9000'})=>({ok:true,status:200,json:async()=>({count:events.length,events,network_events:[],
    event_window:{scope:'bounded_range',scan_start:start,scan_end:next_after,scan_limit:67108864,events_limited:true,network_events_limited:false},
    query:{direction:'backward',filters:{},limit:5000,returned:events.length,store_end,limited:true,budget_exhausted:false,next_before,next_after}})});
  const ranged=observationPanelFixture(false,{nativeFocus:true,rangeFetch:(url,init)=>{reads.push(url);return new Promise((resolve,reject)=>{answer={resolve,reject};init.signal.addEventListener('abort',()=>reject(new DOMException('aborted','AbortError')));});}});
  const {nodes}=ranged, rows=()=>nodes['evidence-rows'].querySelectorAll('[data-evidence-key]').map(row=>row.dataset.evidenceKey);
  const settle=()=>new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(nodes['evidence-range'].hidden,true,'every stored record in view needs no range bar');
  const live=observationFixtureContext();
  ranged.context={...live,nextBefore:'8000',storeEnd:'9000',mode:'live'};ranged.panel.sync();
  assert.equal(nodes['evidence-range'].hidden,false);
  assert.equal(nodes['evidence-range-label'].textContent,'Newest records · 88.8%–100% of the stored session · updates live');
  assert.deepEqual(['oldest','earlier','later','newest'].map(name=>nodes[`evidence-range-${name}`].disabled),[false,false,true,true]);
  nodes['evidence-range-earlier'].focus();nodes['evidence-range-earlier'].click();
  assert.deepEqual(reads,['/api/events?before=8000&limit=5000']);
  assert.match(nodes['evidence-range-label'].textContent,/^Reading earlier records…$/);
  assert.equal(nodes['evidence-range-earlier'].disabled,false,'a move while reading supersedes the read');
  answer.resolve(pageOf([observationEvent(20,'runtime','api_call','Date.now'),observationEvent(21,'runtime','api_call','performance.now')],{start:'4000',next_before:'4000',next_after:'8000'}));await settle();
  assert.equal(nodes['evidence-range-label'].textContent,'Earlier records · 44.4%–88.8% of the stored session');
  assert.deepEqual(ranged.packageRanges.at(-1),['20','21'],'the package view lists the range in view');
  assert.deepEqual(['oldest','earlier','later','newest'].map(name=>nodes[`evidence-range-${name}`].disabled),[false,false,false,false]);
  // The request's lifecycle records were read by ID, so they stay in view with the older page.
  assert.deepEqual(rows().filter(key=>['7:42:103','7:42:106'].includes(key)),['7:42:103','7:42:106']);
  assert(rows().includes('7:42:20')&&rows().includes('7:42:21'));assert(!rows().includes('7:42:100'),'records of the newest window are not in an older range');
  assert.equal(nodes['evidence-count'].textContent,'4 observations in view');
  assert.match(nodes['evidence-gap-details'].textContent,/^These counts cover the records in view; Oldest, Earlier and Later read the rest/);
  assert.match(nodes['evidence-gap-details'].textContent,/0 absent sequence IDs between retained stream endpoints/,'records joined from the request index make no sequence holes');
  ranged.context={...ranged.context,events:[...live.events,observationEvent(300,'runtime','api_call','Date.now')]};ranged.panel.sync();
  assert(!rows().includes('7:42:300'),'a poll does not replace an older range');
  assert.equal(nodes['evidence-workspace-notice'].hidden,true,'moving through the store is not an eviction');
  // A failed read says so and keeps the view.
  nodes['evidence-range-earlier'].click();assert.equal(reads.at(-1),'/api/events?before=4000&limit=5000');
  answer.resolve({ok:false,status:400,json:async()=>({error:'before is not a record boundary'})});await settle();
  assert.match(nodes['evidence-workspace-notice'].textContent,/The earlier records could not be read: before is not a record boundary\. The view is unchanged\./);
  assert(rows().includes('7:42:20'));
  answer=null;nodes['evidence-range-earlier'].click();answer.resolve({ok:true,status:200,json:async()=>({events:[],query:{next_before:'x'}})});await settle();
  assert.match(nodes['evidence-workspace-notice'].textContent,/malformed page/);
  // Oldest reaches the start of the store; the disabled button hands focus on.
  nodes['evidence-range-oldest'].focus();nodes['evidence-range-oldest'].click();assert.equal(reads.at(-1),'/api/events?after=0&limit=5000');
  answer.resolve(pageOf([observationEvent(1,'runtime','api_call','Date.now')],{start:'0',next_before:null,next_after:'2000'}));await settle();
  assert.equal(nodes['evidence-range-label'].textContent,'Oldest records · 0%–22.2% of the stored session');
  assert.equal(nodes['evidence-range-oldest'].disabled,true);assert.equal(nodes['evidence-range-earlier'].disabled,true);
  assert.equal(ranged.document.activeElement,nodes['evidence-range-later']);
  assert.equal(nodes['evidence-workspace-notice'].hidden,true,'a successful move clears the earlier failure');
  // Later continues forward; a page that reaches the end of the store is the live newest window.
  nodes['evidence-range-later'].click();assert.equal(reads.at(-1),'/api/events?after=2000&limit=5000');
  answer.resolve(pageOf([observationEvent(2,'runtime','api_call','Date.now')],{start:'2000',next_before:'2000',next_after:'9000'}));await settle();
  assert(rows().includes('7:42:100')&&rows().includes('7:42:300'));assert.equal(nodes['evidence-range-later'].disabled,true);
  assert.equal(ranged.packageRanges.at(-1),null,'the newest window hands the package view back its own records');
  assert.equal(nodes['evidence-range-label'].textContent,'Newest records · 88.8%–100% of the stored session · updates live');
  // A superseded read changes nothing.
  nodes['evidence-range-earlier'].click();const stale=answer;nodes['evidence-range-newest'].click();
  stale.resolve(pageOf([observationEvent(5,'runtime','api_call','Date.now')],{start:'1000',next_before:'1000',next_after:'2000'}));await settle();
  assert(!rows().includes('7:42:5'));assert.equal(nodes['evidence-range-label'].textContent,'Newest records · 88.8%–100% of the stored session · updates live');
  // Cursors do not survive a clear: the range returns to the newest window.
  nodes['evidence-range-earlier'].click();answer.resolve(pageOf([observationEvent(20,'runtime','api_call','Date.now')],{start:'4000',next_before:'4000',next_after:'8000'}));await settle();
  assert(rows().includes('7:42:20'));
  ranged.context={...observationFixtureContext(),nextBefore:null,storeEnd:'500',mode:'live'};ranged.panel.sync();
  assert(!rows().includes('7:42:20'));assert.equal(nodes['evidence-range'].hidden,true);
  assert.match(nodes['evidence-workspace-notice'].textContent,/The stored session was cleared or replaced\. Showing its newest records\./);
}
console.log('PASS Evidence ranges: older stored records read by cursor (Oldest, Earlier, Later, Newest), request records joined, failures and superseded reads keep the view, a clear returns to the newest window');

// Arrival order is not retained-identity membership and neither proves loss.
for (const [ids, holes, jumps, late] of [[[1,3,2],'0',1,1],[[1,4,3],'1',1,1],[[3,2,1],'0',0,2],[[1,5],'3',1,0]]) {
  const value=observationUI.evidenceObservationModel({events:ids.map(id=>observationEvent(id,'runtime','api_call','Date.now')),artifacts:[]});
  assert.equal(value.sequence.holes,holes);assert.equal(value.sequence.arrivalDiscontinuities,jumps);assert.equal(value.sequence.outOfOrderArrivals,late);
}
const scopedHoleEvents=[observationEvent(1,'runtime','api_call','Date.now'),observationEvent(3,'runtime','api_call','Date.now'),observationEvent(2,'runtime','api_call','Date.now',{session_id:'8'}),observationEvent(3,'runtime','gap','5')];
const scopedHoles=observationUI.evidenceObservationModel({events:scopedHoleEvents,artifacts:[]});
assert.equal(scopedHoles.sequence.holes,'1');assert.equal(scopedHoles.queueMarkers,1);
for (const narrow of [false,true]) {
  const panel=observationPanelFixture(narrow), nodes=panel.nodes;
  nodes['evidence-search'].value='toDataURL';nodes['evidence-search'].emit('input');
  const scopeBefore=nodes['evidence-scope'].value;
  nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:102"]').click();
  nodes['evidence-inspector'].querySelector('[data-evidence-action="parent"]').click();
  assert.equal(panel.panel.snapshot().selectedKey,'7:42:101');assert.equal(nodes['evidence-search'].value,'toDataURL');assert.equal(nodes['evidence-scope'].value,scopeBefore);
  assert.match(nodes['evidence-workspace-notice'].textContent,/selected parent is outside the current filter/);
  assert.equal(panel.document.activeElement,nodes['evidence-inspector'],'A parent outside the filter focuses its visible inspector; DOM fixture is not rendered proof');
  if(narrow)assert.equal(panel.panel.snapshot().pane,'detail');
  nodes['evidence-search'].value='';nodes['evidence-search'].emit('input');assert.equal(nodes['evidence-workspace-notice'].hidden,true,'Outside-filter notice must clear once the selected parent is included again');
}
const evictionNotice=observationPanelFixture();
evictionNotice.nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:102"]').click();
evictionNotice.context.events=evictionNotice.context.events.filter(event=>event.sequence_number!=='102');evictionNotice.context.error='disconnected';evictionNotice.panel.sync();
assert.match(evictionNotice.nodes['evidence-workspace-notice'].textContent,/is not in this range of records/);
evictionNotice.nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:101"]').click();
assert.doesNotMatch(evictionNotice.nodes['evidence-workspace-notice'].textContent,/is not in this range of records/);
assert.match(evictionNotice.nodes['evidence-workspace-notice'].textContent,/refresh is unavailable/);
evictionNotice.context.error=null;evictionNotice.panel.sync();assert.equal(evictionNotice.nodes['evidence-workspace-notice'].hidden,true);
const duplicateSource=observationPanelFixture();
duplicateSource.nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:102"]').click();
const duplicateSourceAction=duplicateSource.nodes['evidence-inspector'].querySelector('[data-evidence-action="source"]');
const exactSnapshot=duplicateSource.panel.snapshot();duplicateSource.context.events.push({...duplicateSource.context.events.find(event=>event.sequence_number==='102')});
duplicateSourceAction.click();assert.equal(duplicateSource.sourceCalls,0);assert.equal(duplicateSource.panel.canRestore(exactSnapshot),false);
const coveragePanel=observationPanelFixture();coveragePanel.nodes['evidence-coverage-details'].open=true;
coveragePanel.nodes['evidence-coverage-details'].emit('keydown',{key:'Escape',stopPropagation(){}});
assert.equal(coveragePanel.nodes['evidence-coverage-details'].open,false);assert.equal(coveragePanel.document.activeElement,coveragePanel.nodes['evidence-coverage-details'].querySelector('summary'));
console.log('PASS Evidence review regressions: arrival versus retained holes, scope separation, parent draft preservation, narrow visible-pane focus target, independent selection/error notices and stale duplicate source refusal');
// Execute the real Evidence workspace lifecycle with the immutable comparator.
let hostCalls=[],hostReply=null;
const comparisonHostFixture=observationPanelFixture(false,{fetcher:async(url,options)=>{hostCalls.push({url,options});return hostReply?hostReply():Response.json(comparisonResult);}});
const hc=comparisonHostFixture,n=hc.nodes;
const hostHandle=()=>n['evidence-comparison-panel'].rebEvidenceComparison;
assert.equal(hostHandle(),undefined,'Observation landing must not mount file tools');
n['evidence-package-toggle'].click();assert.equal(hostHandle(),undefined,'Opening package tools must not start comparison');
n['evidence-compare-toggle'].click();const originalHostHandle=hostHandle();assert(originalHostHandle);assert.equal(n['evidence-package-panel'].hidden,true);assert.equal(hc.packageVisible,false);assert.equal(hostCalls.length,0);
assert.equal(hc.document.activeElement,n['evidence-comparison-panel'].querySelector('[data-comparison-side="0"]'));
const hostInputs=n['evidence-comparison-panel'].querySelectorAll('input');for(const input of hostInputs){input.files=[comparisonFile(comparisonOriginal)];input.emit('change');}
const initialFile=hostHandle().controller.model.files[0];hostInputs[0].focus();const firstControl=n['evidence-comparison-panel'].children[1];
hc.panel.sync();assert.equal(hostHandle(),originalHostHandle);assert.equal(hostHandle().controller.model.files[0],initialFile);assert.equal(hc.document.activeElement,hostInputs[0]);assert.equal(n['evidence-comparison-panel'].children[1],firstControl);assert.equal(hostCalls.length,0);
assert(await hostHandle().controller.compare());const acceptedHostResult=hostHandle().controller.model.result;
let releaseHostResponse;hostReply=()=>new Promise(resolve=>{releaseHostResponse=resolve;});const hostPending=hostHandle().controller.compare();while(!releaseHostResponse)await new Promise(resolve=>setTimeout(resolve,0));
n['evidence-comparison-section'].emit('keydown',{key:'Escape'});assert.equal(await hostPending,false);assert.equal(n['evidence-comparison-section'].hidden,false);assert.equal(hc.document.activeElement,n['evidence-comparison-panel'].querySelector('[data-comparison-action="compare"]'));
releaseHostResponse(Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));assert.equal(hostHandle().controller.model.result,acceptedHostResult);
n['evidence-comparison-section'].emit('keydown',{key:'Escape'});assert.equal(n['evidence-comparison-section'].hidden,true);assert.equal(hc.document.activeElement,n['evidence-compare-toggle']);assert.equal(hc.packageVisible,true);
n['evidence-compare-toggle'].click();assert.equal(hostHandle(),originalHostHandle);assert.equal(hostHandle().controller.model.files[0],initialFile);assert.equal(hostHandle().controller.model.result,acceptedHostResult);
let releaseHostFile;hostHandle().controller.select(0,{size:packageGoldenBytes.length,arrayBuffer:()=>new Promise(resolve=>{releaseHostFile=resolve;})});const beforeHostFile=hostCalls.length;const lateHostFile=hostHandle().controller.compare();n['evidence-return'].click();assert.equal(await lateHostFile,false);releaseHostFile(packageGoldenBytes.buffer);await new Promise(resolve=>setTimeout(resolve,0));assert.equal(hostCalls.length,beforeHostFile);assert.equal(n['evidence-investigation'].hidden,false);assert.equal(hc.document.activeElement,n['evidence-package-toggle']);
n['evidence-package-toggle'].click();n['evidence-compare-toggle'].click();hostReply=null;hostHandle().controller.select(0,comparisonFile(comparisonOriginal));
let hideResponse;hostReply=()=>new Promise(resolve=>{hideResponse=resolve;});const hidePending=hostHandle().controller.compare();while(!hideResponse)await new Promise(resolve=>setTimeout(resolve,0));hc.panel.setVisible(false);assert.equal(await hidePending,false);hideResponse(Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));hc.panel.setVisible(true);assert.equal(n['evidence-comparison-section'].hidden,true);assert.equal(hostHandle().controller.model.files[1],hostInputs[1].files[0]);assert.equal(hostCalls.length,beforeHostFile+1);
assert.deepEqual(Object.keys(hc.panel.snapshot()).sort(),['packages','page','pane','requestKey','selectedKey'],'Navigation stores bounded view metadata, never comparison files or result objects');
n['evidence-compare-toggle'].click();const disposedHost=hostHandle();hc.panel.disposeComparison();assert.equal(hostHandle(),undefined);n['evidence-compare-toggle'].click();const replacementHost=hostHandle();assert.notEqual(replacementHost,disposedHost);assert.equal(replacementHost.controller.model.files[0],null);disposedHost.dispose();assert.equal(hostHandle(),replacementHost);assert(n['evidence-comparison-panel'].children.length>0);hc.panel.disposeComparison();
const storedComparison=observationPanelFixture(false,{protocol:'reb:',fetcher:()=>{throw new Error('Stored-native comparison must not dispatch');}});storedComparison.nodes['evidence-package-toggle'].click();storedComparison.nodes['evidence-compare-toggle'].click();assert.equal(storedComparison.nodes['evidence-comparison-panel'].rebEvidenceComparison,undefined);assert.match(storedComparison.nodes['evidence-comparison-unavailable'].textContent,/unavailable in stored-evidence native mode/);
// Unlike directly emitting on the section, a physical key begins at the current
// focus owner. Native disabled buttons lose focus before Escape can bubble.
for(const action of ['compare','previous','next']) {
  let release,requests=0;
  const fixture=observationPanelFixture(false,{nativeFocus:true,fetcher:()=>{requests++;return new Promise(resolve=>{release=resolve;});}});
  const {nodes,document:doc}=fixture;
  nodes['evidence-package-toggle'].click();nodes['evidence-compare-toggle'].click();
  const host=nodes['evidence-comparison-panel'],handle=host.rebEvidenceComparison;
  for(const input of host.querySelectorAll('input')){input.files=[comparisonFile(comparisonOriginal)];input.emit('change');}
  if(action!=='compare')handle.controller.model.result={...comparisonResult,page:{offset:50,next_offset:100}};
  const trigger=host.querySelector(`[data-comparison-action="${action}"]`);
  trigger.disabled=false;trigger.focus();trigger.click();
  assert.equal(handle.controller.model.busy,true);
  assert.equal(doc.activeElement,host.querySelector('[data-comparison-action="cancel"]'),`${action}: disabling the active trigger must hand keyboard ownership to Cancel`);
  for(let turn=0;turn<100&&!release;turn++)await new Promise(resolve=>setTimeout(resolve,0));
  assert(release,'Held comparison must reach the service');
  let stopped=false;
  for(let target=doc.activeElement;target&&!stopped;target=target.parentNode)target.emit('keydown',{key:'Escape',stopPropagation(){stopped=true;}});
  assert.equal(handle.controller.model.busy,false,'Escape from the actual focus owner must cancel');
  assert.equal(nodes['evidence-comparison-section'].hidden,false);
  assert.equal(doc.activeElement,host.querySelector('[data-comparison-action="compare"]'));
  release(Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(requests,1,'Cancellation must not retry');
  fixture.panel.disposeComparison();
}
// Completion may replace only its own disabled focus owner. A newer focus
// selection, including a file input or control outside comparison, wins.
for(const result of ['success','error']) for(const move of [null,'input','outside']) {
  let release;
  const fixture=observationPanelFixture(false,{nativeFocus:true,fetcher:()=>new Promise(resolve=>{release=resolve;})});
  const {nodes,document:doc}=fixture;
  fixture.panel.showPackages(true);fixture.panel.showComparison(true);
  const host=nodes['evidence-comparison-panel'],handle=host.rebEvidenceComparison,inputs=host.querySelectorAll('input');
  for(const input of inputs){input.files=[comparisonFile(comparisonOriginal)];input.emit('change');}
  const compare=host.querySelector('[data-comparison-action="compare"]');compare.focus();compare.click();
  for(let turn=0;turn<100&&!release;turn++)await new Promise(resolve=>setTimeout(resolve,0));
  assert(release);
  const expected=move==='input'?inputs[1]:move==='outside'?nodes['evidence-search']:compare;
  if(move)expected.focus();
  release(result==='success'?Response.json(comparisonResult):new Response('unavailable',{status:503}));
  for(let turn=0;turn<100&&handle.controller.model.busy;turn++)await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(handle.controller.model.busy,false);
  assert.equal(doc.activeElement,expected,`${result}: settlement must preserve ${move||'owned'} focus`);
  assert.equal(Boolean(handle.controller.model.result),result==='success');
  fixture.panel.disposeComparison();
}
console.log('PASS mounted comparison native-disabled focus ownership and focus-routed Escape for Compare/Previous/Next (DOM model, not rendered QA)');
console.log('PASS mounted Evidence comparison host: observation-first lazy entry, draft/focus/DOM retention on refresh, Escape/Close/Return/navigation ownership, late file suppression, metadata-only history, owned disposal/remount and stored-native unavailability');
// Invoke the actual application's page lifecycle handlers, not a replacement.
const comparisonLifecycleApp=await readFile(join(root,'apps/research-ui/app.js'),'utf8');
const comparisonLifecycleSource=comparisonLifecycleApp.slice(comparisonLifecycleApp.indexOf('      // Ordinary refresh/navigation keeps file drafts'),comparisonLifecycleApp.indexOf('      function acceptVmOpcodeWorkspace('));
assert(comparisonLifecycleSource.includes("window.addEventListener('pagehide'"));
assert(!comparisonLifecycleSource.includes('const float32Panel'), 'Lifecycle fixture must stop before unrelated application startup');
let lifecycleReply=null,lifecycleCalls=0;
const lifecycleHost=observationPanelFixture(false,{fetcher:async()=>{lifecycleCalls++;return lifecycleReply?lifecycleReply():Response.json(comparisonResult);}}),lifecycleHooks={};
runInNewContext(comparisonLifecycleSource,{window:{addEventListener:(name,fn)=>{lifecycleHooks[name]=fn;}},document:{querySelector:()=>({hidden:false})},evidenceWorkspace:lifecycleHost.panel});
lifecycleHost.panel.showPackages(true);lifecycleHost.panel.showComparison(true);const lifecyclePanel=()=>lifecycleHost.nodes['evidence-comparison-panel'].rebEvidenceComparison;
for(const input of lifecycleHost.nodes['evidence-comparison-panel'].querySelectorAll('input')){input.files=[comparisonFile(comparisonOriginal)];input.emit('change');}
const lifecycleOriginal=lifecyclePanel(),lifecycleFiles=[...lifecycleOriginal.controller.model.files];
let releaseLifecycle;lifecycleReply=()=>new Promise(resolve=>{releaseLifecycle=resolve;});const lifecyclePending=lifecycleOriginal.controller.compare();while(!releaseLifecycle)await new Promise(resolve=>setTimeout(resolve,0));
lifecycleHooks.pagehide({persisted:true});assert.equal(await lifecyclePending,false);releaseLifecycle(Response.json(comparisonResult));lifecycleHooks.pageshow();assert.equal(lifecyclePanel(),lifecycleOriginal);assert(lifecyclePanel().controller.model.files.every((file,index)=>file===lifecycleFiles[index]));assert.equal(lifecycleHost.nodes['evidence-comparison-section'].hidden,true);assert.equal(lifecycleCalls,1);
lifecycleHost.panel.showComparison(true);lifecycleHooks.pagehide({persisted:false});assert.equal(lifecyclePanel(),undefined);lifecycleHooks.pageshow();assert.equal(lifecyclePanel(),undefined,'Page re-entry must not remount or request implicitly');lifecycleHost.panel.showComparison(true);assert.notEqual(lifecyclePanel(),lifecycleOriginal);assert.equal(lifecyclePanel().controller.model.files[0],null);assert.equal(lifecycleCalls,1);lifecycleHost.panel.disposeComparison();
// An HTTP workspace remains supported when the native application marker is set.
const liveNative=observationPanelFixture(false,{protocol:'http:',native:true});liveNative.panel.showPackages(true);liveNative.panel.showComparison(true);assert(liveNative.nodes['evidence-comparison-panel'].rebEvidenceComparison);assert.equal(liveNative.nodes['evidence-comparison-unavailable'].hidden,true);liveNative.panel.disposeComparison();
console.log('PASS actual pagehide/pageshow handlers: BFCache keeps drafts but cancels work, departing document disposes, re-entry is explicit, and native live HTTP stays supported');


// Exercise the actual shared boundary against the real Evidence controller.
// The lightweight DOM checks identity/ownership; CI owns visibility/geometry.
for (const scenario of ['return','evicted','duplicate','changed-session','interrupted']) {
  const fixture=observationPanelFixture(true), {nodes,document:owner}=fixture;
  const request=fixture.context.request;
  const other={...request,id:'other',events:request.events.map(event=>({...event,session_id:'8'}))};
  const state={requests:[request,other],events:fixture.context.events,artifacts:fixture.context.artifacts,selectedRequestId:request.id,decoderSteps:[],inspectorTab:'evidence'};
  for(const [id,node] of Object.entries(nodes))node.id=id;
  nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:102"]').click();
  const source=nodes['evidence-inspector'].querySelector('[data-evidence-action="source"]');source.focus();
  nodes['evidence-rows'].scrollTop=55;nodes['evidence-inspector'].scrollTop=81;
  const panes=[nodes['evidence-rows'],nodes['evidence-inspector'],nodes['evidence-package-mode']];
  const evidenceRoot={id:'screen-evidence',scrollTop:0,scrollLeft:0,contains:()=>true,matches:s=>s==='#screen-evidence',querySelectorAll:()=>panes,
    querySelector:selector=>selector==='#evidence-open-source'?nodes['evidence-inspector'].querySelector('[data-evidence-action="source"]'):nodes[selector.slice(1)]};
  let screen='evidence',notice='',selections=0;const raf=[];
  const back={focus(){owner.activeElement=back;}};
  const document={get activeElement(){return owner.activeElement;},querySelector:selector=>selector==='.screen:not([hidden])'?{id:`screen-${screen}`}:selector==='#screen-evidence'?evidenceRoot:selector==='#investigation-notice'?{textContent:notice}:selector==='#investigation-back'?back:null};
  const sandbox={state,document,CSS:{escape:s=>s},evidenceWorkspace:fixture.panel,sourceFactsPanel:{},selectedSource:()=>null,integerText:(e,k)=>String(e[k]),requestAnimationFrame:fn=>raf.push(fn),
    selectRequest:id=>{state.selectedRequestId=id;fixture.context={...fixture.context,request:state.requests.find(item=>item.id===id)};fixture.panel.sync();selections++;},
    showScreen:name=>{screen=name;fixture.panel.setVisible(name==='evidence');},noticeWriter:value=>{notice=value;}};
  const code=await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');
  const nav=runInNewContext(appSection('      function requestTraceRoot(','      function requestSignalProfileSelection(')+code+';investigationNotice=noticeWriter;({snapshot:investigationSnapshot,restore:restoreInvestigation,retire:retireInvestigationReturn})',sandbox);
  const saved=nav.snapshot();assert.equal(saved.evidence.selectedKey,'7:42:102');assert.equal(saved.focus,'#evidence-open-source');
  assert(!JSON.stringify(saved).includes('payload'),'History cannot retain record payloads');
  screen='sources';state.selectedRequestId='other';fixture.context={...fixture.context,request:other};fixture.panel.sync();fixture.panel.setVisible(false);
  nodes['evidence-search'].value='newer filter';nodes['evidence-scope'].value='all';
  if(scenario==='evicted')fixture.context.events=fixture.context.events.filter(event=>event.sequence_number!=='102');
  if(scenario==='duplicate')fixture.context.events=[...fixture.context.events,{...fixture.context.events.find(event=>event.sequence_number==='102')}];
  if(scenario==='changed-session')state.requests=[{...request,events:other.events},other];
  const restored=nav.restore(saved);
  if(['evicted','duplicate','changed-session'].includes(scenario)) {assert.equal(restored,false);assert.equal(screen,'sources');assert.equal(selections,0,'Failed preflight must not mutate current request');continue;}
  assert.equal(restored,true);assert.equal(state.selectedRequestId,request.id);assert.equal(fixture.panel.snapshot().pane,'detail');
  if(scenario==='interrupted'){nav.retire();nodes['evidence-inspector'].scrollTop=777;owner.activeElement=nodes['evidence-search'];}
  await Promise.resolve();for(const callback of raf.splice(0))callback();
  assert.equal(nodes['evidence-search'].value,'newer filter');assert.equal(nodes['evidence-scope'].value,'all');
  if(scenario==='interrupted'){assert.equal(nodes['evidence-inspector'].scrollTop,777);assert.equal(owner.activeElement,nodes['evidence-search']);}
  else {assert.equal(nodes['evidence-rows'].scrollTop,55);assert.equal(nodes['evidence-inspector'].scrollTop,81);assert.equal(owner.activeElement.id,'evidence-open-source');assert.match(nodes['evidence-workspace-notice'].textContent,/outside the current filter/);}
}
console.log('PASS shared Evidence return with original request preflight, selected-key/pane ownership, independent scroll, exact focus, preserved current filters, evicted/duplicate/session refusal and interrupted focus (not rendered QA)');
// Final composition: actual shared snapshot/restore owns the Evidence return,
// while independent supplied-file drafts stay outside navigation history.
for(const phase of ['service','file']){
  let release,requests=0,hold=false;
  const fixture=observationPanelFixture(true,{fetcher:async()=>{requests++;return hold&&phase==='service'?new Promise(resolve=>{release=resolve;}):Response.json(comparisonResult);}}),{nodes,document:owner}=fixture;
  const request=fixture.context.request,other={...request,id:'other',events:request.events.map(e=>({...e,session_id:'8'}))};
  const state={requests:[request,other],events:fixture.context.events,artifacts:fixture.context.artifacts,selectedRequestId:request.id,decoderSteps:[],inspectorTab:'evidence'};
  for(const[id,node]of Object.entries(nodes))node.id=id;
  nodes['evidence-rows'].querySelector('[data-evidence-key="7:42:102"]').click();fixture.panel.showPackages(true);fixture.panel.showComparison(true);
  const handle=nodes['evidence-comparison-panel'].rebEvidenceComparison;
  for(const input of nodes['evidence-comparison-panel'].querySelectorAll('input')){input.files=[comparisonFile(comparisonOriginal)];input.emit('change');}
  assert(await handle.controller.compare());const previous=handle.controller.model.result;hold=true;
  if(phase==='file')handle.controller.select(0,{size:packageGoldenBytes.length,arrayBuffer:()=>new Promise(resolve=>{release=resolve;})});
  const files=[...handle.controller.model.files],pending=handle.controller.compare();while(!release)await new Promise(resolve=>setTimeout(resolve,0));
  nodes['evidence-compare-toggle'].focus();nodes['evidence-rows'].scrollTop=55;nodes['evidence-inspector'].scrollTop=81;nodes['evidence-package-mode'].scrollTop=27;
  const panes=[nodes['evidence-rows'],nodes['evidence-inspector'],nodes['evidence-package-mode']];const evidenceRoot={id:'screen-evidence',scrollTop:0,scrollLeft:0,contains:()=>true,matches:s=>s==='#screen-evidence',querySelectorAll:()=>panes,querySelector:s=>nodes[s.slice(1)]};
  let screen='evidence',notice='';const raf=[],back={focus(){owner.activeElement=back;}};
  const document={get activeElement(){return owner.activeElement;},querySelector:s=>s==='.screen:not([hidden])'?{id:`screen-${screen}`}:s==='#screen-evidence'?evidenceRoot:s==='#investigation-notice'?{textContent:notice}:s==='#investigation-back'?back:null};
  const sandbox={state,document,CSS:{escape:s=>s},evidenceWorkspace:fixture.panel,sourceFactsPanel:{},selectedSource:()=>null,integerText:(e,k)=>String(e[k]),requestAnimationFrame:fn=>raf.push(fn),selectRequest:id=>{state.selectedRequestId=id;fixture.context={...fixture.context,request:state.requests.find(r=>r.id===id)};fixture.panel.sync();},showScreen:name=>{screen=name;fixture.panel.setVisible(name==='evidence');},noticeWriter:s=>{notice=s;}};
  const navCode=await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');const nav=runInNewContext(appSection('      function requestTraceRoot(','      function requestSignalProfileSelection(')+navCode+';investigationNotice=noticeWriter;({snapshot:investigationSnapshot,restore:restoreInvestigation,history:createInvestigationHistory})',sandbox);
  const saved=nav.snapshot();assert.equal(saved.focus,'#evidence-compare-toggle');assert.equal(saved.evidence.packages,true);assert(!JSON.stringify(saved).includes('reb-package-v1:sha256:'),'Comparison bytes/IDs are not stored in shared navigation');
  screen='sources';fixture.panel.setVisible(false);state.selectedRequestId='other';fixture.context={...fixture.context,request:other};fixture.panel.sync();assert.equal(await pending,false);
  nodes['evidence-search'].value='newer filter';nodes['evidence-scope'].value='all';assert(nav.restore(saved));await Promise.resolve();for(const callback of raf.splice(0))callback();
  release(phase==='file'?packageGoldenBytes.buffer:Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(screen,'evidence');assert.equal(state.selectedRequestId,request.id);assert.equal(fixture.panel.snapshot().selectedKey,'7:42:102');assert.equal(nodes['evidence-search'].value,'newer filter');assert.equal(nodes['evidence-scope'].value,'all');assert.equal(owner.activeElement,nodes['evidence-compare-toggle']);assert.equal(nodes['evidence-rows'].scrollTop,55);assert.equal(nodes['evidence-inspector'].scrollTop,81);assert.equal(nodes['evidence-package-mode'].scrollTop,27);
  assert.equal(nodes['evidence-comparison-section'].hidden,true);assert(handle.controller.model.files.every((f,i)=>f===files[i]));assert.equal(handle.controller.model.result,phase==='file'?null:previous);assert.equal(requests,phase==='file'?1:2);
  const calls=requests;fixture.panel.showComparison(true);assert.equal(requests,calls);assert.equal(nodes['evidence-comparison-panel'].rebEvidenceComparison,handle);fixture.panel.showComparison(false);fixture.panel.showPackages(false);assert.equal(fixture.panel.snapshot().selectedKey,'7:42:102');assert.equal(nodes['evidence-search'].value,'newer filter');assert.equal(nodes['evidence-rows'].scrollTop,55);
  // The actual workspace arrow consumes shared Back; returning to that saved
  // Evidence stop must use Forward, not a second Back on an empty back stack.
  const trafficRoot={id:'screen-traffic',dataset:{},contains:()=>false,querySelectorAll:()=>[],querySelector:()=>null};
  const sourceRoot={...trafficRoot,id:'screen-sources'},originalQuery=document.querySelector;
  document.querySelector=selector=>selector==='#screen-traffic'?trafficRoot:selector==='#screen-sources'?sourceRoot:selector==='#console-experiment-traffic'?{dataset:{}}:originalQuery(selector);
  sandbox.fieldSets={body:[]};sandbox.renderInspector=()=>{};state.fieldTab='body';
  let historyState,workspaceClick,fallbacks=0;
  const history=nav.history({snapshot:nav.snapshot,restore:nav.restore,changed:value=>{historyState=value;}});
  const flush=async()=>{await Promise.resolve();for(const callback of raf.splice(0))callback();};
  screen='traffic';fixture.panel.setVisible(false);history.record();
  screen='evidence';fixture.panel.setVisible(true);history.record();
  screen='sources';fixture.panel.setVisible(false);assert(history.back());await flush();
  assert.equal(screen,'evidence');assert.equal(historyState.back.screen,'traffic');
  fixture.panel.showPackages(true);fixture.panel.showComparison(true);release=null;
  const leaving=handle.controller.compare();while(!release)await new Promise(resolve=>setTimeout(resolve,0));
  const ownedFiles=[...handle.controller.model.files],beforeLeave=requests;
  const arrow={dataset:{screen:'traffic'},classList:{contains:name=>name==='back-button'},addEventListener:(name,callback)=>{assert.equal(name,'click');workspaceClick=callback;}};
  const workspaceHandler=appSection("      document.querySelectorAll('[data-screen]').forEach(",'      elements.signalFilters.forEach(');
  runInNewContext(workspaceHandler,{document:{querySelectorAll:()=>[arrow]},investigationNavigation:history,showScreen:()=>{fallbacks++;}});
  owner.activeElement=arrow;await workspaceClick();await flush();
  assert.equal(await leaving,false);assert.equal(screen,'traffic');assert.equal(fallbacks,0,'The arrow must use shared history rather than create a new navigation branch');
  assert.equal(historyState.back,null);assert.equal(historyState.forward.screen,'evidence');
  assert.equal(history.back(),false,'The old second-Back driver action cannot return to Evidence');assert.equal(screen,'traffic');
  release(phase==='file'?packageGoldenBytes.buffer:Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));
  assert(history.forward());await flush();
  assert.equal(screen,'evidence');assert.equal(state.selectedRequestId,request.id);
  assert.equal(fixture.panel.snapshot().selectedKey,'7:42:102');assert.equal(fixture.panel.snapshot().packages,true);
  assert.equal(nodes['evidence-comparison-panel'].rebEvidenceComparison,handle);
  assert(handle.controller.model.files.every((file,index)=>file===ownedFiles[index]));
  assert.equal(handle.controller.model.busy,false);assert.equal(nodes['evidence-comparison-section'].hidden,true);assert.equal(requests,beforeLeave,'Forward must not replay the cancelled comparison');
  assert.equal(nodes['evidence-search'].value,'newer filter');assert.equal(nodes['evidence-scope'].value,'all');
  assert.equal(owner.activeElement,back,'The workspace arrow has no stable selector; its return must retain the guarded shared fallback focus');
  assert.equal(nodes['evidence-rows'].scrollTop,55);assert.equal(nodes['evidence-inspector'].scrollTop,81);
  fixture.panel.showComparison(true);assert.equal(owner.activeElement,nodes['evidence-comparison-panel'].querySelector('[data-comparison-side="0"]'));assert.equal(requests,beforeLeave);
  fixture.panel.disposeComparison();
}
console.log('PASS final linked Evidence comparison: actual shared snapshot/restore preserves newer filters, selected record, stable entry focus, independent scroll and file drafts, while cancelling late service/file work without replay or history payloads');

// The rendered fixture tests presentation and user actions. The separate real
// native-writer/HTTP probe establishes authoritative export and validation.
function evidenceBrowserFixture() {
  const fixture={mode:'valid',requests:[],pending:[],lastValidation:null,observationActive:false,derivedRequests:0};
  fixture.observation=observationFixtureContext();
  const bytes=packageGoldenBytes;
  fixture.events=packageGolden.records.events.map(row=>({...row,...row.key}));
  fixture.artifacts=packageGolden.records.artifacts.map(row=>({...row,...row.key}));
  fixture.handle=async(request,response)=>{
    const path=new URL(request.url,'http://127.0.0.1').pathname;
    if(path==='/api/deobfuscation') fixture.derivedRequests++;
    if(fixture.observationActive){
      const send=value=>{response.writeHead(200,{'Content-Type':'application/json','Cache-Control':'no-store'});response.end(JSON.stringify(value));};
      if(fixture.observationFrozen&&['/api/events','/api/artifacts'].includes(path)){response.writeHead(304);response.end();return true;}
      if(path==='/api/events'){send({count:fixture.observation.events.length,events:fixture.observation.events,capture_mode:'live',broker_connected:true,capture_controls_available:false});return true;}
      if(path==='/api/artifacts'){send({count:fixture.observation.artifacts.length,artifacts:fixture.observation.artifacts});return true;}
      if(path==='/api/artifacts/9/content'){
        const parameters=new URL(request.url,'http://127.0.0.1').searchParams,offset=Number(parameters.get('offset')||0),limit=Number(parameters.get('limit')||2097152);
        const bytes=observationSourceBytes.subarray(offset,offset+limit);
        response.writeHead(200,{'Content-Type':'application/octet-stream','X-Artifact-Total-Bytes':String(observationSourceBytes.length),'X-Artifact-Offset':String(offset),'X-Artifact-Truncated':String(offset+bytes.length<observationSourceBytes.length)});response.end(bytes);return true;
      }
    }
    if(!['/api/evidence/packages/export','/api/evidence/packages/validate','/api/evidence/packages/compare'].includes(path)) return false;
    let body=Buffer.alloc(0);
    for await(const chunk of request) {
      if(body.length+chunk.length>(path.endsWith('/compare')?8392704:4194304)){response.writeHead(413);response.end();return true;}
      body=Buffer.concat([body,chunk]);
    }
    fixture.requests.push({path,bytes:body.length});
    if(path.endsWith('/validate'))fixture.lastValidation=body;
    const mode=fixture.mode;
    if(mode==='pending_export'&&path.endsWith('/export')||mode==='pending_validate'&&path.endsWith('/validate')||mode==='pending_compare'&&path.endsWith('/compare')) await new Promise(resolve=>fixture.pending.push(resolve));
    if(response.destroyed)return true;
    const send=(status,value)=>{response.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'});response.end(value);};
    if(mode==='writer_busy'){send(409,'{"error":"Synthetic held writer lease"}');return true;}
    if(mode==='unavailable'){send(503,'{"error":"Synthetic unavailable guarded store"}');return true;}
    if(path.endsWith('/export')){send(200,bytes);return true;}
    if(path.endsWith('/compare')){
      let supplied;try{supplied=JSON.parse(body);}catch{send(400,'{}');return true;}
      if(mode==='invalid'||body.includes(Buffer.from('"protocol_version": 1, "protocol_version": 1'))){send(400,'{}');return true;}
      const value=supplied.right?.package_id===comparisonChangedResult.right_package_id?structuredClone(comparisonChangedResult):structuredClone(comparisonResult);
      if(mode==='comparison_inconsistent')value.counts.equal_declared_metadata++;
      if(mode==='comparison_wrong_id')value.right_package_id='reb-package-v1:sha256:'+'0'.repeat(64);
      send(200,JSON.stringify(value));return true;
    }
    const invalid=mode==='invalid'||body.includes(Buffer.from('"protocol_version": 1, "protocol_version": 1'));
    const value=mode==='unsupported'?{...packageInvalid,status:'unsupported'}:invalid?packageInvalid:packageValid;
    send(200,JSON.stringify(value));return true;
  };
  fixture.release=()=>{for(const resolve of fixture.pending.splice(0))resolve();};
  return fixture;
}
// Exercise raw request admission and fixture status transitions before launching
// Chrome so a broken synthetic service cannot silently masquerade as UI success.
const evidenceFixtureControl=evidenceBrowserFixture();
async function evidenceFixtureResponse(path,body,mode='valid') {
  evidenceFixtureControl.mode=mode;
  const response={destroyed:false,writeHead(status,headers){this.status=status;this.headers=headers;},end(value){this.body=value;}};
  assert(await evidenceFixtureControl.handle({url:path,async *[Symbol.asyncIterator](){yield body;}},response));return response;
}
assert.deepEqual((await evidenceFixtureResponse('/api/evidence/packages/export',Buffer.from('{}'))).body,packageGoldenBytes);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/validate',packageGoldenBytes)).body).status,'valid');
for(const [mode,status] of [['writer_busy',409],['unavailable',503]])assert.equal((await evidenceFixtureResponse('/api/evidence/packages/export',Buffer.from('{}'),mode)).status,status);
for(const status of ['invalid','unsupported'])assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/validate',packageGoldenBytes,status)).body).status,status);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/compare',Buffer.from('{}'))).body).comparison_id,comparisonResult.comparison_id);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/compare',Buffer.from(JSON.stringify({right:{package_id:comparisonChangedResult.right_package_id}})))).body).counts.changed_declared_metadata,1);
assert(comparisonUI.validResult(comparisonChangedResult,0,packageGolden.package_id,JSON.parse(new TextDecoder().decode(comparisonChangedInput)).package_id),'Changed product fixture must pass the actual UI response contract');
console.log('PASS Evidence browser fixture raw bytes, valid/invalid/unsupported, comparison and guarded-export errors (not rendered QA)');


const canvasFixtureOptions={artifact:canvasArtifact,png:canvasPngFixture,pngUrl:canvasPngUrl,chunk:canvasPngChunk};
await checkCanvasFixture(await canvasEvidenceFixture(canvasFixtureOptions),sourcesFixtureModels,canvasProductionRules.inspectCanvasPng);

console.log('PASS retained native/offline UI models; no rendered browser QA performed');
