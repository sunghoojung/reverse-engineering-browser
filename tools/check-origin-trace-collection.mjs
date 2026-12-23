import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';


export function collectionFixtureDocument() {
  return {contract_version:1,document_kind:'api-collection',generation:3,updated_at_ms:1000,
    folders:[{id:1,name:'API Collection',parent_id:null,variables:[]},{id:2,name:'API checks',parent_id:1,variables:[{name:'host',value:'fixture.invalid'}]},{id:3,name:'Regression',parent_id:1,variables:[]}],
    requests:[1,2].map(id=>({id,folder_id:2,name:id===1?'List catalog':'Submit sample',url:`https://{{host}}/catalog/${id}`,method:id===1?'GET':'POST',headers:[{name:'accept',value:'application/json'}],body:id===1?'':'{"name":"sample"}',timeout_ms:15000,variables:[],created_at_ms:1000,updated_at_ms:1000})),
    limits:{}};
}

// Exercise real Collection controller functions without claiming rendered acceptance.
export async function checkCollectionController(root, fixtureOnly = false) {
  const app = await readResearchUiApp(root);
  const models = evidenceModelsSource(root);
  const experimentContext = '';
  const section = app.slice(app.indexOf('      function collectionFolder('),app.indexOf('      const analystExactKeys'));
  const document = {activeElement:null};
  class Node {
    constructor(tag='div') {this.tagName=tag;this.dataset={};this.attributes=new Map();this.children=[];this.listeners=new Map();this.style={setProperty(){}};this.value='';this.scrollTop=0;this._text='';}
    set textContent(value){this._text=String(value);this.children=[];}
    get textContent(){return this._text+this.children.map(node=>node.textContent).join('');}
    setAttribute(key,value){this.attributes.set(key,String(value));}
    getAttribute(key){return this.attributes.get(key);}
    append(...nodes){this.children.push(...nodes);nodes.forEach(node=>node.parentElement=this);}
    replaceChildren(...nodes){this.children=[];this._text='';this.append(...nodes);}
    addEventListener(key,fn){this.listeners.set(key,fn);}
    contains(node){return node===this||this.children.some(child=>child.contains(node));}
    matches(selector){if(selector.startsWith('.'))return this.className===selector.slice(1);const data=selector.match(/^\[data-([\w-]+)="([^"]+)"\]$/);if(data)return this.dataset[data[1].replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]===data[2];return selector.split(', ').includes(this.tagName);}
    querySelectorAll(selector){return this.children.flatMap(node=>[...(node.matches(selector)?[node]:[]),...node.querySelectorAll(selector)]);}
    querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
    focus(){document.activeElement=this;}
    click(){this.listeners.get('click')?.({currentTarget:this});}
  }
  document.createElement=tag=>new Node(tag);
  document.querySelectorAll=()=>[];
  const elements=Object.fromEntries([...new Set([...section.matchAll(/elements\.(collection\w+)/g)].map(match=>match[1]))].map(name=>[name,new Node()]));
  for(const suffix of ['Name','Folder','Url','Method','Timeout','Headers','Body','Variables']){const node=elements[`collectionRequest${suffix}`];node.tagName=['Body','Variables','Headers'].includes(suffix)?'textarea':suffix==='Folder'?'select':'input';elements.collectionRequestForm.append(node);}
  elements.collectionFolderForm=new Node();
  for(const suffix of ['Name','Parent','Variables']){const node=elements[`collectionFolder${suffix}`];node.tagName=suffix==='Variables'?'textarea':suffix==='Parent'?'select':'input';elements.collectionFolderForm.append(node);}
  const state={apiCollection:collectionFixtureDocument(),apiCollectionLoaded:true,apiCollectionVersion:0,apiCollectionStatus:'ready',apiCollectionMessage:'Loaded',apiCollectionNoticeRevision:0,apiCollectionEtag:null,collectionSelectedFolderId:2,collectionSelectedRequestId:1,collectionExpandedFolderIds:new Set([1,2]),collectionRequestDraftId:null,collectionDraftDirty:false,collectionFolderDraftId:null,collectionFolderDirty:false,collectionSelectedHistoryId:null,collectionResponseTab:'body',collectionSelectionVersion:0,collectionHistorySelectionVersion:0,collectionRunOwners:new Map(),collectionPendingSubmission:null,collectionPendingRunSelection:null,apiCollectionNeedsReload:false,
    debuggerSession:{state:'running',target:{id:'target-1'},request_interception:{experiment_id:1,state:'ready',isolated:true,target_id:'target-1'},repeater:{state:'ready',history:[]}}};
  const pending=[];const actions=[];const deadlines=[];
  let actionHandler=async request=>{actions.push(request);return {};};
  const textElement=(tag,className,text)=>{const node=new Node(tag);node.className=className;node.textContent=text;return node;};
  const context={state,elements,document,TextEncoder,TextDecoder,URL,Set,Map,AbortController,setTimeout:(callback,delay)=>{deadlines.push(delay);return setTimeout(callback,delay);},clearTimeout,location:{protocol:'http:'},requestAnimationFrame:fn=>fn(),
    isPlainObject:value=>value!==null&&typeof value==='object'&&!Array.isArray(value),utf8ByteLength:value=>Buffer.byteLength(value),parseExperimentHeaders:value=>value.trim()?JSON.parse(value):{},repeaterHeaderObject:headers=>Object.fromEntries(headers.map(header=>[header.name,header.value])),
    textElement,emptyListboxOption:(_,text)=>textElement('div','',text),experimentFact:(label,value)=>textElement('div','',label+value),
    requestInterception:()=>state.debuggerSession.request_interception,repeaterState:()=>state.debuggerSession.repeater,
    currentExperimentReceipt:response=>response,runExperimentAction:request=>actionHandler(request),fetch:(url,options)=>new Promise((resolve,reject)=>{pending.push({url,options,resolve});options.signal?.addEventListener('abort',()=>reject(new Error('Aborted')),{once:true});})};
  const ui=runInNewContext(models+'\n'+experimentContext+'\n'+section+'\n;({renderApiCollection,selectCollectionFolder,selectCollectionRequest,saveCollectionRequest,saveCollectionFolder,refreshApiCollection,createCollectionRequest,deleteCollectionRequest,moveCollectionTreeSelection,collectionNextRequestId,isApiCollection,createCollectionFolder,duplicateCollectionRequest,deleteCollectionFolder})',context);
  if (fixtureOnly) return {ui,state,elements,pending,actions,document,context,setActionHandler:handler=>actionHandler=handler};
  assert(ui.isApiCollection(state.apiCollection));
  assert.equal(ui.collectionNextRequestId(),3);
  ui.renderApiCollection();
  elements.collectionRequestBody.value='{"unfinished":';elements.collectionRequestFolder.value='3';state.collectionDraftDirty=true;
  assert.equal(ui.selectCollectionRequest(1),true);assert.equal(elements.collectionRequestBody.value,'{"unfinished":');
  assert.equal(ui.selectCollectionRequest(2),false);assert.equal(state.collectionSelectedRequestId,1);
  ui.renderApiCollection();assert.equal(elements.collectionRequestFolder.value,'3','Refresh must retain the draft folder move');
  const draftFolders=state.apiCollection.folders;state.apiCollection.folders=draftFolders.filter(folder=>folder.id!==3);ui.renderApiCollection();assert.equal(elements.collectionRequestFolder.value,'3');assert.match(elements.collectionRequestFolder.textContent,/Unavailable folder #3/);state.apiCollection.folders=draftFolders;
  await ui.createCollectionRequest();await ui.deleteCollectionRequest();assert.equal(pending.length,0,'Unsaved navigation and mutations must not save or send');
  elements.collectionFolderParent.value='3';state.collectionFolderDirty=true;ui.renderApiCollection();assert.equal(elements.collectionFolderParent.value,'3');
  state.collectionFolderDirty=false;state.collectionDraftDirty=false;ui.renderApiCollection();
  const selected=elements.collectionTree.querySelector('[data-request-id="1"]');selected.focus();elements.collectionTree.scrollTop=40;ui.renderApiCollection();
  assert.equal(document.activeElement.dataset.requestId,'1');assert.equal(elements.collectionTree.scrollTop,40);
  ui.moveCollectionTreeSelection({key:'ArrowDown',currentTarget:document.activeElement,preventDefault(){}});assert.equal(state.collectionSelectedRequestId,2);assert.equal(document.activeElement.dataset.requestId,'2');
  ui.selectCollectionRequest(1);elements.collectionRequestBody.value='draft survives';state.collectionDraftDirty=true;
  const failed=ui.saveCollectionRequest();assert.equal(pending.length,1);pending.shift().resolve(Response.json({error:'Synthetic disk failure'},{status:503}));assert.equal(await failed,false);assert(state.collectionDraftDirty);assert.equal(elements.collectionRequestBody.value,'draft survives');
  assert.equal(state.apiCollectionMessage,'Not saved: Synthetic disk failure. The saved collection is unchanged and your edits are kept.','The store answered that it did not save');
  // Only an answer that never came, or one that says so itself, is unconfirmed.
  for(const answer of [Promise.reject(new TypeError('Connection lost')),Response.json({error:'Published, but not synchronized',code:'command_outcome_unknown'},{status:500})]){
    const unknown=ui.saveCollectionRequest();pending.shift().resolve(answer);assert.equal(await unknown,false);assert.match(state.apiCollectionMessage,/^Save could not be confirmed: .+ Your edits are kept\./);
    assert.equal(elements.collectionRetry.hidden,false,'An unconfirmed save offers the reload it asks for');assert.equal(elements.collectionRequestBody.value,'draft survives');
  }
  // A refusal is decided before anything is written, so it says so and asks
  // for no reload. The loaded collection stays the saved one.
  state.apiCollectionEtag='"api-collection-3"';
  for(const [status,error] of [[400,'Request header is a framing header, invalid, or duplicated.'],[413,'Synthetic size refusal']]){
    const refused=ui.saveCollectionRequest();pending.shift().resolve(Response.json({error},{status}));assert.equal(await refused,false);
    assert.equal(state.apiCollectionMessage,`Not saved: ${error.replace(/\.$/,'')}. The saved collection is unchanged and your edits are kept.`);
    assert.equal(state.apiCollectionStatus,'error');assert(state.collectionDraftDirty);assert.equal(elements.collectionRequestBody.value,'draft survives');
    assert.equal(elements.collectionRetry.hidden,true,'Nothing to load again after a refusal');assert.equal(state.apiCollectionEtag,'"api-collection-3"');
  }
  const unreadable=ui.saveCollectionRequest();pending.shift().resolve(new Response('<html>',{status:400}));assert.equal(await unreadable,false);
  assert.match(state.apiCollectionMessage,/^Save could not be confirmed/,'An answer that is not a refusal document stays unconfirmed');
  const conflict=ui.saveCollectionRequest();pending.shift().resolve(Response.json({error:'Generation conflict'},{status:409}));await new Promise(resolve=>setTimeout(resolve,0));
  // The conflict reload belongs to the save: returning to the screen re-renders
  // with Save still disabled, and a second save is refused rather than run.
  assert.equal(state.apiCollectionSaving,true,'A conflicting save holds its state through the reload');ui.renderApiCollection();assert.equal(elements.collectionSaveRequest.disabled,true);
  assert.equal(await ui.saveCollectionRequest(),false);assert.equal(await ui.refreshApiCollection(true),false);assert.equal(pending.length,1,'Only the conflict reload is in flight');
  const latest=collectionFixtureDocument();latest.generation=4;latest.requests[0].name='New server name';pending.shift().resolve(Response.json(latest));assert.equal(await conflict,false);assert.equal(state.apiCollection.generation,4);assert.equal(state.apiCollectionSaving,false);assert.equal(state.apiCollectionStatus,'conflict');assert.match(state.apiCollectionMessage,/Generation conflict/);assert(state.collectionDraftDirty);assert.equal(elements.collectionRequestBody.value,'draft survives');
  const removed=ui.refreshApiCollection(true);const without=structuredClone(latest);without.generation=5;without.requests.shift();pending.shift().resolve(Response.json(without));assert.equal(await removed,false);assert.equal(state.apiCollection.requests.length,2);assert.match(state.apiCollectionMessage,/removed or replaced in another window/);
  assert.equal(await ui.saveCollectionRequest(),false);assert.equal(pending.length,0,'A known-stale owner cannot be written');
  state.collectionDraftDirty=false;const reload=ui.refreshApiCollection(true);pending.shift().resolve(Response.json(latest));assert.equal(await reload,true);
  elements.collectionRequestBody.value='draft survives';state.collectionDraftDirty=true;
  // A slow save or load has no client deadline: it waits for its answer.
  const slowSave=ui.saveCollectionRequest();const slowSaveRequest=pending.shift();await new Promise(resolve=>setTimeout(resolve,20));
  assert.equal(state.apiCollectionSaving,true);assert.match(state.apiCollectionMessage,/Saving/);
  slowSaveRequest.resolve(Response.json({error:'Synthetic disk failure'},{status:503}));assert.equal(await slowSave,false);
  assert.equal(state.apiCollectionSaving,false);assert(state.collectionDraftDirty);assert.match(state.apiCollectionMessage,/Synthetic disk failure/);
  const slowLoad=ui.refreshApiCollection(true);const slowLoadRequest=pending.shift();await new Promise(resolve=>setTimeout(resolve,20));
  assert.equal(state.apiCollectionRefreshing,true);slowLoadRequest.resolve(Response.json({error:'Unavailable'},{status:503}));
  assert.equal(await slowLoad,false);assert.equal(state.apiCollectionRefreshing,false);assert.equal(elements.collectionRequestBody.value,'draft survives');
  assert.deepEqual(deadlines.filter(delay=>delay>=1000),[],'Collection loads and saves set no client deadline');
  // An older load may not replace a newer explicit save or clear its status.
  state.collectionDraftDirty=false;ui.renderApiCollection();const load=ui.refreshApiCollection(true);const stale=pending.shift();
  elements.collectionRequestName.value='Saved after load';state.collectionDraftDirty=true;const save=ui.saveCollectionRequest();const replacement=pending.shift();const savedDoc=structuredClone(state.apiCollection);savedDoc.generation=5;savedDoc.requests[0].name='Saved after load';replacement.resolve(Response.json(savedDoc));assert.equal(await save,true);stale.resolve(Response.json(latest));assert.equal(await load,false);assert.equal(state.apiCollection.generation,5);assert.equal(elements.collectionRequestName.value,'Saved after load');
  // After a save the page asks with the tag the store sent, not one it made up.
  const tag='"api-collection-6-0123456789abcdef"';elements.collectionRequestName.value='Tagged';state.collectionDraftDirty=true;const tagged=ui.saveCollectionRequest();
  pending.shift().resolve(Response.json({...structuredClone(savedDoc),generation:6},{headers:{ETag:tag}}));assert.equal(await tagged,true);
  const unchanged=ui.refreshApiCollection(),conditional=pending.shift();assert.equal(conditional.options.headers['If-None-Match'],tag);conditional.resolve(new Response(null,{status:304}));assert.equal(await unchanged,true);
  // A collection has no count, size or depth limit, and one written under the
  // old limits still reads. Credential headers are kept as written.
  const legacy=collectionFixtureDocument();legacy.limits={folders:32,requests:128,folder_depth:4,variables_per_scope:32,variable_bytes_per_scope:32768,request_body_bytes:65536,document_bytes:2097152};
  assert(ui.isApiCollection(legacy),'A document written under the old limits still reads');
  const large=collectionFixtureDocument();large.generation=9;
  for(let id=4;id<=203;id++)large.folders.push({id,name:`Level ${id}`,parent_id:id-1,variables:[]});
  large.folders[1].variables=Array.from({length:600},(_,index)=>({name:`v${String(index).padStart(4,'0')}`,value:'x'.repeat(100)}));
  const body='b'.repeat(3*1024*1024);
  for(let id=3;id<=1500;id++)large.requests.push({...large.requests[1],id,folder_id:id%200+4,name:`Request ${id}`,url:`https://{{host}}/${'q'.repeat(9000)}`,
    headers:[{name:'Authorization',value:'Bearer '+'t'.repeat(70*1024)},{name:'Cookie',value:'session=abc'},...Array.from({length:70},(_,index)=>({name:`x-h${index}`,value:'v'}))],body:id===3?body:'{}'});
  assert(ui.isApiCollection(large),'Any number, size and depth of folders, requests, headers and variables reads');
  const cyclic=structuredClone(large);cyclic.folders[3].parent_id=203;assert(!ui.isApiCollection(cyclic),'A folder cycle is refused');
  const orphan=structuredClone(large);orphan.folders[3].parent_id=9999;assert(!ui.isApiCollection(orphan),'A missing parent is refused');
  const framing=structuredClone(large);framing.requests[2].headers.push({name:'Content-Length',value:'1'});assert(!ui.isApiCollection(framing),'A framing header is refused');
  state.collectionDraftDirty=false;state.collectionFolderDirty=false;
  const largeLoad=ui.refreshApiCollection(true);pending.shift().resolve(Response.json(large));assert.equal(await largeLoad,true);
  assert.equal(state.apiCollection.requests.length,1500);assert.equal(state.apiCollection.requests.find(request=>request.id===3).body.length,body.length);
  assert.equal(ui.selectCollectionRequest(3),true);assert.equal(elements.collectionRequestBody.value.length,body.length);
  const largeSave=ui.saveCollectionRequest();const largeRequest=pending.shift();const sent=JSON.parse(largeRequest.options.body);
  assert.equal(sent.requests.length,1500);assert.equal(sent.requests.find(request=>request.id===3).body.length,body.length);
  assert.equal(sent.requests.find(request=>request.id===3).headers[0].value.length,7+70*1024);
  const savedLarge=structuredClone(large);savedLarge.generation=10;largeRequest.resolve(Response.json(savedLarge));assert.equal(await largeSave,true);
  // The screen adds to such a collection like to any other: the empty state's
  // button and the toolbar's are one action, and nothing counts toward a limit.
  assert.equal(elements.collectionCount.textContent,'1,500');
  const editor=app.indexOf('      for (const button of [elements.collectionNewRequest, elements.collectionEmptyNewRequest]) {'),editorEnd=app.indexOf('      elements.collectionFolderForm.addEventListener',editor);
  assert(editor>=0&&editorEnd>editor);runInNewContext(app.slice(editor,editorEnd),Object.assign(context,{createCollectionRequest:ui.createCollectionRequest}));
  assert.equal(ui.selectCollectionFolder(203),true,'A folder 200 levels deep');
  for(const name of ['collectionNewRequest','collectionEmptyNewRequest','collectionNewFolder','collectionDuplicateRequest'])assert.notEqual(elements[name].disabled,true,name);
  for(const name of ['collectionNewRequest','collectionEmptyNewRequest']){
    elements[name].click();const post=pending.shift(),next=JSON.parse(post.options.body);
    assert.equal(next.requests.length,state.apiCollection.requests.length+1,name);assert.equal(next.requests.at(-1).folder_id,203);
    for(const button of ['collectionNewRequest','collectionEmptyNewRequest'])assert.equal(elements[button].disabled,true,'Both wait for the save');
    post.resolve(Response.json({...structuredClone(state.apiCollection),generation:state.apiCollection.generation+1,
      requests:next.requests.map(request=>({...request,created_at_ms:1000,updated_at_ms:1000}))}));
    await new Promise(resolve=>setTimeout(resolve,0));assert.equal(state.collectionSelectedRequestId,next.requests.at(-1).id);
  }
  assert.equal(elements.collectionCount.textContent,'1,502');
  assert.equal(ui.selectCollectionFolder(203),true);elements.collectionNewFolderName.value='One deeper';
  const deeper=ui.createCollectionFolder();const deeperPost=JSON.parse(pending.shift().options.body);
  assert.equal(deeperPost.folders.at(-1).parent_id,203);assert.equal(deeperPost.folders.length,state.apiCollection.folders.length+1);
  assert.equal(actions.length,0,'Collection authoring never invokes browser actions');void deeper;
  console.log('PASS native-only Collection CRUD: drafts, folders, focus, failed/refused/conflicting/removed saves, stale loads, no deadline, old limits, a collection of any size and adding to it from either button; no browser execution');
}
