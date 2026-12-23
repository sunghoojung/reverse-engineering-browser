import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {notebookModels} from './check-investigation-notebook.mjs';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';
import {countTextSource} from './count-text-source.mjs';

const copy = value => JSON.parse(JSON.stringify(value));
export function analystFixtureLibrary(empty) {
  return {...copy(empty()), generation: 1, updated_at_ms: 1000,
    folders: [{id:1,name:'Analyst Workspace',parent_id:null},{id:2,name:'Synthetic notes',parent_id:1},{id:3,name:'Another folder',parent_id:1}],
    files: [1,2].map(id => ({id,folder_id:2,name:`Note ${id}`,kind:'scratchpad',language:'text',content:`Saved note ${id}`,
      content_bytes:12,created_at_ms:1000,updated_at_ms:1000}))};
}
function replaced(library, request) {
  const unchanged = JSON.stringify(library.folders) === JSON.stringify(request.folders) &&
    library.files.length === request.files.length && request.files.every(file => {
      const old = library.files.find(item => item.id === file.id);
      return old && Object.keys(file).every(key => old[key] === file[key]);
    });
  if (unchanged) return copy(library);
  return {...copy(library),generation:library.generation+1,updated_at_ms:library.updated_at_ms+1,folders:copy(request.folders),
    files:request.files.map(file=>({...copy(file),content_bytes:Buffer.byteLength(file.content),
      created_at_ms:library.files.find(old=>old.id===file.id)?.created_at_ms??library.updated_at_ms+1,updated_at_ms:library.updated_at_ms+1}))};
}
async function controllerFixture(root) {
  const app=await readResearchUiApp(root);
  const {empty}=await notebookModels(root);
  const document={activeElement:null};
  class Node {
    constructor(tag='div'){this.tagName=tag;this.dataset={};this.attributes=new Map();this.children=[];this.listeners=new Map();this.style={setProperty(){}};this.value='';this.scrollTop=0;this._text='';}
    set textContent(value){this._text=String(value);this.children=[];}
    get textContent(){return this._text+this.children.map(node=>node.textContent).join('');}
    setAttribute(key,value){this.attributes.set(key,String(value));}
    getAttribute(key){return this.attributes.get(key);}
    append(...nodes){this.children.push(...nodes);nodes.forEach(node=>node.parentElement=this);}
    replaceChildren(...nodes){this.children=[];this._text='';this.append(...nodes);}
    addEventListener(key,fn){this.listeners.set(key,fn);}
    contains(node){return node===this||this.children.some(child=>child.contains(node));}
    matches(selector){if(selector.startsWith('.'))return String(this.className??'').split(' ').includes(selector.slice(1));const data=selector.match(/^\[data-([\w-]+)="([^"]+)"\]$/);if(data)return this.dataset[data[1].replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]===data[2];return selector.split(', ').includes(this.tagName);}
    querySelectorAll(selector){return this.children.flatMap(node=>[...(node.matches(selector)?[node]:[]),...node.querySelectorAll(selector)]);}
    querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
    focus(){document.activeElement=this;}
    select(){}
    click(){return this.listeners.get('click')?.({currentTarget:this});}
  }
  document.createElement=tag=>new Node(tag);
  const section=app.slice(app.indexOf('      const analystExactKeys'),app.indexOf('      function selectedAnalystArtifact'))+
    app.slice(app.indexOf('      function renderLocalAnalyst()'),app.indexOf('      const decoderNativeOperations'))+
    app.slice(app.indexOf('      async function createAnalystFolder()'),app.indexOf('      async function runLocalAnalystScript()'));
  const analystElements=Object.fromEntries([...new Set([...section.matchAll(/analystElements\.(\w+)/g)].map(match=>match[1]))].map(name=>[name,new Node()]));
  for(const name of ['name','folder','kind','language','content']){analystElements[name].tagName=name==='content'?'textarea':['folder','kind','language'].includes(name)?'select':'input';analystElements.editorForm.append(analystElements[name]);}
  const state={localAnalyst:analystFixtureLibrary(empty),localAnalystLoaded:true,localAnalystVersion:0,localAnalystNeedsReload:false,
    localAnalystPendingSave:null,localAnalystRefreshing:false,localAnalystSaving:false,localAnalystStatus:'ready',localAnalystMessage:'Loaded',
    analystSelectedFileId:1,analystSelectedFolderId:2,analystExpandedFolderIds:new Set([1,2]),analystDraftDirty:false,analystFolderDirty:false,
    analystFolderRowsShown:new Map()};
  const f={state,elements:analystElements,document,answers:[],server:copy(state.localAnalyst),mode:'ready',calls:[],timers:new Set(),held:[]};
  // The backend's tag covers the content too, so no page can make it up.
  const tag=library=>`"local-analyst-${library.generation}-${createHash('sha256').update(JSON.stringify(library)).digest('hex').slice(0,16)}"`;
  const stored=library=>Response.json(library,{headers:{ETag:tag(library)}});
  const context={state,analystElements,document,console,TextEncoder,TextDecoder,Uint8Array,AbortController,Response,
    emptyLocalAnalystWorkspace:empty,ANALYST_LIST_PAGE:200,location:{protocol:'http:'},formatByteSize:n=>`${n} B`,renderAnalystExecution(){},renderAnalystHistory(){},
    // The shared code view's editor: the textarea keeps the text, the mirror is colored as its language.
    mountCodeEditor:(textarea,mirror,syntaxOf)=>{f.colors={textarea,mirror,refreshes:0};return {refresh(){Object.assign(f.colors,{refreshes:f.colors.refreshes+1,syntax:syntaxOf(),text:textarea.value});}};},
    codeViewSyntax:language=>({language}),
    requestAnimationFrame:fn=>fn(),textElement:(tag,className,text)=>{const node=new Node(tag);node.className=className;node.textContent=text;return node;},
    setTimeout:(callback,delay)=>{const timer=setTimeout(callback,delay);if(delay===15000)f.timers.add({timer,callback});return timer;},
    clearTimeout:timer=>{clearTimeout(timer);for(const entry of f.timers)if(entry.timer===timer)f.timers.delete(entry);},
    fetch:async(url,options={})=>{
      f.calls.push({url,options});
      if(url.endsWith('/runner'))return Response.json({protocol_version:1,available:false,active_run_id:null,limits:empty().limits});
      const before=copy(f.server);
      if(options.method==='POST'){
        const request=JSON.parse(options.body);f.lastRequest=request;
        if(f.mode==='hold-post')await new Promise(resolve=>f.held.push(resolve));
        if(f.mode==='fail-before')throw new Error('Synthetic connection failure');
        if(f.mode==='busy'||request.expected_generation!==f.server.generation)return Response.json({error:'Workspace busy or stale'},{status:409});
        f.server=replaced(f.server,request);
        if(['commit-drop','commit-drop-read-fails'].includes(f.mode))throw new Error('Synthetic acknowledgement lost');
        if(f.mode==='committed-conflict')return Response.json({error:'Stale generation after lost acknowledgement'},{status:409});
        if(f.mode==='malformed-ack')return new Response('{');
        if(f.mode==='wrong-ack')return Response.json({...f.server,generation:f.server.generation+1});
        return stored(f.server);
      }
      if(f.mode==='hold-get')await new Promise(resolve=>f.held.push(resolve));
      if(['commit-drop-read-fails','read-fails'].includes(f.mode))throw new Error('Synthetic load failure');
      return options.headers?.['If-None-Match']===tag(before)?new Response(null,{status:304,headers:{ETag:tag(before)}}):stored(before);
    }};
  // What each library read answered.
  const answer=context.fetch;context.fetch=async(url,options)=>{const response=await answer(url,options);if(url==='/api/local-analyst')f.answers.push(response.status);return response;};
  f.context=context;
  f.ui=runInNewContext(evidenceModelsSource(root)+'\n'+
    (await readFile(join(root,'apps/research-ui/source_facts.js'),'utf8'))+'\n'+section+
    '\n;({renderLocalAnalyst,selectAnalystFile,selectAnalystFolder,saveAnalystFile,saveAnalystFolder,createAnalystFile,createAnalystFolder,deleteAnalystFile,deleteAnalystFolder,refreshLocalAnalyst,discardAnalystDraft,moveAnalystTreeSelection,guardUnsavedWorkUnload,hasUnsavedWork,analystHasUnsavedWork,isLocalAnalystWorkspace})',context);
  assert(f.ui.isLocalAnalystWorkspace(f.server));f.ui.renderLocalAnalyst();
  f.edit=text=>{analystElements.content.value=text;state.analystDraftDirty=true;};
  f.postCount=()=>f.calls.filter(call=>call.options.method==='POST').length;
  return f;
}

export async function checkAnalystController(root) {
  let f=await controllerFixture(root),{ui,state,elements,document}=f;
  assert.equal(f.colors.textarea,elements.content);assert.equal(f.colors.mirror,elements.contentColors);
  assert.equal(f.colors.text,'Saved note 1');assert.equal(f.colors.syntax.language,'text','a note is colored as its saved language');
  state.analystDraftDirty=true;elements.kind.value='analyst-script';ui.renderLocalAnalyst();assert.equal(f.colors.syntax.language,'javascript','a script draft is colored as JavaScript');
  state.analystDraftDirty=false;ui.renderLocalAnalyst();assert.equal(f.colors.syntax.language,'text');
  f.edit('Unsaved conclusion');elements.folder.value='3';elements.content.scrollTop=80;
  assert.equal(ui.selectAnalystFile(1),true);assert(state.analystDraftDirty);assert.equal(elements.content.value,'Unsaved conclusion');assert.equal(elements.content.scrollTop,80);
  assert.equal(ui.selectAnalystFile(2),false);assert.equal(ui.selectAnalystFolder(1),false);
  await ui.createAnalystFile('scratchpad');await ui.createAnalystFolder();await ui.deleteAnalystFile();assert.equal(f.postCount(),0);
  assert.equal(await ui.refreshLocalAnalyst(true),true);assert.equal(elements.content.value,'Unsaved conclusion');assert.equal(elements.folder.value,'3');
  const row=elements.tree.querySelector('[data-file-id="1"]');row.focus();elements.tree.scrollTop=60;ui.renderLocalAnalyst();
  assert.equal(document.activeElement.dataset.fileId,'1');assert.equal(elements.tree.scrollTop,60);
  ui.moveAnalystTreeSelection({key:'ArrowDown',currentTarget:document.activeElement,preventDefault(){}});assert.equal(state.analystSelectedFileId,1);assert.equal(document.activeElement.dataset.fileId,'1');
  let warned=false;ui.guardUnsavedWorkUnload({preventDefault(){warned=true;}});assert(warned);
  ui.discardAnalystDraft();assert.equal(elements.content.value,'Saved note 1');assert.equal(document.activeElement,elements.content);assert.equal(ui.selectAnalystFile(2),true);
  elements.folderName.value='Unfinished folder';elements.folderParent.value='3';state.analystFolderDirty=true;
  assert.equal(ui.selectAnalystFile(1),false);await ui.deleteAnalystFolder();assert.equal(f.postCount(),0);
  await ui.refreshLocalAnalyst(true);assert.equal(elements.folderName.value,'Unfinished folder');assert.equal(elements.folderParent.value,'3');
  ui.discardAnalystDraft(true);assert.equal(document.activeElement,elements.folderName);assert.equal(ui.analystHasUnsavedWork(),false);
  // Beforeunload and the native shell ask one question across every editor.
  assert.equal(ui.hasUnsavedWork(),false);
  for(const flag of ['collectionDraftDirty','collectionFolderDirty','apiCollectionSaving']){state[flag]=true;assert.equal(ui.hasUnsavedWork(),true,flag);state[flag]=false;}
  f.context.investigationNotebook={hasUnsavedWork:()=>true};assert.equal(ui.hasUnsavedWork(),true,'notebook draft');
  warned=false;ui.guardUnsavedWorkUnload({preventDefault(){warned=true;}});assert(warned,'beforeunload covers the notebook');
  f.context.investigationNotebook={hasUnsavedWork:()=>false};assert.equal(ui.hasUnsavedWork(),false);

  f=await controllerFixture(root);f.elements.folderName.value='Unsaved folder';f.state.analystFolderDirty=true;
  f.edit('File move');f.elements.folder.value='3';assert.equal(await f.ui.saveAnalystFile(),false);
  assert.equal(f.postCount(),0);assert.equal(f.elements.folderName.value,'Unsaved folder');assert.equal(f.state.analystSelectedFolderId,2);
  f.elements.folderName.tagName='input';f.elements.folderParent.tagName='select';f.elements.folderForm=f.document.createElement('form');
  f.elements.folderForm.append(f.elements.folderName,f.elements.folderParent);f.state.analystFolderDirty=false;f.ui.renderLocalAnalyst();
  const app=await readResearchUiApp(root);
  runInNewContext(app.slice(app.indexOf("      analystElements.folderForm.querySelectorAll('input, select')"),app.indexOf("      analystElements.deleteFolder.addEventListener")),f.context);
  f.elements.folderName.value='Immediate discard';f.elements.folderName.listeners.get('input')();assert.equal(f.elements.revertFolder.disabled,false);

  // The real Rust and Swift stores return the same generation for no-op saves.
  f=await controllerFixture(root);f.edit('Saved note 1');f.elements.name.value='  Note 1  ';
  assert.equal(await f.ui.saveAnalystFile(),true);assert.equal(f.state.analystDraftDirty,false);assert.equal(f.state.localAnalyst.generation,1);
  f.state.analystFolderDirty=true;await f.ui.saveAnalystFolder();assert.equal(f.state.analystFolderDirty,false);
  f=await controllerFixture(root);f.state.localAnalystEtag='"local-analyst-1"';let runnerCalls=0;
  f.context.fetch=async url=>url.endsWith('/runner')?(runnerCalls++,Response.json({protocol_version:1,available:true,active_run_id:null,limits:f.state.localAnalyst.limits})):new Response(null,{status:304});
  assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.equal(runnerCalls,1);assert.equal(f.state.localAnalystRunner.available,true);

  // The re-check after a run keeps the run's outcome. A first load, an asked-for
  // one and one that recovers from a failed load say what they loaded.
  f=await controllerFixture(root);f.state.localAnalystEtag='"local-analyst-1"';f.state.localAnalystMessage='Run 1 completed in 4 ms.';f.server.generation=2;
  assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.equal(f.state.localAnalyst.generation,2);assert.equal(f.state.localAnalystMessage,'Run 1 completed in 4 ms.');
  assert.equal(f.elements.reload.hidden,true,'Nothing failed, so there is nothing to retry');
  f.mode='read-fails';assert.equal(await f.ui.refreshLocalAnalyst(),false);assert.match(f.state.localAnalystMessage,/unavailable/);
  assert.equal(f.elements.reload.hidden,false,'A failed load can be retried');assert.equal(f.elements.reload.disabled,false);
  f.mode='ready';assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.match(f.state.localAnalystMessage,/2 saved files loaded/);
  assert.equal(f.elements.reload.hidden,true);
  f.mode='read-fails';await f.ui.refreshLocalAnalyst(true);f.mode='ready';f.server.generation=f.state.localAnalyst.generation;
  assert.equal(f.elements.reload.hidden,false);assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.equal(f.elements.reload.hidden,true);

  // Keep the disabled editor lock across lost-ack creation recovery, so its
  // continuation cannot replace edits typed into a different selected owner.
  f=await controllerFixture(root);f.mode='commit-drop';let release,entered;const blocked=new Promise(resolve=>{entered=resolve;});
  let originalFetch=f.context.fetch;
  f.context.fetch=async(url,options={})=>{const response=await originalFetch(url,options);if(url==='/api/local-analyst'&&!options.method){entered();await new Promise(resolve=>{release=resolve;});}return response;};
  const creation=f.ui.createAnalystFile('scratchpad');await blocked;
  assert(f.state.localAnalystSaving);assert(f.elements.content.disabled);assert(f.elements.folderName.disabled);
  assert.equal(f.ui.selectAnalystFile(2),false);release();await creation;assert.equal(f.state.analystSelectedFileId,3);assert.equal(f.postCount(),1);

  f=await controllerFixture(root);f.mode='commit-drop';f.edit('Unsolicited 304');originalFetch=f.context.fetch;
  f.context.fetch=async(url,options={})=>url==='/api/local-analyst'&&!options.method?new Response(null,{status:304}):originalFetch(url,options);
  assert.equal(await f.ui.saveAnalystFile(),false);assert(f.state.analystDraftDirty);assert(f.state.localAnalystPendingSave);
  f=await controllerFixture(root);f.edit('Invalid metadata');f.elements.name.value='invalid/name';originalFetch=f.context.fetch;
  f.context.fetch=async(url,options={})=>options.method==='POST'?Response.json({error:'Name must not contain /'},{status:400}):originalFetch(url,options);
  assert.equal(await f.ui.saveAnalystFile(),false);assert(f.state.analystDraftDirty);
  assert.equal(f.state.localAnalystMessage,'Not saved: Name must not contain /. The saved files are unchanged and your draft is kept.');
  assert.equal(f.state.localAnalystPendingSave,null);assert.equal(f.calls.filter(call=>call.url==='/api/local-analyst').length,0,'A refusal needs no readback');

  // Exact success receipts and committed-but-lost/malformed acknowledgements use
  // one POST. Recovery never resends a replacement.
  for(const mode of ['ready','commit-drop','committed-conflict','malformed-ack','wrong-ack']){
    f=await controllerFixture(root);f.edit(`Saved through ${mode}`);f.mode=mode;
    assert.equal(await f.ui.saveAnalystFile(),true,mode);assert.equal(f.postCount(),1);assert.equal(f.state.localAnalyst.generation,2);
    assert.equal(f.state.analystDraftDirty,false);assert.equal(f.elements.content.value,`Saved through ${mode}`);
    assert(!/was not changed|not saved/.test(f.state.localAnalystMessage));
  }
  f=await controllerFixture(root);f.edit('Retained uncertainty');f.mode='commit-drop-read-fails';
  assert.equal(await f.ui.saveAnalystFile(),false);assert(f.state.localAnalystPendingSave);assert(f.state.analystDraftDirty);assert.match(f.state.localAnalystMessage,/uncertain/);
  assert.equal(f.elements.reload.hidden,false,'An uncertain save is settled by a retry');
  assert.equal(await f.ui.saveAnalystFile(),false);await f.ui.createAnalystFile('scratchpad');assert.equal(f.postCount(),1);
  f.mode='ready';assert.equal(await f.ui.refreshLocalAnalyst(true),true);assert.equal(f.state.analystDraftDirty,false);assert.equal(f.state.localAnalystPendingSave,null);assert.equal(f.postCount(),1);

  // After a save the page asks with the tag the store sent, so the same
  // library is not sent again.
  f=await controllerFixture(root);f.edit('Tagged');assert.equal(await f.ui.saveAnalystFile(),true);
  assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.equal(await f.ui.refreshLocalAnalyst(),true);assert.deepEqual(f.answers,[304,304],'A load after a save is not sent again');

  // The store answered that it did not save, and why. The readback only settles
  // whether an earlier attempt of the same request had been stored.
  f=await controllerFixture(root);f.edit('Refused');f.mode='busy';assert.equal(await f.ui.saveAnalystFile(),false);
  assert.equal(f.state.localAnalystMessage,'Not saved: Workspace busy or stale. The saved files are unchanged and your draft is kept.');
  assert(f.state.analystDraftDirty);assert.equal(f.elements.content.value,'Refused');f.mode='ready';assert.equal(await f.ui.saveAnalystFile(),true);
  for(const [body,expected] of [[{error:'Disk is full.'},/^Not saved: Disk is full\. The saved files are unchanged/],
    [{error:'Published, but not synchronized',code:'command_outcome_unknown'},/^Save could not be confirmed: Published, but not synchronized\./]]){
    f=await controllerFixture(root);f.edit('Kept draft');originalFetch=f.context.fetch;
    f.context.fetch=async(url,options={})=>options.method==='POST'?Response.json(body,{status:500}):originalFetch(url,options);
    assert.equal(await f.ui.saveAnalystFile(),false);assert.match(f.state.localAnalystMessage,expected);assert(f.state.analystDraftDirty);assert.equal(f.elements.content.value,'Kept draft');
  }

  // A failed POST followed by the same original generation may be retried only
  // explicitly with that original generation. CAS guards a delayed first write.
  f=await controllerFixture(root);f.edit('Explicit retry');f.mode='fail-before';assert.equal(await f.ui.saveAnalystFile(),false);
  assert.equal(f.state.localAnalyst.generation,1);assert(f.state.analystDraftDirty);assert.equal(f.postCount(),1);
  f.mode='ready';assert.equal(await f.ui.saveAnalystFile(),true);assert.equal(f.lastRequest.expected_generation,1);assert.equal(f.postCount(),2);

  // A real concurrent change never advances the dirty owner's original base.
  for(const mode of ['busy','ready']){
    f=await controllerFixture(root);f.edit('Local conclusion');f.server.files[0].content='Remote conclusion';f.server.files[0].content_bytes=17;f.server.generation=2;f.mode=mode;
    if(mode==='busy'){assert.equal(await f.ui.saveAnalystFile(),false);assert(f.state.localAnalystNeedsReload);assert.equal(f.elements.reload.hidden,false);assert.match(f.state.localAnalystMessage,/^Not saved: Workspace busy or stale\. Your draft/);}
    assert.equal(await f.ui.refreshLocalAnalyst(true),false);assert.equal(f.state.localAnalyst.generation,1);assert.equal(f.elements.content.value,'Local conclusion');
    const count=f.postCount();assert.equal(await f.ui.saveAnalystFile(),false);assert.equal(f.postCount(),count);
    f.ui.discardAnalystDraft();assert.equal(await f.ui.refreshLocalAnalyst(true),true);assert.equal(f.elements.content.value,'Remote conclusion');
  }
  for(const change of ['deleted','reused','folder']){
    f=await controllerFixture(root);f.edit('Draft retained');f.server.generation=2;
    if(change==='deleted')f.server.files.shift();
    if(change==='reused')f.server.files[0].created_at_ms=999;
    if(change==='folder'){f.state.analystFolderDirty=true;f.elements.folderName.value='Draft name';f.server.folders[1].name='Remote name';}
    assert.equal(await f.ui.refreshLocalAnalyst(true),false,change);assert.equal(f.state.localAnalyst.generation,1);assert.equal(f.elements.content.value,'Draft retained');
  }
  f=await controllerFixture(root);f.edit('Draft move');f.elements.folder.value='3';f.server.folders.pop();f.server.generation=2;
  assert.equal(await f.ui.refreshLocalAnalyst(true),true);assert.equal(f.elements.folder.value,'3');assert.match(f.elements.folder.textContent,/Unavailable folder #3/);

  // An identical successful Reload cannot overwrite a newer dirty-navigation
  // warning. Repeating the same warning also changes ownership, not its text.
  for(const repeated of [false,true]){
    f=await controllerFixture(root);
    if(repeated){f.edit('Retained pending-reload draft');assert.equal(f.ui.selectAnalystFile(2),false);f.server.generation=2;f.server.files[1].content='Unrelated newer note';f.server.files[1].content_bytes=20;}
    f.mode='hold-get';const reload=f.ui.refreshLocalAnalyst(true);assert(f.state.localAnalystRefreshing);
    f.edit('Retained pending-reload draft');
    assert.equal(f.ui.selectAnalystFile(2),false);const warning=f.state.localAnalystMessage;assert.match(warning,/Unsaved edits/);
    f.held.shift()();assert.equal(await reload,true);
    assert.equal(f.state.localAnalystMessage,warning);assert.equal(f.elements.notice.textContent,warning);
    assert.equal(f.state.localAnalyst.generation,repeated?2:1,'Fresh nonconflicting data is admitted despite preserving the newer notice');
    assert.equal(f.state.analystSelectedFileId,1);assert(f.state.analystDraftDirty);assert.equal(f.elements.content.value,'Retained pending-reload draft');assert.equal(f.postCount(),0);
  }
  // No newer notice: the normal receipt still appears. A genuinely conflicting
  // response must still supersede the local warning with actionable conflict.
  f=await controllerFixture(root);assert.equal(await f.ui.refreshLocalAnalyst(true),true);assert.match(f.state.localAnalystMessage,/2 saved files loaded/);
  f=await controllerFixture(root);f.server.generation=2;f.server.files[0].content='Remote change';f.server.files[0].content_bytes=13;f.mode='hold-get';
  const conflictingReload=f.ui.refreshLocalAnalyst(true);f.edit('Local retained');assert.equal(f.ui.selectAnalystFile(2),false);
  f.held.shift()();assert.equal(await conflictingReload,false);assert.equal(f.state.localAnalystStatus,'conflict');assert.match(f.state.localAnalystMessage,/changed in another window/);assert.equal(f.elements.content.value,'Local retained');assert.equal(f.postCount(),0);

  // An older in-flight load cannot replace a successful new save.
  f=await controllerFixture(root);f.mode='hold-get';const load=f.ui.refreshLocalAnalyst(true);
  f.mode='ready';f.edit('Newer saved');assert.equal(await f.ui.saveAnalystFile(),true);f.held.shift()();assert.equal(await load,false);
  assert.equal(f.state.localAnalyst.generation,2);assert.equal(f.elements.content.value,'Newer saved');

  // A slow independent runner read cannot leave the visible editor based on a
  // different generation from the workspace used for the next save.
  f=await controllerFixture(root);f.server.generation=2;f.server.files[0].content='Remote important edit';f.server.files[0].content_bytes=21;
  let runnerEntered;const waitingRunner=new Promise(resolve=>{runnerEntered=resolve;});originalFetch=f.context.fetch;
  f.context.fetch=async(url,options={})=>{const response=await originalFetch(url,options);if(url.endsWith('/runner')){runnerEntered();await new Promise(resolve=>{release=resolve;});}return response;};
  const slowRunner=f.ui.refreshLocalAnalyst(true);await waitingRunner;
  assert.equal(f.state.localAnalyst.generation,2);assert.equal(f.elements.content.value,'Remote important edit');
  assert.equal(f.state.analystDraftBase.content,'Remote important edit');f.edit('Edit based on visible remote version');
  assert.equal(await f.ui.saveAnalystFile(),true);release();await slowRunner;assert.equal(f.state.localAnalyst.generation,3);
  // Independently reject an injected old form owner even if the displayed model
  // was changed by another integration without using the admission helper.
  f=await controllerFixture(root);f.edit('Old form edits');f.state.localAnalyst.files[0]={...f.state.localAnalyst.files[0],content:'Other owner'};
  assert.equal(await f.ui.saveAnalystFile(),false);assert.equal(f.postCount(),0);assert.match(f.state.localAnalystMessage,/no longer matches/);

  // While saving, a second submit or navigation cannot acquire the editor.
  f=await controllerFixture(root);f.edit('One save');f.mode='hold-post';const saving=f.ui.saveAnalystFile();
  assert.equal(await f.ui.saveAnalystFile(),false);assert.equal(f.ui.selectAnalystFile(2),false);assert.equal(f.ui.analystHasUnsavedWork(),true);
  f.mode='ready';f.held.shift()();assert.equal(await saving,true);assert.equal(f.postCount(),1);

  // No deadline: a save the store is slow to answer stays pending, then lands once.
  f=await controllerFixture(root);f.edit('Late original');f.mode='hold-post';const late=f.ui.saveAnalystFile();
  await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(f.timers.size,0,'No save deadline is armed');assert.equal(f.state.localAnalystSaving,true);
  f.mode='ready';f.held.shift()();assert.equal(await late,true);
  assert.equal(f.server.generation,2);assert.equal(f.state.localAnalyst.generation,2);
  assert.equal(f.state.analystDraftDirty,false);assert.equal(f.postCount(),1,'No duplicate commit');
  // A library of any size: a 3 MiB script saves and loads whole.
  f=await controllerFixture(root);f.edit('x'.repeat(3*1024*1024));assert.equal(await f.ui.saveAnalystFile(),true);
  assert.equal(f.server.files.find(file=>file.id===1).content.length,3*1024*1024);
  assert.equal(await f.ui.refreshLocalAnalyst(true),true);
  assert.equal(f.state.localAnalyst.files.find(file=>file.id===1).content_bytes,3*1024*1024);
  console.log('PASS Analyst dirty same-file/navigation/folder/unload guards, focus, exact receipts, uncertain reconciliation, conflict bases, stale replies, no save deadline, libraries of any size and duplicate-write suppression (controller fixture; not rendered QA)');
  await checkAnalystScale(root);
  await checkAnalystCancel(root);
}

// A library past every former shape cap: 1,000 files in one folder and a
// chain of 300 nested folders. The tree shows each folder a page at a time
// and always reaches the selected file.
async function checkAnalystScale(root) {
  const f=await controllerFixture(root),{ui,state,elements,document}=f;
  const library={...copy(state.localAnalyst),generation:2,
    folders:[{id:1,name:'Analyst Workspace',parent_id:null},...Array.from({length:300},(_,index)=>({id:index+2,name:`Level ${index+1}`,parent_id:index+1}))],
    files:Array.from({length:1000},(_,index)=>({id:index+1,folder_id:1,name:`Note ${String(index).padStart(4,'0')}`,kind:'scratchpad',language:'text',
      content:'x',content_bytes:1,created_at_ms:1000,updated_at_ms:1000}))};
  assert(ui.isLocalAnalystWorkspace(library),'A library of any shape is accepted');
  const cyclic=copy(library);cyclic.folders[1].parent_id=301;
  assert(!ui.isLocalAnalystWorkspace(cyclic),'A cycle is still refused');
  Object.assign(state,{localAnalyst:library,analystSelectedFileId:null,analystSelectedFolderId:1,analystExpandedFolderIds:new Set([1]),analystFolderRowsShown:new Map()});
  const started=performance.now();ui.renderLocalAnalyst();const elapsed=performance.now()-started;
  const rows=()=>elements.tree.children;
  assert.equal(rows().length,1+200+1,'The root, its first page of entries and Show more');
  assert.match(rows().at(-1).textContent,/Show 200 more.*801 left/);
  assert.equal(elements.fileCount.textContent,'1,000 files');assert.equal(elements.folderUsage.textContent,'301');
  assert.equal(elements.depthUsage.textContent,'300 levels');
  rows().at(-1).click();assert.equal(rows().length,1+400+1,'Show more adds the next page');
  assert.equal(document.activeElement,rows()[201],'The first newly shown entry takes focus');
  state.analystSelectedFileId=1000;ui.renderLocalAnalyst();
  assert(rows().some(row=>row.dataset.fileId==='1000'),'The selected file is always shown');
  state.analystExpandedFolderIds=new Set(library.folders.map(folder=>folder.id));state.analystSelectedFileId=null;state.analystSelectedFolderId=301;
  ui.renderLocalAnalyst();
  assert.equal(rows().find(row=>row.dataset.folderId==='301').getAttribute('aria-level'),'301','A folder 300 levels deep is in the tree');
  console.log(`PASS Analyst library past the former caps: 1,000 files, 301 folders, 300 levels, paged tree rendered in ${elapsed.toFixed(1)} ms (controller fixture; not rendered QA)`);
}

// Run and cancel through the production functions. Every render recomputes
// Cancel from state, as a poll or edit would while a run is pending.
async function checkAnalystCancel(root) {
  const app=await readResearchUiApp(root);
  const slice=(start,end)=>{const first=app.indexOf(start),last=app.indexOf(end,first);assert(first>=0&&last>first,start);return app.slice(first,last);};
  const focused=[];
  const control=()=>{const attributes=new Map();const node={disabled:false,checked:false,hidden:false,textContent:'',value:'',style:{},attributes,children:[],
    setAttribute:(key,value)=>attributes.set(key,value),removeAttribute:key=>attributes.delete(key),closest:()=>null,focus:()=>focused.push(node),
    append(...nodes){node.children.push(...nodes);},replaceChildren(...nodes){node.children=nodes;}};return node;};
  const analystElements=new Proxy({},{get:(target,key)=>target[key]??=control()});
  const page=(key,records,next,end,query={})=>({ok:true,status:200,json:async()=>({[key]:records,query:{next_after:String(next),store_end:String(end),limited:next<end,budget_exhausted:false,...query}})});
  const state={analystRunPending:false,analystActiveRunId:null,analystCancelRunId:null,analystNextRunId:1,analystRunStartedAt:null,analystRuns:[],
    analystLogsShown:200,analystSelectedRunId:null,analystDraftDirty:false,localAnalystNeedsReload:false,localAnalystPendingSave:null,
    localAnalyst:{generation:3},localAnalystRunner:{available:true,active_run_id:null},events:[],artifacts:[],originTrace:null,signalProfile:null,
    vmAnalysisStatus:'ready',vmFindings:[],analystReader:null,analystSender:null,analystReading:null,analystRunRefusal:null,eventsLimited:false,artifactCatalogLimit:0};
  const posts=[],notices=[],reads=[];
  const ticks=[];
  let runnerRun=null;
  // A run's request keeps the text parts it was made of.
  class RunBlob extends Blob{constructor(parts,options){super(parts,options);this.parts=parts;}}
  const location={protocol:'http:'};
  const context={state,analystElements,performance,ANALYST_LIST_PAGE:200,Blob:RunBlob,location,
    // The elapsed-seconds notice reschedules itself; the check runs ticks by hand.
    setTimeout:callback=>ticks.push(callback),
    analystFile:()=>({id:4,kind:'analyst-script',name:'probe.js',content:'return 1;'}),selectedSource:()=>null,AbortController,
    isPlainObject:value=>value!==null&&typeof value==='object'&&!Array.isArray(value),formatByteSize:value=>`${value} B`,
    document:{createElement:control},textElement:(tag,className,text)=>Object.assign(control(),{textContent:text}),
    isLocalAnalystResult:()=>true,isLocalAnalystRunner:()=>true,renderAnalystHistory(){},
    // The runner names a run once its whole request arrived.
    analystReadJSON:async path=>{assert.equal(path,'/api/local-analyst/runner');return {response:{ok:true},body:{active_run_id:runnerRun}};},refreshLocalAnalyst:async()=>true,
    setAnalystNotice:(kind,message)=>notices.push({kind,message}),
    fetch:(path,options)=>new Promise((resolve,reject)=>{
      if(!options.body){reads.push({path,resolve});options.signal.addEventListener('abort',()=>reject(options.signal.reason));return;}
      const parts=options.body.parts;
      options.signal?.addEventListener('abort',()=>reject(options.signal.reason));
      posts.push({parts,body:JSON.parse(parts?parts.join(''):typeof options.body==='string'?options.body:new TextDecoder().decode(options.body)),sent:options.body,answer:resolve,reply:(status,value)=>resolve({ok:status<400,status,json:async()=>value})});
    })};
  const ui=runInNewContext(countTextSource+slice('      function selectedAnalystArtifact()','      let analystResultView = null;')+slice('      function analystEvidenceText(','      function renderAnalystHistory()')+
    slice('      async function runLocalAnalystScript()','      // Source ownership never comes from a URL.')+';({renderAnalystExecution,runLocalAnalystScript,cancelLocalAnalystScript,analystEvidenceText,showAnalystRunRefusal})',context);
  context.renderLocalAnalyst=ui.renderAnalystExecution;
  const settle=()=>new Promise(resolve=>globalThis.setTimeout(resolve,0));
  const post=action=>{const index=posts.findIndex(item=>item.body.action===action);assert(index>=0,action);return posts.splice(index,1)[0];};
  const result=run_id=>({protocol_version:1,run_id,ok:true,outcome:'completed',duration_ms:4,result_type:'number',result_text:'1',result_truncated:false,logs:[],logs_truncated:false});
  // What keeps a run from starting is said beside Run, with focus on the field
  // that answers it. Nothing ran, so there is no run, no notice and no request.
  const refusal=async(message,field)=>{
    assert.equal(await ui.runLocalAnalystScript(),undefined);
    assert.equal(analystElements.runStatus.hidden,false);assert.match(analystElements.runStatus.textContent,message);
    assert.equal(focused.at(-1),field);assert.equal(field.attributes.get('aria-invalid'),'true');assert.equal(field.attributes.get('aria-describedby'),'analyst-run-status');
    assert.equal(state.analystRuns.length+notices.length+posts.length+reads.length,0,'A refused run starts nothing');
    ui.showAnalystRunRefusal(null);assert.equal(analystElements.runStatus.hidden,true);assert.equal(field.attributes.size,0);
  };
  await refusal(/^Not run: tick the confirmation above/,analystElements.confirm);
  analystElements.confirm.checked=true;analystElements.variables.value='{"seed":1}';
  await refusal(/needs an identifier name and a text value/,analystElements.variables);
  assert.equal(analystElements.confirm.checked,true,'A refusal keeps the confirmation');analystElements.variables.value='';

  // A run reads every stored event and artifact, page by page, not the newest
  // 5,000 events in state.events. A page may stop on its byte budget, and a
  // live capture that grows meanwhile does not extend the read.
  state.events=[{sequence_number:'9'}];state.eventsLimited=true;state.artifacts=[];
  analystElements.includeEvents.checked=true;analystElements.includeArtifacts.checked=true;ui.renderAnalystExecution();
  assert.equal(analystElements.snapshotBadge.textContent,'1+ records');
  assert.deepEqual(analystElements.snapshot.children.slice(0,3).map(fact=>fact.children.map(node=>node.textContent)),
    [['Events','Every stored event'],['Artifact metadata','Every stored artifact'],['Origin Trace edges','Not included']]);
  const whole=ui.runLocalAnalystScript();
  assert.match(notices.at(-1).message,/^Run 1 is reading the stored evidence · 0 s\. Cancel stops it\.$/);
  const answer=async(path,reply)=>{assert.equal(reads[0].path,path);reads.shift().resolve(reply);await settle();};
  await answer('/api/events?after=0&limit=5000',page('events',[{sequence_number:'1'},{sequence_number:'2'}],40,100));
  ticks.at(-1)();assert.match(notices.at(-1).message,/events, 40% read/);
  await answer('/api/events?after=40&limit=5000',page('events',[],70,140,{limited:false,budget_exhausted:true,malformed_lines:2}));
  await answer('/api/events?after=70&limit=5000',page('events',[{sequence_number:'3'}],110,150));
  await answer('/api/artifacts?after=0&limit=5000',page('artifacts',[{artifact_id:'7',kind:'wasm',path:'/private'}],50,50));
  const wholePost=post('run_local_analyst_script');
  assert.deepEqual(wholePost.body.evidence.events.map(event=>event.sequence_number),['1','2','3']);
  assert.deepEqual(wholePost.body.evidence.artifacts,[{artifact_id:'7',kind:'wasm'}]);
  // No string holds the whole request: every page read stays its own part.
  assert(wholePost.sent instanceof RunBlob);assert.equal(wholePost.sent.type,'application/json');
  for(const part of ['{"sequence_number":"1"},{"sequence_number":"2"}','{"sequence_number":"3"}','{"artifact_id":"7","kind":"wasm"}'])assert(wholePost.parts.includes(part),part);
  assert.equal(wholePost.body.evidence.summary.included.events,3);assert.equal(wholePost.body.evidence.summary.unreadable_event_lines,2);
  // A sent run is not a running one: it is on its way until the runner has it.
  const onItsWay=/^Run 1 is being sent to the runner\. Its script has not started · 0 s\. Cancel stops it\.$/;
  assert.match(notices.at(-1).message,onItsWay);ticks.at(-1)();await settle();assert.match(notices.at(-1).message,onItsWay);
  runnerRun=1;ticks.at(-1)();await settle();
  assert.match(notices.at(-1).message,/^Run 1 is running in a fresh isolated helper process/);
  wholePost.reply(200,result(1));await whole;
  assert.equal(ui.analystEvidenceText(state.analystRuns[0].evidence_summary),'read 3 events, 1 artifact, not 2 unreadable event lines');
  // A page that cannot be read fails the run and says the script never started.
  for(const [reply,reason] of [[{ok:false,status:500,json:async()=>({error:'Synthetic store failure'})},'Synthetic store failure'],[page('events',[],0,100),'the evidence store repeated a page'],
    [{ok:true,status:200,json:async()=>({events:[]})},'the evidence store returned a malformed page']]){
    analystElements.confirm.checked=true;const broken=ui.runLocalAnalystScript();await answer('/api/events?after=0&limit=5000',reply);await broken;
    assert.equal(notices.at(-1).message,`Analyst run failed: The stored evidence could not be read: ${reason}. The script did not start.`);
    assert.equal(state.analystRuns[0].outcome,'failed');assert.equal(posts.length,0);
  }
  // The packaged app's reb:// handler is never given a Blob's bytes.
  location.protocol='reb:';state.analystNextRunId=1;analystElements.confirm.checked=true;const native=ui.runLocalAnalystScript();
  await answer('/api/events?after=0&limit=5000',page('events',[{sequence_number:'é'}],1,1));await answer('/api/artifacts?after=0&limit=5000',page('artifacts',[],0,0));
  for(let i=0;i<200&&!posts.length;i++)await settle();
  const nativePost=post('run_local_analyst_script');assert(nativePost.sent instanceof ArrayBuffer);assert.deepEqual(nativePost.body.evidence.events,[{sequence_number:'é'}]);
  nativePost.reply(200,result(1));await native;location.protocol='http:';state.analystNextRunId=5;
  // Cancel while reading stops the read; the runner never hears of the run.
  analystElements.confirm.checked=true;const unread=ui.runLocalAnalystScript();
  assert.equal(analystElements.cancel.disabled,false);await ui.cancelLocalAnalystScript();await unread;
  assert.equal(notices.at(-1).message,'Run 5: Cancelled while its evidence was read. The script did not start.');
  assert.equal(state.analystRuns[0].outcome,'cancelled');assert.equal(posts.length,0);assert.equal(state.analystReader,null);
  // A script that takes the VM analysis gets the one of what is stored now, not
  // what the page last showed: the run waits for it, says how far it is and
  // ends the read when it is cancelled.
  analystElements.includeEvents.checked=analystElements.includeArtifacts.checked=false;analystElements.includeVm.checked=true;
  Object.assign(state,{analystNextRunId:6,vmAnalysisSelection:null,vmAnalysisRequestId:null,malformedVmFindings:0,vmAnalysisProgress:{share:25}});
  const analyses=[];context.vmAnalysisProgressText=progress=>`${progress.share}% of the event store read`;
  context.refreshVmAnalysis=(selection,wanted)=>{assert.equal(selection,undefined);return new Promise(finish=>analyses.push({wanted,finish}));};
  analystElements.confirm.checked=true;const analyzed=ui.runLocalAnalystScript();await settle();
  assert.equal(posts.length,0,'The script does not start before the analysis is there');
  assert.equal(analyses[0].wanted(),true);ticks.at(-1)();assert.match(notices.at(-1).message,/VM analysis, 25% of the event store read/);
  state.vmFindings=[{findingId:'fresh'}];analyses.shift().finish();await settle();
  const analyzedPost=post('run_local_analyst_script');
  assert.deepEqual(analyzedPost.body.evidence.vm_analysis.findings,[{findingId:'fresh'}]);
  analyzedPost.reply(200,result(6));await analyzed;
  analystElements.confirm.checked=true;const dropped=ui.runLocalAnalystScript();await settle();
  await ui.cancelLocalAnalystScript();assert.equal(analyses[0].wanted(),false,'A cancelled run asks for the analysis no more');
  analyses.shift().finish();await dropped;assert.equal(state.analystRuns[0].outcome,'cancelled');assert.equal(posts.length,0);
  analystElements.includeVm.checked=false;state.vmFindings=[];
  analystElements.includeEvents.checked=analystElements.includeArtifacts.checked=false;reads.length=ticks.length=notices.length=0;state.analystNextRunId=1;state.analystRuns=[];

  // A late cancellation: the run completes before the runner refuses it.
  analystElements.confirm.checked=true;
  const run=ui.runLocalAnalystScript();await settle();
  assert.equal(analystElements.cancel.disabled,false);
  ticks.shift()();await settle();
  assert.match(notices.at(-1).message,/^Run 1 is running in a fresh isolated helper process · 0 s\. Cancel stops it\.$/);
  state.analystRunStartedAt-=61000;ticks.shift()();
  assert.match(notices.at(-1).message,/· 61 s\./,'A run with no deadline counts its seconds');
  const cancel=ui.cancelLocalAnalystScript();
  assert.equal(analystElements.cancel.disabled,true);
  ui.renderAnalystExecution();
  assert.equal(analystElements.cancel.disabled,true,'A render while pending keeps the requested cancellation');
  await ui.cancelLocalAnalystScript();
  assert.equal(posts.filter(item=>item.body.action==='cancel_local_analyst_script').length,1,'One cancellation per run');
  post('run_local_analyst_script').reply(200,result(1));await run;
  const completed=notices.at(-1);
  ticks.splice(0).forEach(tick=>tick());
  assert.equal(notices.at(-1),completed,'A settled run stops counting');assert.equal(ticks.length,0);
  assert.match(completed.message,/Run 1 completed/);
  post('cancel_local_analyst_script').reply(409,{error:'No analyst run is active.'});await cancel;
  assert.equal(notices.at(-1),completed,'A late refusal does not replace the completion notice');
  assert.equal(analystElements.cancel.disabled,true,'Nothing remains to cancel');
  // The runner does not know a run whose request is still on its way, so Cancel
  // ends that request, and the page says that the run was cancelled.
  analystElements.confirm.checked=true;
  const second=ui.runLocalAnalystScript();await settle();
  const refused=ui.cancelLocalAnalystScript();
  post('cancel_local_analyst_script').reply(400,{error:'The selected analyst run is no longer active'});await refused;await second;await settle();
  assert.equal(notices.at(-1).message,'Run 2: Cancelled while it was sent to the runner. There is no result.');
  assert.equal(notices.at(-1).kind,'ready');assert.equal(state.analystRuns[0].outcome,'cancelled');
  assert.equal(state.analystCancelRunId,null);assert.equal(state.analystSender,null);assert.equal(analystElements.cancel.disabled,true);
  posts.length=0;
  // An answer that began is a run that ended: its result is kept.
  analystElements.confirm.checked=true;
  const third=ui.runLocalAnalystScript();await settle();
  let read;post('run_local_analyst_script').answer({ok:true,status:200,json:()=>new Promise(resolve=>{read=resolve;})});await settle();
  const after=ui.cancelLocalAnalystScript();
  post('cancel_local_analyst_script').reply(400,{error:'The selected analyst run is no longer active'});await after;
  read(result(3));await third;await settle();
  assert.match(notices.at(-1).message,/^Run 3 completed/);assert.equal(state.analystRuns[0].outcome,'completed');
  console.log('PASS Analyst runs: refusals beside Run with focus on the field, every stored event and artifact by page, unreadable lines counted, a failed or cancelled read starts nothing, the VM analysis is waited for (production functions; not rendered QA)');
  console.log('PASS Analyst cancellation: requested state survives renders, one request per run, late refusals keep the completion notice and leave Cancel disabled, and a run that is still being sent ends with its request (production functions; not rendered QA)');
}

// The real Node runner over runner input v3, as analyst.rs writes it.
export async function checkAnalystRunner(root) {
  const ui=join(root,'apps/research-ui');
  const run=(source,lines=[],artifact=null,end='\n')=>{
    const header={protocol_version:3,run_id:7,script_id:2,library_generation:3,source,variables:{},evidence:{events:[],artifacts:[],trace_edges:[],signal_profiles:[],
      vm_analysis:null,selected_artifact:artifact?{artifact_id:'1',byte_size:artifact.length}:null,summary:{}}};
    const input=Buffer.concat([Buffer.from([header,...lines].map(line=>`${JSON.stringify(line)}\n`).join('')+end),artifact??Buffer.alloc(0)]);
    const child=spawnSync(process.execPath,['--permission',`--allow-fs-read=${ui}`,'--disable-proto=throw','--no-addons',join(ui,'analyst_runner_node.js'),join(ui,'analyst_runner_core.js')],
      {input,maxBuffer:2**30,encoding:'utf8'});
    return JSON.parse(child.stdout);
  };
  // Lines add to their list in order, and the artifact may hold line breaks.
  const read=run(`const {Evidence}=WB.Node;return {events:Evidence.events(),artifacts:Evidence.artifacts(),frozen:Object.isFrozen(Evidence.events()),
    text:Evidence.selectedArtifact().content,bytes:Evidence.selectedArtifactBytes().length,left:typeof REBInput};`,
  [['events',[{id:1},{id:'é\n'}]],['events',[{id:3}]],['artifacts',[{artifact_id:'9'}]]],Buffer.from('\n\na\n'));
  assert.equal(read.error,'');
  assert.deepEqual(JSON.parse(read.result_text),{events:[{id:1},{id:'é\n'},{id:3}],artifacts:[{artifact_id:'9'}],frozen:true,text:'\n\na\n',bytes:4,left:'undefined'});
  assert.equal(run('return 1',[['events',[{id:1}]]],null,'').error,'Analyst runner input ended before its evidence did','a cut input runs nothing');
  // An answer no string could hold fails and says what to narrow, even when
  // the script swallows the refusal; the log before it is kept.
  const large=/^The result and log are over 267 million characters, more than a run can hand back\. Return or log less\.$/;
  const caught=run("console.log('kept');try{console.log('a'.repeat(2.8e8));}catch{}return 1");
  assert.equal(caught.outcome,'failed');assert.match(caught.error,large);assert.deepEqual(caught.logs,[{level:'log',text:'"kept"'}]);
  assert.match(run("return '\\u0001'.repeat(1e8)").error,large,'escaping counts');
  console.log('PASS Analyst runner: evidence lists arrive in lines, a cut input runs nothing, an answer too large for one string is refused with what to narrow');
}
