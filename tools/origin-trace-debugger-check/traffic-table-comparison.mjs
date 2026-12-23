// The Traffic table model that traffic-requests.mjs renders (row window,
// sorting, labels), then the supplied evidence package comparison controller,
// its mounted panel and its review repairs.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {fakeClock, root, trafficDocument, TrafficFixtureNode, uiRequest} from './harness.mjs';
import {packageGolden, packageGoldenBytes} from './evidence-package.mjs';
import {packageSource} from './package-panel.mjs';
import {countTextSource} from '../count-text-source.mjs';
import {chromiumNamesSource} from '../evidence-models-source.mjs';

const trafficSource = countTextSource + chromiumNamesSource + (await Promise.all(["traffic_view.js", "traffic_view_rows.js", "traffic_view_coverage.js"]
  .map(name => readFile(join(root, "apps/research-ui", name), "utf8")))).join("");
const trafficUI = runInNewContext(trafficSource + ";({trafficSortedRequests,trafficWindow,renderTrafficRows,renderTrafficDetails,trafficSearchRequests,trafficTableTypeLabel,trafficTargetParts,trafficTimeLabel,trafficNetError,TRAFFIC_ROW_LIMIT})", {
  document: trafficDocument, URL, TextEncoder, TextDecoder, Uint8Array, queueMicrotask,
  navigator: {clipboard: {writeText: async () => {}}}, setTimeout: () => 0,
  createSourceTokenizer: () => ({}), sourceSyntaxTokens: text => [{type: "plain", text}],
});
const retainedTraffic = Array.from({length: 5000}, (_, index) => uiRequest(String(index), {time: index % 20}));
assert.equal(trafficUI.TRAFFIC_ROW_LIMIT, 500);
for (const type of ["constructor", "__proto__", null]) assert.equal(trafficUI.trafficTableTypeLabel(type), "Other");
assert.equal(trafficUI.trafficWindow(retainedTraffic, 0).rows.length, 500);
assert.equal(trafficUI.trafficWindow(retainedTraffic, 5000).start, 4500);
assert.equal(trafficUI.trafficWindow(retainedTraffic.slice(30), 300, "300").start, 270);
for (const direction of [1, -1]) {
  const sorted = trafficUI.trafficSortedRequests(retainedTraffic, "time", direction);
  assert.equal(sorted[0].time, direction === 1 ? 0 : 19);
  assert.equal(sorted[0].id, direction === 1 ? "0" : "19");
}
assert.equal(trafficUI.trafficSortedRequests([uiRequest("pending"), uiRequest("done", {time: 2})], "time", -1)[0].id, "done");
assert.deepEqual(Array.from(trafficUI.trafficSortedRequests([uiRequest("native", {time: "12.300 ms"}), uiRequest("cdp", {time: 2})], "time"), request => request.id), ["cdp", "native"]);
// A captured row's exact duration text gets the compact label a number gets,
// so a request over a second fits the Time column.
for (const [time, label] of [["1172.569 ms", "1.17 s"], ["3.705 ms", "3.7 ms"], ["349.031 ms", "349 ms"], [1172.569, "1.17 s"], ["pending", "—"]]) {
  assert.equal(trafficUI.trafficTimeLabel(time), label, String(time));
}
// Supplied-package comparison is secondary, explicit, bounded and read-only.
const comparisonResult = JSON.parse(await readFile(join(root,'apps/origin-trace-backend/assets/evidence-packages/comparison-equal-v1.json'),'utf8'));
const comparisonChangedInput = new Uint8Array(await readFile(join(root,'apps/origin-trace-backend/assets/evidence-packages/comparison-changed-input-v1.json')));
const comparisonChangedResult = JSON.parse(await readFile(join(root,'apps/origin-trace-backend/assets/evidence-packages/comparison-changed-result-v1.json'),'utf8'));
const comparisonSource = await readFile(join(root,'apps/research-ui/evidence_comparison.js'),'utf8');
const comparisonUI = runInNewContext(packageSource+'\n'+comparisonSource+'\nRebEvidenceComparison', {TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,fetch});
const comparisonFile = raw => { const bytes = new TextEncoder().encode(raw);return {size:bytes.length,arrayBuffer:async()=>bytes.buffer}; };
const comparisonOriginal = JSON.stringify(packageGolden);
let comparisonReply = () => Response.json(comparisonResult), comparisonCalls = [];
const comparisonController = comparisonUI.createController({fetcher:async(url,options)=>{comparisonCalls.push({url,options});return comparisonReply();}});
comparisonController.select(0,comparisonFile(comparisonOriginal)); comparisonController.select(1,comparisonFile(comparisonOriginal));
assert.equal(comparisonCalls.length,0,'Choosing local files must not dispatch');
assert(await comparisonController.compare()); assert.equal(comparisonCalls.length,1);
assert.equal(comparisonCalls[0].url,'/api/evidence/packages/compare');assert.equal(comparisonController.model.result.selected_metadata_equal,true);
const previousComparison=comparisonController.model.result;comparisonReply=()=>Response.json({error:'PRIVATE_CANARY'},{status:400});
assert.equal(await comparisonController.compare(),false);assert.equal(comparisonController.model.result,previousComparison);assert(!comparisonController.model.message.includes('PRIVATE_CANARY'));
comparisonReply=()=>Response.json({error:'PRIVATE_CANARY',code:'resource_limit'},{status:503});assert.equal(await comparisonController.compare(),false);assert.match(comparisonController.model.message,/busy or unavailable/);assert.equal(comparisonController.model.result,previousComparison);assert(!comparisonController.model.message.includes('PRIVATE_CANARY'));
comparisonController.select(0,comparisonFile(comparisonOriginal.replace('"process_id":42','"process_id":42,"process_id":42')));
await comparisonController.compare();assert.match(comparisonCalls.at(-1).options.body,/"process_id":42,"process_id":42/,'Original duplicate members reach strict service unchanged');
// A file past the 4 MiB packages were once capped at is read and sent whole; an empty one is never read.
comparisonController.select(0,comparisonFile(comparisonOriginal+' '.repeat(4194305)));await comparisonController.compare();
assert.equal(comparisonCalls.at(-1).options.body.length,comparisonCalls[0].options.body.length+4194305);
comparisonController.select(0,{size:0,arrayBuffer(){throw new Error('Empty file read');}});const noReadCalls=comparisonCalls.length;await comparisonController.compare();assert.equal(comparisonCalls.length,noReadCalls);
comparisonController.select(0,{size:1,arrayBuffer:async()=>new Uint8Array([255]).buffer});await comparisonController.compare();assert.equal(comparisonCalls.length,noReadCalls,'Invalid UTF-8 never dispatches');
let finishComparisonFile;comparisonController.select(0,{size:1,arrayBuffer:()=>new Promise(resolve=>{finishComparisonFile=resolve;})});
const cancelledComparison=comparisonController.compare();comparisonController.close();assert.equal(await cancelledComparison,false);finishComparisonFile(new Uint8Array([123]).buffer);await Promise.resolve();assert.equal(comparisonCalls.length,noReadCalls,'Retired file read cannot dispatch');
let finishComparisonReply;comparisonReply=()=>new Promise(resolve=>{finishComparisonReply=resolve;});comparisonController.select(0,comparisonFile(comparisonOriginal));
const lateComparison=comparisonController.compare();while(!finishComparisonReply) await new Promise(resolve=>setTimeout(resolve,0));
await comparisonController.compare();assert.equal(comparisonCalls.length,noReadCalls+1,'Repeated Compare does not replay');
comparisonController.clear();assert.equal(await lateComparison,false);finishComparisonReply(Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));assert.equal(comparisonController.model.result,null);
comparisonReply=()=>Response.json({...comparisonResult,right_package_id:'reb-package-v1:sha256:'+'0'.repeat(64)});
comparisonController.select(0,comparisonFile(comparisonOriginal));comparisonController.select(1,comparisonFile(comparisonOriginal));assert.equal(await comparisonController.compare(),false);assert.equal(comparisonController.model.result,null,'Wrong input identity cannot populate results');
comparisonReply=()=>new Response(new Uint8Array(524289));assert.equal(await comparisonController.compare(),false);assert.equal(comparisonController.model.result,null);
comparisonController.dispose();
// A comparison has no deadline: it counts seconds until it finishes or Cancel retires it.
const comparisonClock = fakeClock();
const comparisonClockUI = runInNewContext(packageSource+'\n'+comparisonSource+'\nRebEvidenceComparison',
  {TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,fetch,...comparisonClock.globals});
