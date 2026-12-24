// Evidence workspace: proxy observation outcomes, the observation model,
// production reconciliation, ranges, review regressions, the mounted
// comparison host, page lifecycle handlers and the shared Evidence return.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {appSection, root, TrafficFixtureNode} from './harness.mjs';
import {packageGoldenBytes} from './evidence-package.mjs';
import {packageSource} from './package-panel.mjs';
import {comparisonFile, comparisonOriginal, comparisonResult, comparisonSource} from './traffic-table-comparison.mjs';
import {evidenceModelsSource} from '../evidence-models-source.mjs';
import {readResearchUiApp} from '../research-ui-app.mjs';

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
const observationCode = (await readFile(join(root,'apps/research-ui/evidence_chips.js'),'utf8')) + '\n' + evidenceModelsSource(root) + '\n' + packageSource + '\n' +
  (await readFile(join(root,'apps/research-ui/evidence_observations.js'),'utf8')) + '\n' + (await readFile(join(root,'apps/research-ui/evidence_records.js'),'utf8'));
const observationUI = runInNewContext(observationCode + ';({evidenceObservationModel,evidenceRequestKey,evidenceArtifactReference,evidenceLinkedCounts,isBrokerResponse,isArtifactResponse})', {TextDecoder, Uint8Array});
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
const notFollowed = observationEvent(111, 'network', 'request_failed', 'failed; redirect_not_followed', {request_id:'20', error_code:-3});
assert.equal(nativeNetworkProjection.evidenceObservationLabel(notFollowed, nativeNetworkProjection.evidencePayload(notFollowed)), 'Redirect not followed');
assert.equal(nativeNetworkProjection.evidenceObservationOutcome(notFollowed), 'Nothing asked for where the last redirect went · error -3');
const storedAs = detail => nativeNetworkProjection.evidenceObservationOutcome(observationEvent(110, 'artifact', 'artifact_captured', detail));
assert.equal(storedAs('accepted'), 'Receiver acknowledgment recorded');
assert.match(storedAs('completion_unobserved'), /reported no end, so the text may be cut short/);
assert.match(storedAs('aborted'), /answer broke off, so the text may be cut short/);
assert.match(storedAs('cancelled'), /load was stopped, so the text may be cut short/);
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
  const create=runInNewContext(observationCode+'\n'+comparisonSource+';createEvidenceWorkspace',{document,Node:ObservationNode,TextEncoder,TextDecoder,Uint8Array,AbortController,AbortSignal,URLSearchParams,setTimeout,clearTimeout,setInterval,clearInterval,requestAnimationFrame:callback=>setTimeout(callback,0),fetch:(...args)=>comparisonFetch(...args),location:{protocol:options.protocol||'http:'},window:{matchMedia:()=>({matches:narrow})}});
  const panel=create({getContext:()=>context,packagePanel:{sync(){},setVisible(value){packageVisible=value;if(!value)packageCancels++;},setRange(events){packageRanges.push(events&&events.map(event=>event.sequence_number));}},onTrace(){},onRequest(){},onSource(){sourceCalls++;return true;},canOpenSource:()=>true,
    ...(options.rangeFetch?{fetcher:(...args)=>options.rangeFetch(...args)}:{})});
  panel.setVisible(true);
  return {panel,nodes,tabs,document,get context(){return context;},set context(value){context=value;},get packageVisible(){return packageVisible;},get packageCancels(){return packageCancels;},get sourceCalls(){return sourceCalls;},packageRanges};
}
const observations=observationPanelFixture();
const observationRows=()=>observations.nodes['evidence-rows'].querySelectorAll('[data-evidence-key]');
assert.equal(observationRows().length,7);
assert.equal(observations.nodes['evidence-coverage-summary'].textContent,'1 missing parent · coverage unknown');
assert.match(observations.nodes['evidence-gap-details'].textContent,/1 missing or ambiguous parent reference in view/);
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
  // So do the parents those records name, which the newest window still holds.
  assert.deepEqual(rows().filter(key=>['7:42:101','7:42:102'].includes(key)),['7:42:101','7:42:102']);
  assert.equal(nodes['evidence-count'].textContent,'6 observations in view');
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
// The stored window compares packages like a live page; only a page opened from a file has no backend for it.
const storedComparison=observationPanelFixture(false,{protocol:'reb:'});storedComparison.nodes['evidence-package-toggle'].click();storedComparison.nodes['evidence-compare-toggle'].click();assert(storedComparison.nodes['evidence-comparison-panel'].rebEvidenceComparison);assert.equal(storedComparison.nodes['evidence-comparison-unavailable'].hidden,true);storedComparison.panel.disposeComparison();
const fileComparison=observationPanelFixture(false,{protocol:'file:',fetcher:()=>{throw new Error('A page with no backend must not dispatch');}});fileComparison.nodes['evidence-package-toggle'].click();fileComparison.nodes['evidence-compare-toggle'].click();assert.equal(fileComparison.nodes['evidence-comparison-panel'].rebEvidenceComparison,undefined);assert.match(fileComparison.nodes['evidence-comparison-unavailable'].textContent,/needs a backend/);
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
const comparisonLifecycleApp=await readResearchUiApp(root);
const comparisonLifecycleSource=comparisonLifecycleApp.slice(comparisonLifecycleApp.indexOf('      // Ordinary refresh/navigation keeps file drafts'),comparisonLifecycleApp.indexOf('      // Response and Preview tabs'));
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
  // The history bar's Back leaves Evidence; returning to that saved
  // Evidence stop must use Forward, not a second Back on an empty back stack.
  const trafficRoot={id:'screen-traffic',dataset:{},contains:()=>false,querySelectorAll:()=>[],querySelector:()=>null};
  const sourceRoot={...trafficRoot,id:'screen-sources'},originalQuery=document.querySelector;
  document.querySelector=selector=>selector==='#screen-traffic'?trafficRoot:selector==='#screen-sources'?sourceRoot:selector==='#console-experiment-traffic'?{dataset:{}}:originalQuery(selector);
  sandbox.fieldSets={body:[]};sandbox.renderInspector=()=>{};state.fieldTab='body';
  let historyState;
  const history=nav.history({snapshot:nav.snapshot,restore:nav.restore,changed:value=>{historyState=value;}});
  const flush=async()=>{await Promise.resolve();for(const callback of raf.splice(0))callback();};
  screen='traffic';fixture.panel.setVisible(false);history.record();
  screen='evidence';fixture.panel.setVisible(true);history.record();
  screen='sources';fixture.panel.setVisible(false);assert(history.back());await flush();
  assert.equal(screen,'evidence');assert.equal(historyState.back.screen,'traffic');
  fixture.panel.showPackages(true);fixture.panel.showComparison(true);release=null;
  const leaving=handle.controller.compare();while(!release)await new Promise(resolve=>setTimeout(resolve,0));
  const ownedFiles=[...handle.controller.model.files],beforeLeave=requests;
  owner.activeElement=back;assert(history.back());await flush();
  assert.equal(await leaving,false);assert.equal(screen,'traffic');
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
  assert.equal(owner.activeElement,back,'Leaving by the bar keeps the guarded shared fallback focus on return');
  assert.equal(nodes['evidence-rows'].scrollTop,55);assert.equal(nodes['evidence-inspector'].scrollTop,81);
  fixture.panel.showComparison(true);assert.equal(owner.activeElement,nodes['evidence-comparison-panel'].querySelector('[data-comparison-side="0"]'));assert.equal(requests,beforeLeave);
  fixture.panel.disposeComparison();
}
console.log('PASS final linked Evidence comparison: actual shared snapshot/restore preserves newer filters, selected record, stable entry focus, independent scroll and file drafts, while cancelling late service/file work without replay or history payloads');

export {observationEvent, observationFixtureContext, observationPanelFixture, observationSourceBytes, observationUI};
