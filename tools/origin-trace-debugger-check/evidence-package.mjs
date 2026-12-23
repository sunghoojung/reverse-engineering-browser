// Evidence package model and controller: exact-byte export and validation,
// canonical keys, selection, bounded readers, interruption and stale replies.
// Exports the golden package fixtures that later cases reuse.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {fakeClock, root} from './harness.mjs';
import {countTextSource} from '../count-text-source.mjs';

// Exact-byte package workflow: the real HTTP validator remains authoritative.
const packageUI = runInNewContext(
  countTextSource + (await readFile(join(root, 'apps/research-ui/evidence_package.js'), 'utf8')) +
  ';({evidencePackageKey,evidencePackageKeyText,evidencePackageSelectionKey,evidencePackageUnavailable,evidencePackageReadBytes,evidencePackageValidationResult,evidencePackageView,createEvidencePackageController})',
  {TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,fetch},
);
const packageClock = fakeClock();
const packageClockUI = runInNewContext(
  countTextSource + (await readFile(join(root, 'apps/research-ui/evidence_package.js'), 'utf8')) + ';({createEvidencePackageController})',
  {TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,fetch,...packageClock.globals},
);
const packageGoldenBytes = new Uint8Array(await readFile(join(root,'apps/origin-trace-backend/assets/evidence-packages/golden-v1.json')));
const packageGolden = JSON.parse(new TextDecoder().decode(packageGoldenBytes));
const packageValid = {protocol_version:1,status:'valid',package_id:packageGolden.package_id,origin:'untrusted_input',authenticity:'not_established',artifact_bytes:'not_present_not_reverified',
  checks:{structure:'passed',semantic_digest:'passed',references:'passed',metadata_profile:'passed'},issues:[],issues_truncated:false};
const packageInvalid = {...packageValid,status:'invalid',package_id:null,checks:{...packageValid.checks,structure:'failed'},issues:[{code:'duplicate_json_key',section:'document',index:null}]};
assert(packageUI.evidencePackageValidationResult(packageValid));
for (const value of [{...packageValid,authenticity:'verified'}, {...packageValid,artifact_bytes:'verified'}, {...packageValid,checks:{...packageValid.checks,references:'not_run'}},
  {...packageValid,issues:packageInvalid.issues}, {...packageValid,package_id:null}, {...packageValid,issues_truncated:true}]) assert.equal(packageUI.evidencePackageValidationResult(value),false);
assert.equal(packageUI.evidencePackageKey('event',{session_id:'18446744073709551615',process_id:4294967295,sequence_number:'18446744073709551615'}).sequence_number,'18446744073709551615');
for (const key of [{session_id:7,process_id:42,sequence_number:'1'}, {session_id:'07',process_id:42,sequence_number:'1'}, {session_id:'7',process_id:0,sequence_number:'1'},
  {session_id:'7',process_id:42,sequence_number:'18446744073709551616'}, {session_id:'7',process_id:42,sequence_number:'0'}]) assert.equal(packageUI.evidencePackageKey('event',key),null);