let comparisonLateReply;
const comparisonSlow=comparisonClockUI.createController({fetcher:()=>new Promise(resolve=>{comparisonLateReply=resolve;})});
comparisonSlow.select(0,comparisonFile(comparisonOriginal));comparisonSlow.select(1,comparisonFile(comparisonOriginal));
const comparisonSlowRun=comparisonSlow.compare();
while(!comparisonLateReply)await new Promise(resolve=>setTimeout(resolve,0));
comparisonClock.advance(1000);
assert.equal(comparisonSlow.model.busy,true);assert.match(comparisonSlow.model.message,/ 1 s$/);
comparisonSlow.close();
let comparisonWatchdog;
try {assert.equal(await Promise.race([comparisonSlowRun,new Promise((_,reject)=>{comparisonWatchdog=setTimeout(()=>reject(new Error('Cancelled comparison failed to settle')),2000);})]),false);}finally{clearTimeout(comparisonWatchdog);}
assert.equal(comparisonSlow.model.busy,false);assert.match(comparisonSlow.model.message,/closed/);assert.equal(comparisonSlow.model.result,null);comparisonLateReply(Response.json(comparisonResult));await new Promise(resolve=>setTimeout(resolve,0));assert.equal(comparisonSlow.model.result,null);comparisonSlow.dispose();

