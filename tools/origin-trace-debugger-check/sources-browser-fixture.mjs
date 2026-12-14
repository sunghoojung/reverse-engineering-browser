// Decoder handoff roots, the Sources browser HTTP fixture with the history and
// tree fixture checks, and held source operation terminal receipts.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {sourceFactsServer} from '../check-source-facts-ui.mjs';
import {checkSourcesHistoryFixture} from '../check-sources-history.mjs';
import {checkSourcesTreeFixture} from '../check-sources-tree.mjs';
import {evidenceModelsSource} from '../evidence-models-source.mjs';
import {root} from './harness.mjs';
import {ui} from './console-wasm-models.mjs';
import {ownedPayload, ownershipHash} from './sources-ownership.mjs';
import {ownedDerivedPayload, sourceOwnershipOperationObserver} from './sources-derived-history.mjs';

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
const sourcesFixtureModels = runInNewContext(evidenceModelsSource(root)+';({isBrokerResponse,isArtifactResponse})',{TextEncoder});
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

export {sourcesFixtureModels};
