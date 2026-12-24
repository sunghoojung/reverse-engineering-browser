// Evidence package panel in the minimal DOM: explicit actions, exact download
// bytes, native fallback, clipboard, focus, eviction, selections and paging.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {root, TrafficFixtureNode} from './harness.mjs';
import {packageGolden, packageGoldenBytes, packageValid} from './evidence-package.mjs';
import {countTextSource} from '../count-text-source.mjs';

// Minimal DOM tests exercise the actual panel's event listeners and ownership.
// They are not rendered, pointer-hit-test, native WebKit or visual QA.
const packageSource = countTextSource + await readFile(join(root, 'apps/research-ui/evidence_package.js'), 'utf8');
const responses = await readFile(join(root, 'apps/research-ui/evidence_models_responses.js'), 'utf8');
const cutText = responses.slice(responses.indexOf('      const artifactCompletions = '), responses.indexOf('      function isArtifact('));
function packagePanelFixture(native = false) {
  let copyResolve, downloadBlob, downloads = 0, copies = 0;
  const packageDocument = {activeElement:null,body:null};
  class PackageNode extends TrafficFixtureNode {
    focus() {packageDocument.activeElement=this;}
    remove() {if(this.parentNode) {if(this.contains(packageDocument.activeElement)) packageDocument.activeElement=null;this.parentNode.children.splice(this.parentNode.children.indexOf(this),1);this.parentNode=null;}}
    replaceChildren(...nodes) {if(this.contains(packageDocument.activeElement)) packageDocument.activeElement=null;super.replaceChildren(...nodes);}
    async emit(type, fields = {}) {await Promise.all((this.listeners.get(type)??[]).map(callback=>callback({target:this,currentTarget:this,...fields})));}
    click() {if(this.tagName==='A') downloads++;return this.emit('click');}
  }
  packageDocument.createElement=tag=>new PackageNode(tag);
  packageDocument.body=new PackageNode('body'); packageDocument.documentElement=new PackageNode('html');
  if(native) packageDocument.documentElement.classList.add('native-shell');
  const names=['scope','candidates','selection','selected','notice','report','file','export','validate','cancel','download','copy','save-note','page','previous','next','clear','context'];
  const host=new PackageNode('section');
  const nodes=Object.fromEntries(names.map(name=>[name,new PackageNode(name==='scope'?'select':name==='file'?'input':'div')]));
  host.append(...Object.values(nodes)); packageDocument.body.append(host);
  host.querySelector=selector=>nodes[/^\[data-package-(.+)\]$/.exec(selector)?.[1]];
  packageDocument.querySelector=()=>host; nodes.scope.value='request'; nodes.scope.selectedOptions=[{textContent:'Selected request native events'}]; nodes.file.files=[];
  let context={requestId:'fixture',events:packageGolden.records.events.map(row=>({...row,...row.key})),artifacts:packageGolden.records.artifacts.map(row=>({...row,...row.key})),eventsLimited:false};
  context.requestEvents=context.events;
  let pending = null;
  const calls=[];
  const fetcher=async(url,options)=>{calls.push({url,options});if(pending) return new Promise(resolve=>pending.push({resolve,options}));return url.endsWith('/export')?new Response(packageGoldenBytes):Response.json(packageValid);};
  const create = runInNewContext(packageSource+cutText+';createEvidencePackagePanel', {document:packageDocument,location:{protocol:'http:'},fetch:fetcher,
    TextEncoder,TextDecoder,Uint8Array,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,Blob,
    URL:{createObjectURL:blob=>{downloadBlob=blob;return 'blob:synthetic';},revokeObjectURL(){}},
    navigator:{clipboard:{writeText:()=>{copies++;return new Promise(resolve=>{copyResolve=resolve;});}}}});
  const panel=create({getContext:()=>context}); panel.setVisible(true);
  return {panel,nodes,host,document:packageDocument,calls,get context(){return context;},set context(value){context=value;},
    defer(){pending=[];return pending;},resume(){pending=null;},resolveCopy(){copyResolve();},get copies(){return copies;},get downloads(){return downloads;},get blob(){return downloadBlob;}};
}
const panel = packagePanelFixture();
const choosePackageRow = async (fixture,index=0,checked=true) => {const input=fixture.nodes.candidates.querySelectorAll('input')[index];input.checked=checked;await input.emit('change');return input;};
for(let index=0;index<4;index++) await choosePackageRow(panel,index);
panel.nodes.scope.value='artifacts'; await panel.nodes.scope.emit('change');
for(let index=0;index<2;index++) await choosePackageRow(panel,index);
await panel.nodes.export.emit('click');
assert.equal(panel.panel.controller.model.status,'ready'); assert.equal(panel.downloads,0); assert.equal(panel.copies,0,'Validation must never copy automatically');
assert.match(panel.nodes.report.textContent,/Authenticity.*not established/); assert.match(panel.nodes.report.textContent,/Unknown historical facts/);
assert.match(panel.nodes.report.textContent,/markers.*overlap/i); assert.match(panel.nodes.report.textContent,/time 10 ns/);
assert.doesNotMatch(panel.nodes.report.textContent,/cut short/i);
const cutPanel=packagePanelFixture(), cutPackage=structuredClone(packageGolden); cutPackage.records.artifacts[0].completion='aborted';
const cutBytes=new TextEncoder().encode(JSON.stringify(cutPackage));
await cutPanel.panel.controller.validate({size:cutBytes.length,arrayBuffer:async()=>cutBytes.buffer});
assert.match(cutPanel.nodes.report.textContent,/Cut short: the answer broke off/,'A package says that a script in it is not whole');
await panel.nodes.download.emit('click'); assert.equal(panel.downloads,1); assert.deepEqual(new Uint8Array(await panel.blob.arrayBuffer()),packageGoldenBytes);
const staleCopy=panel.nodes.copy.emit('click'); assert.equal(panel.copies,1); await panel.nodes.clear.emit('click');
const clearedNotice=panel.nodes.notice.textContent;panel.resolveCopy();await staleCopy;assert.equal(panel.nodes.notice.textContent,clearedNotice);
// Repeated clipboard actions share the active explicit write, and leaving/reopening retires its notice.
await panel.panel.controller.validate({size:packageGoldenBytes.length,arrayBuffer:async()=>packageGoldenBytes.buffer});
const copy=panel.nodes.copy.emit('click');await panel.nodes.copy.emit('click');assert.equal(panel.copies,2);
panel.panel.setVisible(false);panel.panel.setVisible(true);const reopenedNotice=panel.nodes.notice.textContent;panel.resolveCopy();await copy;
assert.equal(panel.nodes.notice.textContent,reopenedNotice);
const nativePanel=packagePanelFixture(true);
await nativePanel.panel.controller.validate({size:packageGoldenBytes.length,arrayBuffer:async()=>packageGoldenBytes.buffer});
assert.equal(nativePanel.nodes.download.disabled,true);assert.match(nativePanel.nodes['save-note'].textContent,/Download is unavailable in the native app/);
await nativePanel.nodes.download.emit('click');assert.equal(nativePanel.downloads,0);assert.equal(nativePanel.nodes.copy.disabled,false);
const nativeCopy=nativePanel.nodes.copy.emit('click');nativePanel.resolveCopy();await nativeCopy;assert.match(nativePanel.nodes.notice.textContent,/copied/);
// The focused identity and scroll survive an artifact-only catalog refresh.
panel.nodes.scope.value='artifacts';await panel.nodes.scope.emit('change');
const focused=await choosePackageRow(panel,0);focused.focus();panel.nodes.candidates.scrollTop=42;
panel.context={...panel.context,artifacts:[...panel.context.artifacts,{...panel.context.artifacts[0],artifact_id:'10'}]};panel.panel.sync();
assert.equal(panel.document.activeElement.dataset.packageKey,focused.dataset.packageKey);assert.equal(panel.nodes.candidates.scrollTop,42);
const selectedDisclosure=panel.nodes.selected.children[0];selectedDisclosure.open=true;panel.panel.sync();assert.equal(panel.nodes.selected.children[0],selectedDisclosure);
panel.context={...panel.context,artifacts:[]};panel.panel.sync();assert.equal(panel.nodes.candidates.children.length,0);
assert.equal(panel.document.activeElement,panel.nodes.candidates);assert.match(panel.nodes.selected.textContent,/session 7 \/ artifact 9/,'Eviction keeps exact selection visible');
// Late export and validation cannot win after Escape, another request, or leaving the screen.
panel.nodes.scope.value='request';await panel.nodes.scope.emit('change');await choosePackageRow(panel,0);
let pending=panel.defer();const escaped=panel.nodes.export.emit('click');assert.equal(pending.length,1);assert.equal(panel.document.activeElement,panel.nodes.cancel);
await panel.host.emit('keydown',{key:'Escape',preventDefault(){},stopPropagation(){}});assert.equal(pending[0].options.signal.aborted,true);
pending[0].resolve(new Response(packageGoldenBytes));await escaped;assert.equal(panel.panel.controller.model.status,'cancelled');
const switched=panel.nodes.export.emit('click');assert.equal(pending.length,2);panel.context={...panel.context,requestId:'other'};panel.panel.sync();
pending[1].resolve(new Response(packageGoldenBytes));await switched;assert.equal(panel.panel.controller.model.bytes,null);assert.equal(panel.nodes.selection.textContent,'0 events · 0 artifacts selected');
await choosePackageRow(panel,0);const leaving=panel.nodes.export.emit('click');panel.panel.setVisible(false);pending[2].resolve(new Response(packageGoldenBytes));await leaving;
assert.equal(panel.panel.controller.model.bytes,null);panel.panel.setVisible(true);panel.resume();
// Retained events list the stored range the investigation view shows.
panel.nodes.scope.value='retained';await panel.nodes.scope.emit('change');
const olderRange=Array.from({length:3},(_,index)=>({...packageGolden.records.events[0],session_id:'7',process_id:42,sequence_number:String(index+9001)}));
panel.panel.setRange(olderRange);assert.equal(panel.nodes.candidates.children.length,3);assert.match(panel.nodes.candidates.textContent,/event 9001/);
assert.match(panel.nodes.context.textContent,/^3 selectable keys in this view\. The stored range the investigation view shows\.$/);
panel.panel.setRange(null);assert.doesNotMatch(panel.nodes.candidates.textContent,/event 9001/);
// Every artifact of the catalog is a candidate, not only its first 500.
panel.context={...panel.context,artifacts:Array.from({length:520},(_,index)=>({...packageGolden.records.artifacts[0],session_id:'7',artifact_id:String(index+1)}))};
panel.nodes.scope.value='artifacts';await panel.nodes.scope.emit('change');
for(let page=0;page<10;page++) await panel.nodes.next.emit('click');
assert.equal(panel.nodes.page.textContent,'501–520 of 520');assert.match(panel.nodes.candidates.textContent,/artifact 520 /);
// Candidate mounting is bounded to a page, paging never selects new rows, and a selection holds any number of identities across pages.
panel.context={...panel.context,artifacts:Array.from({length:65},(_,index)=>({...packageGolden.records.artifacts[0],session_id:'7',artifact_id:String(index+1)}))};
panel.nodes.scope.value='artifacts';await panel.nodes.scope.emit('change');assert.equal(panel.nodes.candidates.children.length,50);
await panel.nodes.clear.emit('click');for(let index=0;index<50;index++) await choosePackageRow(panel,index);
await panel.nodes.next.emit('click');assert.equal(panel.nodes.candidates.children.length,15);for(let index=0;index<15;index++) await choosePackageRow(panel,index);
assert.equal(panel.nodes.selection.textContent,'0 events · 65 artifacts selected');assert.equal(panel.nodes.candidates.querySelectorAll('input')[14].checked,true);assert.doesNotMatch(panel.nodes.notice.textContent,/limit/i);
assert.equal(panel.nodes.selected.children[0].querySelectorAll('li').length,50);
await panel.nodes.clear.emit('click');
panel.context={...panel.context,requestEvents:Array.from({length:1025},(_,index)=>({...packageGolden.records.events[0],session_id:'7',process_id:42,sequence_number:String(index+1)}))};
panel.nodes.scope.value='request';await panel.nodes.scope.emit('change');
for(let page=0;page<21;page++) {
  assert(panel.nodes.candidates.children.length<=50);
  for(let index=0;index<panel.nodes.candidates.children.length;index++) await choosePackageRow(panel,index);
  if(page<20) await panel.nodes.next.emit('click');
}
assert.equal(panel.nodes.selection.textContent,'1025 events · 0 artifacts selected');assert.equal(panel.nodes.candidates.querySelectorAll('input')[24].checked,true);
console.log('PASS package panel explicit actions, exact download bytes, native fallback, clipboard ownership, keyed refresh focus, eviction, every artifact and the range in view, selections of any size, paging, Escape/navigation and stale selection (DOM fixture; not rendered QA)');

export {packageSource};