// Actual mount/event listeners use a small DOM. This is not rendered UI proof.
class ComparisonNode extends TrafficFixtureNode {
  async emit(type){await Promise.all((this.listeners.get(type)||[]).map(fn=>fn({target:this})));}
  removeEventListener(type,fn){this.listeners.set(type,(this.listeners.get(type)||[]).filter(v=>v!==fn));}
}
const comparisonDocument={createElement:tag=>new ComparisonNode(tag)};const comparisonHost=new ComparisonNode('section');comparisonHost.ownerDocument=comparisonDocument;
const comparisonMounted=comparisonUI.mount(comparisonHost,{fetcher:async()=>Response.json(comparisonResult)});
assert.equal(comparisonUI.mount(comparisonHost),comparisonMounted,'Mount is idempotent');
const comparisonInputs=comparisonHost.querySelectorAll('input');comparisonInputs.forEach(input=>{input.files=[comparisonFile(comparisonOriginal)];});for(const input of comparisonInputs) await input.emit('change');
await comparisonHost.querySelectorAll('button')[0].emit('click');assert.match(comparisonHost.textContent,/11 equal/);assert.match(comparisonHost.textContent,/unknown or partial capture/i);assert.match(comparisonHost.textContent,/Raw bytes were not reverified/);
assert.equal(comparisonHost.querySelectorAll('li').length,11);comparisonMounted.close();assert.equal(comparisonMounted.controller.model.result.comparison_id,comparisonResult.comparison_id);
comparisonMounted.dispose();assert.equal(comparisonHost.children.length,0);assert.equal(comparisonHost.rebEvidenceComparison,undefined);
console.log('PASS secondary comparison originals, UTF-8, size bounds, explicit dispatch, duplicate preservation, stable identities, retained failures, repeated clicks, cancellation, late replies and mount/dispose');