assert.equal(packageUI.evidencePackageKey('artifact',{session_id:'7',artifact_id:'9',payload:'secret'}).payload,undefined);
assert.notEqual(packageUI.evidencePackageKeyText('event',{session_id:'7',process_id:42,sequence_number:'1'}),packageUI.evidencePackageKeyText('event',{session_id:'8',process_id:42,sequence_number:'1'}));
assert.match(packageUI.evidencePackageUnavailable('file:'),/need a backend/);
// The stored window forwards the three package operations like a live page.
for (const protocol of ['http:', 'reb:']) assert.equal(packageUI.evidencePackageUnavailable(protocol),'');
assert.equal(packageUI.evidencePackageView(packageGolden,packageValid).package_id,packageValid.package_id);
assert.throws(()=>packageUI.evidencePackageView({...packageGolden,package_id:'different'},packageValid));
await assert.rejects(packageUI.evidencePackageReadBytes(new Response(new Uint8Array(5)),4),/byte limit/);
// Transport fragmentation cannot create an unbounded retained chunk array.
let fragmentIndex=0;
const fragmented=new Response(new ReadableStream({pull(stream){if(fragmentIndex===8192)stream.close();else stream.enqueue(new Uint8Array([fragmentIndex++%251]));}}));
const fragmentedBytes=await packageUI.evidencePackageReadBytes(fragmented,8192);
assert.equal(fragmentedBytes.length,8192);assert.equal(fragmentedBytes.buffer.byteLength,8192);
assert(fragmentedBytes.every((byte,index)=>byte===index%251));
let fragmentedCancelled=false;
await assert.rejects(packageUI.evidencePackageReadBytes(new Response(new ReadableStream({pull(stream){stream.enqueue(new Uint8Array());},cancel(){fragmentedCancelled=true;}})),4),/transport chunk limit/);
assert.equal(fragmentedCancelled,true);
// Real streams close pending reads before their producer's cancellation cleanup
// settles; a never-settling cancel hook must not defeat limits or Cancel.
// The deadline only tells a read that never settles from one that does: reading
// 65536 empty chunks to the chunk limit took up to 4.8 s on a loaded machine.
const packageWithinDeadline=async promise=>{let timer;try{return await Promise.race([promise,new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error('Package reader did not retire within the fixture deadline')),30000);})]);}finally{clearTimeout(timer);}};
for(const empty of [false,true]){
  let cancelled=0;
  const response=new Response(new ReadableStream({pull(stream){stream.enqueue(new Uint8Array(empty?0:5));},cancel(){cancelled++;return new Promise(()=>{});}}));
  await packageWithinDeadline(assert.rejects(packageUI.evidencePackageReadBytes(response,4),empty?/transport chunk limit/:/byte limit/));
  assert.equal(cancelled,1);assert.equal(response.body.locked,false);
}
const packageAbort=new AbortController();let cancelledPending=0;
const pendingBody=new Response(new ReadableStream({cancel(){cancelledPending++;return new Promise(()=>{});}}));
const pendingRead=packageUI.evidencePackageReadBytes(pendingBody,4,packageAbort.signal);
packageAbort.abort();await packageWithinDeadline(assert.rejects(pendingRead,/cancelled/));assert.equal(cancelledPending,1);assert.equal(pendingBody.body.locked,false);
const packageSharedChunk=new Uint8Array(1024*1024);let packageSharedIndex=0;
const sharedResponse=new Response(new ReadableStream({pull(stream){if(packageSharedIndex===16)stream.close();else{packageSharedChunk[17]=packageSharedIndex++;stream.enqueue(packageSharedChunk.subarray(17,18));}}},{highWaterMark:0}));
const sharedBytes=await packageUI.evidencePackageReadBytes(sharedResponse,16);assert.deepEqual([...sharedBytes],Array.from({length:16},(_,i)=>i));assert.equal(sharedBytes.buffer.byteLength,16);
// A package reply has no deadline, size or chunk limit: an endless fragmented
// one is read past 65,536 chunks and, 64 bytes wide, past the 4 MiB packages
// were once capped at, until Cancel stops it.
for(const width of [0,1,64]) {
  let fragmentedCancels=0,pulls=0;
  const fragmented=packageUI.createEvidencePackageController({getSelection:()=>packageGolden.selection,protocol:'http:',onChange:()=>{},
    fetcher:async()=>new Response(new ReadableStream({pull(stream){pulls++;stream.enqueue(new Uint8Array(width));},cancel(){fragmentedCancels++;return new Promise(()=>{});}}))});
  const run=fragmented.export();
  while(pulls<70000) await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(fragmented.model.status,'loading');
  fragmented.cancel();await packageWithinDeadline(run);assert.equal(fragmented.model.status,'cancelled');assert.equal(fragmentedCancels,1);
}
const packageRequests=[];
let packageSelection=structuredClone(packageGolden.selection);
const packageController=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:async(url,options)=>{
  packageRequests.push({url,options}); return url.endsWith('/export') ? new Response(packageGoldenBytes) : Response.json(packageValid);
}});
await packageController.export();
assert.equal(packageRequests.length,2);
assert.equal(packageRequests[0].url,'/api/evidence/packages/export');
assert.equal(packageRequests[1].url,'/api/evidence/packages/validate');
assert.deepEqual(JSON.parse(new TextDecoder().decode(packageRequests[0].options.body)),{protocol_version:1,profile:'reb-metadata-only-v1',selection:packageSelection});
assert.deepEqual(packageRequests[1].options.body,packageGoldenBytes,'Export validation must preserve exact bytes');
assert.equal(packageController.model.status,'ready');
assert.deepEqual(packageController.model.bytes,packageGoldenBytes);
packageController.clear(); assert.equal(packageController.model.bytes,null);
// Duplicate members, invalid UTF-8, whitespace and BOM survive the client boundary.
for (const bytes of [new TextEncoder().encode('{"format":"a","format":"b"}'),new Uint8Array([0xef,0xbb,0xbf,0x7b,0xff,0x7d]),new TextEncoder().encode('  {"x":1}\n')]) {
  let received;
  const control=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:async(url,options)=>{
    assert.equal(url,'/api/evidence/packages/validate'); received=options.body; return Response.json(packageInvalid);
  }});
  await control.validate({size:bytes.length,arrayBuffer:async()=>bytes.buffer});
  assert.deepEqual(received,bytes,'Never parse or reserialize input before server validation');
  assert.equal(control.model.status,'invalid'); assert.equal(control.model.bytes,null); assert.equal(control.model.document,null);
}
let packagePending=[];
const delayedPackage=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:(url,options)=>new Promise(resolve=>packagePending.push({url,options,resolve}))});
const packageFirst=delayedPackage.export(); await delayedPackage.export(); assert.equal(packagePending.length,1,'Double export starts only one operation');
delayedPackage.cancel(); assert.equal(packagePending[0].options.signal.aborted,true);
packagePending[0].resolve(new Response(packageGoldenBytes)); await packageFirst;
assert.equal(packagePending.length,1,'Cancelled export cannot begin validation'); assert.equal(delayedPackage.model.document,null);
const packageSecond=delayedPackage.export(); packagePending[1].resolve(new Response(packageGoldenBytes));
while(packagePending.length<3) await new Promise(resolve=>setTimeout(resolve,0));
delayedPackage.clear(); packagePending[2].resolve(Response.json(packageValid)); await packageSecond;
assert.equal(delayedPackage.model.bytes,null,'Changed selection/close cannot accept delayed validation');
let packageFileResolve;
const packageSlowFile=delayedPackage.validate({size:packageGoldenBytes.length,arrayBuffer:()=>new Promise(resolve=>{packageFileResolve=resolve;})});
delayedPackage.cancel(); packageFileResolve(packageGoldenBytes.buffer); await packageSlowFile;
assert.equal(packagePending.length,3,'A cancelled file read cannot send a request');
for (const status of [400,404,408,409,413,422,503]) {
  let calls=0;
  const rejected=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:async()=>{calls++;return new Response('{}',{status});}});
  await rejected.export(); assert.equal(calls,1,'Rejected export must not auto-retry or validate'); assert.equal(rejected.model.status,'error'); assert.equal(rejected.model.bytes,null);
  if(status===409) assert.match(rejected.model.message,/No writer was stopped/);
  if(status===503) assert.match(rejected.model.message,/legacy stores are unsupported/);
}
const packageOffline=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'reb:',onChange:()=>{},fetcher:()=>{throw new Error('Offline must not fetch');}});
await packageOffline.export(); assert.equal(packageOffline.model.status,'error');
let emptyRead=false;
await packageController.validate({size:0,arrayBuffer:async()=>{emptyRead=true;return new ArrayBuffer(0);}});
assert.equal(emptyRead,false,'An empty file is refused before it is read');
// A file past the 4 MiB packages were once capped at reaches the validator whole.
const largeFile=new Uint8Array(4194305).fill(0x20);let largeBody=null;
const largeControl=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},
  fetcher:async(_url,options)=>{largeBody=options.body;return Response.json(packageInvalid);}});