// Review regressions: malformed successful replies must preserve the last result.
const differentPackageId='reb-package-v1:sha256:'+'1'.repeat(64);
const distinctComparison=structuredClone(comparisonResult);
distinctComparison.right_package_id=differentPackageId;distinctComparison.package_metadata_equal=false;
for(const row of distinctComparison.rows)if(row.right)row.right.package_id=differentPackageId;
assert(comparisonUI.validResult(distinctComparison,0,comparisonResult.left_package_id,differentPackageId));
const changedComparison=structuredClone(distinctComparison);
changedComparison.rows[0].status='changed_declared_metadata';changedComparison.rows[0].differences=[{field:'kind',left:{kind:'scalar',value:'javascript'},right:{kind:'scalar',value:'wasm'}}];
changedComparison.counts.equal_declared_metadata--;changedComparison.counts.changed_declared_metadata++;changedComparison.selected_metadata_equal=false;
assert(comparisonUI.validResult(changedComparison,0,comparisonResult.left_package_id,differentPackageId),'Changed descriptors may retain matching declared hashes');
const corruptComparisons=[];
for(const wrap of [id=>[id],id=>({value:id}),()=>null,()=>17,()=>true,id=>id+'\n']){
  const comparison=structuredClone(comparisonResult);comparison.comparison_id=wrap(comparison.comparison_id);corruptComparisons.push(comparison);
  const row=structuredClone(comparisonResult);row.rows[0].row_id=wrap(row.rows[0].row_id);corruptComparisons.push(row);
}
const duplicateArrayIds=structuredClone(comparisonResult);duplicateArrayIds.comparison_id=[duplicateArrayIds.comparison_id];duplicateArrayIds.rows[0].row_id=[duplicateArrayIds.rows[0].row_id];duplicateArrayIds.rows[1]=structuredClone(duplicateArrayIds.rows[0]);corruptComparisons.push(duplicateArrayIds);
const duplicateStringIds=structuredClone(comparisonResult);duplicateStringIds.rows[1].row_id=duplicateStringIds.rows[0].row_id;corruptComparisons.push(duplicateStringIds);
const countsContradiction=structuredClone(comparisonResult);countsContradiction.rows[0].status='changed_declared_metadata';countsContradiction.rows[0].differences=[{field:'byte_size',left:{kind:'scalar',value:'0'},right:{kind:'scalar',value:'1'}}];countsContradiction.rows[0].declared_content_hash_match=false;corruptComparisons.push(countsContradiction);
const equalityContradiction=structuredClone(comparisonResult);equalityContradiction.package_metadata_equal=false;corruptComparisons.push(equalityContradiction);
const hashContradiction=structuredClone(comparisonResult);hashContradiction.rows[0].declared_content_hash_match=false;corruptComparisons.push(hashContradiction);
let repairReply=comparisonResult;
const repairController=comparisonUI.createController({fetcher:async()=>Response.json(repairReply)});
repairController.select(0,comparisonFile(comparisonOriginal));repairController.select(1,comparisonFile(comparisonOriginal));assert(await repairController.compare());const retainedRepairResult=repairController.model.result;
for(const malformed of corruptComparisons){assert.equal(comparisonUI.validResult(malformed,0,comparisonResult.left_package_id,comparisonResult.right_package_id),false);repairReply=malformed;assert.equal(await repairController.compare(),false);assert.equal(repairController.model.result,retainedRepairResult,'Malformed success must not replace retained evidence');}
assert.equal(comparisonUI.validResult(comparisonResult,0,[comparisonResult.left_package_id],comparisonResult.right_package_id),false);
repairController.dispose();
// Counts are global; partial-page counts may be smaller, never greater.
const partialComparison=structuredClone(changedComparison);partialComparison.page={offset:50,limit:50,total:61,next_offset:null};partialComparison.counts.equal_declared_metadata+=50;
assert(comparisonUI.validResult(partialComparison,50,comparisonResult.left_package_id,differentPackageId));
for(const full of [false,true]){
 const mismatch=structuredClone(full?changedComparison:partialComparison);mismatch.counts.equal_declared_metadata++;mismatch.counts.changed_declared_metadata--;mismatch.selected_metadata_equal=true;
 assert.equal(comparisonUI.validResult(mismatch,mismatch.page.offset,comparisonResult.left_package_id,differentPackageId),false,'Visible changed row cannot coexist with global zero changed rows');
}
// This mock supplies a backend-validated result for distinct package IDs; the
// client must check reply consistency without implementing package validation.
let countReply=distinctComparison;
const countController=comparisonUI.createController({fetcher:async()=>Response.json(countReply)});
countController.select(0,comparisonFile(comparisonOriginal));countController.select(1,comparisonFile(JSON.stringify({...packageGolden,package_id:differentPackageId})));
assert(await countController.compare());const retainedCounts=countController.model.result;
for(const full of [false,true]){
 countReply=structuredClone(full?changedComparison:partialComparison);countReply.counts.equal_declared_metadata++;countReply.counts.changed_declared_metadata--;countReply.selected_metadata_equal=true;
 assert.equal(await countController.compare(countReply.page.offset),false);assert.equal(countController.model.result,retainedCounts,'Page/count contradiction must preserve the previous page');
}
countController.dispose();
const ambiguityComparison=structuredClone(distinctComparison);
for(const index of [0,1]){const row=ambiguityComparison.rows[index];row.left=null;row.status='right_only';row.alignment=index===0?'ambiguous_cross_scope':'unmatched';row.cross_scope_candidates=index===0?1:0;row.declared_content_hash_match=null;}
Object.assign(ambiguityComparison.counts,{equal_declared_metadata:9,right_only:2,ambiguous_cross_scope:1});ambiguityComparison.selected_metadata_equal=false;
assert(comparisonUI.validResult(ambiguityComparison,0,comparisonResult.left_package_id,differentPackageId));
ambiguityComparison.counts.ambiguous_cross_scope=2;assert.equal(comparisonUI.validResult(ambiguityComparison,0,comparisonResult.left_package_id,differentPackageId),false,'Full-page ambiguity count must be exact');
const wrongHash=structuredClone(changedComparison);wrongHash.rows[0].differences[0]={field:'byte_size',left:{kind:'scalar',value:'0'},right:{kind:'scalar',value:'1'}};assert.equal(comparisonUI.validResult(wrongHash,0,comparisonResult.left_package_id,differentPackageId),false);
wrongHash.rows[0].declared_content_hash_match=false;assert(comparisonUI.validResult(wrongHash,0,comparisonResult.left_package_id,differentPackageId));
const fakeEqualScalars=structuredClone(changedComparison);fakeEqualScalars.rows[0].differences[0].right.value='javascript';assert.equal(comparisonUI.validResult(fakeEqualScalars,0,comparisonResult.left_package_id,differentPackageId),false);
// A file that settles after Cancel cannot advance to more reads or fetch.
for(const side of [0,1]){
 let finishFile,requests=0,leftReads=0,rightReads=0;
 const c=comparisonUI.createController({fetcher:async()=>{requests++;return Response.json(comparisonResult);}});
 c.select(0,{size:packageGoldenBytes.length,arrayBuffer:()=>{leftReads++;return side===0?new Promise(resolve=>{finishFile=resolve;}):Promise.resolve(packageGoldenBytes.buffer);}});
 c.select(1,{size:packageGoldenBytes.length,arrayBuffer:()=>{rightReads++;return side===1?new Promise(resolve=>{finishFile=resolve;}):Promise.resolve(packageGoldenBytes.buffer);}});
 const run=c.compare();while(!finishFile)await new Promise(resolve=>setTimeout(resolve,0));
 c.close();assert.equal(await run,false);assert.match(c.model.message,/closed/);finishFile(packageGoldenBytes.buffer);await new Promise(resolve=>setTimeout(resolve,0));
 assert.equal(requests,0);assert.equal(leftReads,1);assert.equal(rightReads,side===0?0:1);assert.equal(c.model.result,null);c.dispose();
}
// A previously disposed handle has no authority over a replacement mount.
let finishRemount;const remounted=comparisonUI.mount(comparisonHost,{fetcher:()=>new Promise(resolve=>{finishRemount=resolve;})});
remounted.controller.select(0,comparisonFile(comparisonOriginal));remounted.controller.select(1,comparisonFile(comparisonOriginal));const remountWork=remounted.controller.compare();while(!finishRemount)await new Promise(resolve=>setTimeout(resolve,0));
const mountedChildren=[...comparisonHost.children];comparisonMounted.dispose();assert.equal(comparisonHost.rebEvidenceComparison,remounted);assert.deepEqual(comparisonHost.children,mountedChildren);assert.equal(remounted.controller.model.busy,true);
finishRemount(Response.json(comparisonResult));assert(await remountWork);remounted.dispose();remounted.dispose();assert.equal(comparisonHost.children.length,0);
console.log('PASS comparison review repairs: strict string/unique IDs, package/hash/page/count consistency, rejected-success retention, stale dispose ownership, and no post-timeout file/fetch work');

export {comparisonChangedInput, comparisonChangedResult, comparisonFile, comparisonOriginal, comparisonResult, comparisonSource, comparisonUI, retainedTraffic, trafficSource, trafficUI};