await largeControl.validate({size:largeFile.length,arrayBuffer:async()=>largeFile.buffer});
assert.equal(largeBody?.byteLength,4194305);assert.equal(largeControl.model.status,'invalid');
const packageWrongSelection=packageUI.createEvidencePackageController({getSelection:()=>({events:packageSelection.events.slice(0,1),artifacts:[]}),protocol:'http:',onChange:()=>{},
  fetcher:async url=>url.endsWith('/export')?new Response(packageGoldenBytes):Response.json(packageValid)});
await packageWrongSelection.export(); assert.equal(packageWrongSelection.model.status,'error'); assert.equal(packageWrongSelection.model.bytes,null);
// A reply that never arrives has no deadline: it waits, counting seconds, until Cancel.
let packageSlowChanges=0,packageSlowStarted;
const packageSlow=packageClockUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>packageSlowChanges++,
  fetcher:async(_url,{signal})=>{packageSlowStarted=true;return new Response(new ReadableStream({start(stream){signal.addEventListener('abort',()=>stream.error(new DOMException('Aborted','AbortError')),{once:true});}}));}});
const packageSlowRun=packageSlow.export();
while(!packageSlowStarted)await new Promise(resolve=>setTimeout(resolve,0));
packageClock.advance(1000);
assert.equal(packageSlow.model.status,'loading');assert.match(packageSlow.model.message,/ 1 s$/);
packageSlow.cancel();await packageSlowRun;
assert.equal(packageSlow.model.status,'cancelled'); assert.match(packageSlow.model.message,/Cancelled/); assert.equal(packageSlow.model.bytes,null); assert(packageSlowChanges>=3);
console.log('Evidence package exact-byte, selection, bounds and interruption contracts passed');
// Canonical backend JSON sorts object members; identity is order-independent.
const reorderedPackage = structuredClone(packageGolden);
for (const kind of ['events', 'artifacts']) {
  reorderedPackage.selection[kind] = reorderedPackage.selection[kind].map(key => Object.fromEntries(Object.entries(key).sort())).reverse();
}
assert.equal(packageUI.evidencePackageSelectionKey(reorderedPackage.selection), packageUI.evidencePackageSelectionKey(packageGolden.selection));
const orderedBytes = new TextEncoder().encode(JSON.stringify(reorderedPackage));
const orderedControl = packageUI.createEvidencePackageController({getSelection:()=>packageGolden.selection,protocol:'http:',onChange:()=>{},
  fetcher:async url=>url.endsWith('/export')?new Response(orderedBytes):Response.json(packageValid)});
await orderedControl.export(); assert.equal(orderedControl.model.status,'ready'); assert.deepEqual(orderedControl.model.bytes,orderedBytes);
await orderedControl.validate({size:0}); assert.equal(orderedControl.model.bytes,null,'An invalid new file cannot leave an older package downloadable');
let selectionReply;
const changingControl = packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},
  fetcher:()=>new Promise(resolve=>{selectionReply=resolve;})});
const changedSelectionRun = changingControl.export(); packageSelection = {events:[],artifacts:[]};
selectionReply(new Response(packageGoldenBytes)); await changedSelectionRun;
assert.equal(changingControl.model.bytes,null); assert.equal(changingControl.model.status,'idle');
packageSelection = structuredClone(packageGolden.selection);
let cancelledFileResolve, cancelledFileCalls = 0;
const cancelledFile = packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:()=>{cancelledFileCalls++;}});
const cancelledFileRun = cancelledFile.validate({size:packageGoldenBytes.length,arrayBuffer:()=>new Promise(resolve=>{cancelledFileResolve=resolve;})});
await new Promise(resolve=>setTimeout(resolve,15)); assert.equal(cancelledFile.model.status,'loading');
cancelledFile.cancel(); assert.equal(cancelledFile.model.status,'cancelled');
cancelledFileResolve(packageGoldenBytes.buffer); await cancelledFileRun;
assert.equal(cancelledFileCalls,0,'A file read completing after Cancel cannot send original bytes');
for (const status of ['invalid','unsupported']) {
  const control=packageUI.createEvidencePackageController({getSelection:()=>packageSelection,protocol:'http:',onChange:()=>{},fetcher:async()=>Response.json({...packageInvalid,status})});
  await control.validate({size:packageGoldenBytes.length,arrayBuffer:async()=>packageGoldenBytes.buffer});
  assert.equal(control.model.status,status); assert.equal(control.model.bytes,null);
}
console.log('PASS package canonical-key order, direct stale selection, unsupported response and a cancelled non-abortable file read');

export {packageGolden, packageGoldenBytes, packageInvalid, packageValid};
